//! brevduva-llm: a language model on this computer, for the smart features (summaries, suggested replies, what to do,
//! search in plain words). It wraps llama.cpp (the `llama-cpp-2` binding): load a GGUF file, then answer one prompt at
//! a time with a token limit, a time limit and a way to stop. Nothing here goes on the network.
//!
//! The model's output is untrusted text: callers parse it and show it as plain text only.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{LlamaChatMessage, LlamaChatTemplate, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("the language model could not start: {0}")]
    Backend(String),
    #[error("the model file could not be loaded: {0}")]
    Load(String),
    #[error("the text is too long for the model ({tokens} tokens, room for {room})")]
    TooLong { tokens: usize, room: usize },
    #[error("the model stopped working: {0}")]
    Failed(String),
}

/// llama.cpp is set up once per process (a second `init` is refused), with its own logging silenced.
fn backend() -> Result<&'static LlamaBackend, LlmError> {
    static BACKEND: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();
    BACKEND
        .get_or_init(|| {
            let mut b = LlamaBackend::init().map_err(|e| e.to_string())?;
            b.void_logs();
            Ok(b)
        })
        .as_ref()
        .map_err(|e| LlmError::Backend(e.clone()))
}

/// Whether the file starts as a GGUF model does ("GGUF").
pub fn is_gguf(path: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    let mut magic = [0u8; 4];
    let mut f = std::fs::File::open(path)?;
    Ok(f.read_exact(&mut magic).is_ok() && &magic == b"GGUF")
}

/// One question for the model.
#[derive(Debug, Clone)]
pub struct Request<'a> {
    /// The instructions (the chat's system message).
    pub system: &'a str,
    /// The material and the question (the user message).
    pub user: &'a str,
    /// A GBNF grammar the answer must follow (llama.cpp's grammar sampler), with `root` as its first rule.
    pub grammar: Option<&'a str>,
    /// At most this many tokens are written.
    pub max_tokens: usize,
    /// It stops after this long (the answer so far is kept).
    pub max_time: Duration,
    /// 0 picks the likeliest token each time.
    pub temperature: f32,
}

/// Why the answer ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The model was done.
    End,
    TokenLimit,
    TimeLimit,
    Cancelled,
}

/// The answer.
#[derive(Debug, Clone)]
pub struct Output {
    pub text: String,
    pub prompt_tokens: usize,
    pub tokens: usize,
    pub stop: Stop,
    pub elapsed: Duration,
}

/// A loaded model. Send and Sync; one answer at a time is the caller's business (each answer has its own context).
pub struct Model {
    model: LlamaModel,
    path: PathBuf,
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model").field("path", &self.path).finish()
    }
}

/// The threads for the CPU's share of the work: all but one core (left for the app), at most 8.
fn threads() -> i32 {
    let n = std::thread::available_parallelism().map_or(4, |n| n.get());
    i32::try_from(n.saturating_sub(1).clamp(1, 8)).unwrap_or(4)
}

const BATCH: usize = 512;

impl Model {
    /// Loads a GGUF file. Slow (seconds): call it off the async threads.
    pub fn load(path: &Path) -> Result<Model, LlmError> {
        if !is_gguf(path).map_err(|e| LlmError::Load(e.to_string()))? {
            return Err(LlmError::Load("not a GGUF model file".into()));
        }
        let backend = backend()?;
        // every layer on the GPU where there is one (Metal on Apple silicon); with none, this changes nothing
        let params = LlamaModelParams::default().with_n_gpu_layers(999);
        let model = LlamaModel::load_from_file(backend, path, &params).map_err(|e| LlmError::Load(e.to_string()))?;
        Ok(Model { model, path: path.to_path_buf() })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The most tokens the model was trained to read at once.
    pub fn context_size(&self) -> usize {
        self.model.n_ctx_train() as usize
    }

    /// How many tokens `text` is.
    pub fn count_tokens(&self, text: &str) -> usize {
        self.model.vocab().tokenize(text.as_bytes(), false, false).len()
    }

    /// The prompt as the model's chat template writes it (ChatML when the model has none llama.cpp knows: the Qwen
    /// models use it).
    fn prompt(&self, system: &str, user: &str) -> Result<String, LlmError> {
        let msg = |role: &str, content: &str| LlamaChatMessage::new(role.into(), content.into()).map_err(|e| LlmError::Failed(e.to_string()));
        let chat = [msg("system", system)?, msg("user", user)?];
        let own = self.model.chat_template(None).ok().and_then(|t| self.model.apply_chat_template(&t, &chat, true).ok());
        match own {
            Some(p) => Ok(p),
            None => {
                let chatml = LlamaChatTemplate::new("chatml").map_err(|e| LlmError::Failed(e.to_string()))?;
                self.model.apply_chat_template(&chatml, &chat, true).map_err(|e| LlmError::Failed(e.to_string()))
            }
        }
    }

    /// Answers one request. `cancel` stops it (checked after every token); `progress` hears the number of tokens
    /// written so far.
    pub fn generate(&self, req: &Request<'_>, cancel: &AtomicBool, progress: &mut dyn FnMut(usize)) -> Result<Output, LlmError> {
        let started = Instant::now();
        let backend = backend()?;
        let prompt = self.prompt(req.system, req.user)?;
        let vocab = self.model.vocab();
        // the template already holds the special tokens; parse them as such
        let tokens = vocab.tokenize(prompt.as_bytes(), false, true);
        let room = self.context_size();
        if tokens.len() + req.max_tokens > room {
            return Err(LlmError::TooLong { tokens: tokens.len(), room: room.saturating_sub(req.max_tokens) });
        }
        let n_ctx = (tokens.len() + req.max_tokens + 8).div_ceil(256) * 256;
        let n_ctx = u32::try_from(n_ctx.min(room)).unwrap_or(u32::MAX);
        let params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(n_ctx))
            .with_n_batch(BATCH as u32)
            .with_n_threads(threads())
            .with_n_threads_batch(threads());
        let mut ctx = self.model.new_context(backend, params).map_err(|e| LlmError::Failed(e.to_string()))?;

        // the prompt, a batch at a time; only its last token's logits are needed
        let mut batch = LlamaBatch::new(BATCH, 1);
        let last = tokens.len().saturating_sub(1);
        for (n, chunk) in tokens.chunks(BATCH).enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(Output { text: String::new(), prompt_tokens: tokens.len(), tokens: 0, stop: Stop::Cancelled, elapsed: started.elapsed() });
            }
            batch.clear();
            for (i, t) in chunk.iter().enumerate() {
                let at = n * BATCH + i;
                batch.add(*t, at as i32, &[0], at == last).map_err(|e| LlmError::Failed(e.to_string()))?;
            }
            ctx.decode(&mut batch).map_err(|e| LlmError::Failed(e.to_string()))?;
        }

        let mut chain = Vec::new();
        if let Some(g) = req.grammar {
            chain.push(LlamaSampler::grammar(&self.model, g, "root").map_err(|e| LlmError::Failed(format!("grammar: {e}")))?);
        }
        chain.push(LlamaSampler::penalties(self.model.n_vocab(), 64, 1.1, 0.0, 0.0));
        if req.temperature > 0.0 {
            chain.extend([LlamaSampler::top_k(40), LlamaSampler::top_p(0.9, 1), LlamaSampler::temp(req.temperature), LlamaSampler::dist(1234)]);
        } else {
            chain.push(LlamaSampler::greedy());
        }
        let mut sampler = LlamaSampler::chain_simple(chain);

        let mut out = Vec::new();
        let mut written = 0;
        let mut pos = tokens.len() as i32;
        let mut logits_at = batch.n_tokens() - 1;
        let stop = loop {
            if cancel.load(Ordering::Relaxed) {
                break Stop::Cancelled;
            }
            if written >= req.max_tokens {
                break Stop::TokenLimit;
            }
            if started.elapsed() >= req.max_time {
                break Stop::TimeLimit;
            }
            // (sample also accepts the token: the grammar and the penalties move on with it)
            let token = sampler.sample(&ctx, logits_at);
            if vocab.is_eog(token) {
                break Stop::End;
            }
            out.extend(vocab.token_to_piece(token, false, None));
            written += 1;
            progress(written);
            batch.clear();
            batch.add(token, pos, &[0], true).map_err(|e| LlmError::Failed(e.to_string()))?;
            pos += 1;
            logits_at = 0;
            ctx.decode(&mut batch).map_err(|e| LlmError::Failed(e.to_string()))?;
        };
        Ok(Output { text: String::from_utf8_lossy(&out).into_owned(), prompt_tokens: tokens.len(), tokens: written, stop, elapsed: started.elapsed() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_a_gguf_file_by_its_start() {
        let dir = std::env::temp_dir().join(format!("brevduva-llm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (yes, no, short) = (dir.join("a.gguf"), dir.join("b.gguf"), dir.join("c.gguf"));
        std::fs::write(&yes, b"GGUF\x03\x00\x00\x00rest").unwrap();
        std::fs::write(&no, b"<html>not a model</html>").unwrap();
        std::fs::write(&short, b"GG").unwrap();
        assert!(is_gguf(&yes).unwrap());
        assert!(!is_gguf(&no).unwrap());
        assert!(!is_gguf(&short).unwrap());
        assert!(is_gguf(&dir.join("missing.gguf")).is_err());
        assert!(matches!(Model::load(&no), Err(LlmError::Load(_))));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// With `BREVDUVA_TEST_MODEL` set to a GGUF file: loads it and answers a short question, within a grammar.
    #[test]
    #[ignore = "needs a model file (BREVDUVA_TEST_MODEL)"]
    fn answers_with_a_real_model() {
        let path = std::env::var("BREVDUVA_TEST_MODEL").expect("BREVDUVA_TEST_MODEL");
        let t = Instant::now();
        let model = Model::load(Path::new(&path)).unwrap();
        eprintln!("loaded in {:?}", t.elapsed());
        let cancel = AtomicBool::new(false);
        let req = Request {
            system: "Answer with one word.",
            user: "What colour is the sky on a clear day?",
            grammar: Some(r#"root ::= [A-Za-z]+"#),
            max_tokens: 8,
            max_time: Duration::from_secs(60),
            temperature: 0.0,
        };
        let out = model.generate(&req, &cancel, &mut |_| {}).unwrap();
        eprintln!("{out:?}");
        assert!(out.text.chars().all(|c| c.is_ascii_alphabetic()) && !out.text.is_empty(), "{}", out.text);
        cancel.store(true, Ordering::Relaxed);
        let stopped = model.generate(&Request { grammar: None, ..req }, &cancel, &mut |_| {}).unwrap();
        assert_eq!(stopped.stop, Stop::Cancelled);
    }
}
