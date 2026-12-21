//! Apple's on-device language model (the Foundation Models framework: macOS 26 or later, Apple silicon, Apple
//! Intelligence turned on), as one more model for the smart features. It is the system's own model: nothing to
//! download or load, and the mail stays on this Mac (only the on-device model is used, never Private Cloud Compute).
//!
//! The model is reached through a small Swift bridge (swift/apple_model.swift, built by build.rs on Apple silicon
//! only; elsewhere [`platform`] is false and nothing here does anything). It has no llama.cpp grammar: an answer's
//! shape is a JSON schema instead (guided generation). Its context is 4,096 tokens, and its tokenizer isn't
//! reachable before macOS 26.4, so text is measured by [`count_tokens`], an estimate that errs on the long side.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::{LlmError, Output, Part};

/// The most tokens the model reads and writes at once (instructions, prompt, the answer's shape and the answer).
pub const CONTEXT: usize = 4_096;

/// Whether Apple's model can answer on this computer, and if not, why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Available,
    /// Not a Mac with Apple silicon (or built without the bridge): there is no such model here at all.
    NotHere,
    /// macOS is older than 26.
    NeedsNewerMacos,
    /// This Mac can't have Apple Intelligence.
    NotEligible,
    /// Apple Intelligence is turned off in System Settings.
    TurnedOff,
    /// The model is still downloading, or the system isn't ready with it.
    NotReady,
    /// Unavailable for a reason the system didn't name.
    Unavailable,
}

impl Availability {
    /// The status as the app's page knows it.
    pub fn code(self) -> &'static str {
        match self {
            Availability::Available => "available",
            Availability::NotHere => "notHere",
            Availability::NeedsNewerMacos => "needsNewerMacos",
            Availability::NotEligible => "notEligible",
            Availability::TurnedOff => "turnedOff",
            Availability::NotReady => "notReady",
            Availability::Unavailable => "unavailable",
        }
    }
}

/// Whether this build, on this kind of computer, can ever have Apple's model (a Mac with Apple silicon): the
/// choice is shown only then.
pub fn platform() -> bool {
    cfg!(brevduva_apple)
}

/// An estimate of how many of the model's tokens `text` is: a token for every three characters (its tokenizer
/// makes about one for four in English and fewer in Swedish), so a text measured with this fits.
pub fn count_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(3)
}

#[cfg(brevduva_apple)]
mod bridge {
    use std::ffi::{c_char, c_void};

    pub type Stopped = extern "C" fn(*mut c_void) -> i32;
    pub type Progress = extern "C" fn(*mut c_void, i32);

    unsafe extern "C" {
        pub fn brevduva_apple_availability() -> i32;
        pub fn brevduva_apple_supports_language(code: *const c_char) -> i32;
        pub fn brevduva_apple_free(p: *mut c_char);
        pub fn brevduva_apple_check_schema(schema: *const c_char, error: *mut *mut c_char) -> i32;
        #[allow(clippy::too_many_arguments)]
        pub fn brevduva_apple_generate(
            instructions: *const c_char,
            prompt: *const c_char,
            schema: *const c_char,
            temperature: f64,
            max_tokens: i32,
            max_seconds: f64,
            ctx: *mut c_void,
            stopped: Stopped,
            progress: Progress,
            text: *mut *mut c_char,
            error: *mut *mut c_char,
        ) -> i32;
    }
}

/// Whether the model can answer now (quick: the system knows it).
pub fn availability() -> Availability {
    #[cfg(brevduva_apple)]
    {
        // SAFETY: no arguments; the bridge checks the macOS version before touching the framework
        match unsafe { bridge::brevduva_apple_availability() } {
            0 => Availability::Available,
            1 => Availability::NotEligible,
            2 => Availability::TurnedOff,
            3 => Availability::NotReady,
            5 => Availability::NeedsNewerMacos,
            _ => Availability::Unavailable,
        }
    }
    #[cfg(not(brevduva_apple))]
    {
        Availability::NotHere
    }
}

/// Whether the model reads and writes the language `code` ("sv", "en").
pub fn supports_language(code: &str) -> bool {
    #[cfg(brevduva_apple)]
    {
        let Ok(c) = std::ffi::CString::new(code) else { return false };
        // SAFETY: a valid C string, read during the call only
        unsafe { bridge::brevduva_apple_supports_language(c.as_ptr()) == 1 }
    }
    #[cfg(not(brevduva_apple))]
    {
        let _ = code;
        false
    }
}

/// Whether Apple's framework accepts `schema` as an answer's shape (it reads the JSON schema as a
/// `GenerationSchema`); if not, why. Needs no model, only macOS 26 on Apple silicon (elsewhere: an error).
pub fn check_schema(schema: &str) -> Result<(), String> {
    #[cfg(brevduva_apple)]
    {
        use std::ffi::{CStr, CString};
        let c = CString::new(schema).map_err(|e| e.to_string())?;
        let mut error: *mut std::ffi::c_char = std::ptr::null_mut();
        // SAFETY: a valid C string, read during the call; the bridge hands back a string of its own (or null), freed
        // here with its own free
        let ok = unsafe { bridge::brevduva_apple_check_schema(c.as_ptr(), &mut error) } == 1;
        let why = if error.is_null() {
            String::new()
        } else {
            // SAFETY: as above
            let s = unsafe { CStr::from_ptr(error) }.to_string_lossy().into_owned();
            unsafe { bridge::brevduva_apple_free(error) };
            s
        };
        if ok { Ok(()) } else { Err(why) }
    }
    #[cfg(not(brevduva_apple))]
    {
        let _ = schema;
        Err("there is no on-device model from Apple on this computer".into())
    }
}

/// One question for Apple's model: the instructions (the app's own), the user message (the material in it as plain
/// text, defused as for llama.cpp), the answer's shape (a JSON schema), and the limits.
#[derive(Debug, Clone)]
pub struct Ask<'a> {
    pub system: &'a str,
    pub user: &'a [Part<'a>],
    /// A JSON schema the answer follows (as Foundation Models' `GenerationSchema` encodes one).
    pub schema: Option<&'a str>,
    pub max_tokens: usize,
    /// Reading and writing together may take this long; the answer so far is kept.
    pub max_time: Duration,
    pub temperature: f32,
}

/// Answers one question (blocks: call it off the async threads). `cancel` stops it (looked at every tenth of a
/// second); `progress` hears an estimate of the tokens written so far.
pub fn generate(ask: &Ask<'_>, cancel: &AtomicBool, progress: &mut dyn FnMut(usize)) -> Result<Output, LlmError> {
    #[cfg(brevduva_apple)]
    {
        generate_here(ask, cancel, progress)
    }
    #[cfg(not(brevduva_apple))]
    {
        let _ = (ask, cancel, progress);
        Err(LlmError::Unavailable("there is no on-device model from Apple on this computer".into()))
    }
}

/// Whether Swift's concurrency library is loaded: the bridge needs it to answer. It is weak-linked (absent before
/// macOS 12) and found through the binary's run-time search path (`/usr/lib/swift`): a binary built without that
/// path gets an error here rather than a crash.
#[cfg(brevduva_apple)]
fn concurrency_loaded() -> bool {
    use std::ffi::{c_char, c_void};
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    // RTLD_DEFAULT on macOS: every image loaded
    let default = -2isize as *mut c_void;
    // SAFETY: a lookup by name in what's loaded
    !unsafe { dlsym(default, c"swift_task_create".as_ptr()) }.is_null()
}

#[cfg(brevduva_apple)]
fn generate_here(ask: &Ask<'_>, cancel: &AtomicBool, progress: &mut dyn FnMut(usize)) -> Result<Output, LlmError> {
    use std::ffi::{CStr, CString, c_char, c_void};
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    use crate::Stop;

    /// What the bridge's callbacks reach (`ctx`): asked from the bridge's watcher on the calling thread only.
    struct Ctx<'c> {
        cancel: &'c AtomicBool,
        progress: &'c mut dyn FnMut(usize),
    }
    extern "C" fn stopped(ctx: *mut c_void) -> i32 {
        // SAFETY: ctx is the Ctx below, alive for the call; the bridge calls back on the calling thread
        let c = unsafe { &*(ctx as *const Ctx<'_>) };
        i32::from(c.cancel.load(Ordering::Relaxed))
    }
    extern "C" fn told(ctx: *mut c_void, characters: i32) {
        // SAFETY: as above; no other reference to it is in use while the bridge runs
        let c = unsafe { &mut *(ctx as *mut Ctx<'_>) };
        (c.progress)(usize::try_from(characters).unwrap_or(0).div_ceil(3));
    }
    if !concurrency_loaded() {
        return Err(LlmError::Unavailable(
            "the concurrency library of Swift is not loaded (no /usr/lib/swift run-time search path)".into(),
        ));
    }
    let owned = |s: &str| CString::new(s.replace('\0', "")).map_err(|e| LlmError::Failed(e.to_string()));
    let system = owned(ask.system)?;
    let prompt = owned(&crate::joined(ask.user))?;
    let schema = ask.schema.map(owned).transpose()?;
    let started = Instant::now();
    let mut ctx = Ctx { cancel, progress };
    let (mut text, mut error): (*mut c_char, *mut c_char) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: the strings live through the call; the callbacks get `ctx`, which outlives it; the bridge hands back
    // strings of its own (or null) that are freed below with its own free
    let code = unsafe {
        bridge::brevduva_apple_generate(
            system.as_ptr(),
            prompt.as_ptr(),
            schema.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
            f64::from(ask.temperature),
            i32::try_from(ask.max_tokens).unwrap_or(i32::MAX),
            ask.max_time.as_secs_f64(),
            (&mut ctx as *mut Ctx<'_>).cast(),
            stopped,
            told,
            &mut text,
            &mut error,
        )
    };
    let take = |p: *mut c_char| {
        if p.is_null() {
            return String::new();
        }
        // SAFETY: a C string from the bridge, freed once, here
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        unsafe { bridge::brevduva_apple_free(p) };
        s
    };
    let (text, error) = (take(text), take(error));
    let out = |stop| Output {
        prompt_tokens: count_tokens(ask.system) + count_tokens(&crate::joined(ask.user)),
        tokens: count_tokens(&text),
        text: text.clone(),
        stop,
        elapsed: started.elapsed(),
    };
    match code {
        0 => Ok(out(Stop::End)),
        1 => Ok(out(Stop::TimeLimit)),
        2 => Ok(out(Stop::Cancelled)),
        10 => Err(LlmError::Unavailable(error)),
        11 => Err(LlmError::TooLong {
            tokens: count_tokens(&crate::joined(ask.user)),
            room: CONTEXT.saturating_sub(ask.max_tokens),
        }),
        12 | 13 => Err(LlmError::Declined(error)),
        14 => Err(LlmError::Language(error)),
        15 => Err(LlmError::Busy),
        _ => Err(LlmError::Failed(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Stop;
    use std::sync::atomic::Ordering;

    #[test]
    fn the_estimate_errs_on_the_long_side() {
        assert_eq!(count_tokens(""), 0);
        assert_eq!(count_tokens("abc"), 1);
        assert_eq!(count_tokens("abcd"), 2);
        assert_eq!(count_tokens("åäö"), 1, "characters, not bytes");
    }

    #[test]
    fn there_is_a_model_only_on_apple_silicon_macs() {
        assert_eq!(
            platform(),
            cfg!(all(target_os = "macos", target_arch = "aarch64")),
            "built with the bridge where it can be"
        );
        let a = availability();
        if !platform() {
            assert_eq!(a, Availability::NotHere);
            assert!(!supports_language("en"));
            let user = [Part::text("hi")];
            assert!(matches!(
                generate(&ask(&user, None), &AtomicBool::new(false), &mut |_| {}),
                Err(LlmError::Unavailable(_))
            ));
        } else {
            assert_ne!(a, Availability::NotHere);
            eprintln!(
                "Apple's model here: {a:?}, English {}, Swedish {}",
                supports_language("en"),
                supports_language("sv")
            );
        }
    }

    /// The framework reads a JSON schema with the guides the app uses (choices, a pattern, counts), and refuses one
    /// it can't (needs no model: macOS 26 on Apple silicon).
    #[test]
    fn the_framework_reads_the_answers_shapes() {
        if !platform() || availability() == Availability::NeedsNewerMacos {
            assert!(check_schema("{}").is_err());
            return;
        }
        let ok = r#"{"title":"T","type":"object","additionalProperties":false,"required":["a","b","c","d"],"x-order":["a","b","c","d"],"properties":{"a":{"type":"string","enum":["x","y"]},"b":{"type":"string","pattern":"[0-9]{4}|"},"c":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":3},"d":{"type":"boolean"}}}"#;
        assert_eq!(check_schema(ok), Ok(()));
        assert!(check_schema("not json").is_err());
        let wrong =
            r#"{"title":"T","type":"object","required":["a"],"x-order":["a"],"properties":{"a":{"type":"colour"}}}"#;
        // refused on every macOS 26 and later; the framework's words for why differ between versions (macOS 27 names
        // the field's value, macOS 26 doesn't), so only the refusal is checked
        let why = check_schema(wrong).expect_err("a shape it can't guide into is refused");
        assert!(!why.is_empty(), "with a reason");
        assert!(check_schema("a\0b").is_err(), "no NUL");
    }

    fn ask<'a>(prompt: &'a [Part<'a>; 1], schema: Option<&'a str>) -> Ask<'a> {
        Ask {
            system: "Answer briefly.",
            user: prompt,
            schema,
            max_tokens: 60,
            max_time: Duration::from_secs(60),
            temperature: 0.0,
        }
    }

    /// On a Mac where Apple's model is available (BREVDUVA_TEST_APPLE=1): a short answer, one in a JSON shape, and
    /// one stopped.
    #[test]
    #[ignore = "needs Apple's on-device model (BREVDUVA_TEST_APPLE=1)"]
    fn answers_with_apple_s_model() {
        assert_eq!(availability(), Availability::Available);
        let user = [Part::text("What colour is the sky on a clear day? One word.")];
        let out = generate(&ask(&user, None), &AtomicBool::new(false), &mut |_| {}).unwrap();
        eprintln!("{out:?}");
        assert_eq!(out.stop, Stop::End);
        assert!(out.text.to_lowercase().contains("blue"), "{}", out.text);
        let schema = r#"{"title":"root","type":"object","additionalProperties":false,"required":["colour"],"x-order":["colour"],"properties":{"colour":{"type":"string"}}}"#;
        let out = generate(&ask(&user, Some(schema)), &AtomicBool::new(false), &mut |_| {}).unwrap();
        eprintln!("{}", out.text);
        assert!(out.text.trim_start().starts_with('{') && out.text.contains("\"colour\""), "{}", out.text);
        let cancel = AtomicBool::new(false);
        cancel.store(true, Ordering::Relaxed);
        let story = [Part::text("Write a long story about a pigeon.")];
        let out = generate(&ask(&story, None), &cancel, &mut |_| {}).unwrap();
        assert_eq!(out.stop, Stop::Cancelled);
    }
}
