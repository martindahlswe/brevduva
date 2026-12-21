// Apple's on-device language model (the Foundation Models framework, macOS 26 and later on Apple silicon, with Apple
// Intelligence turned on), for brevduva-llm's `apple` module: a C interface (`@_cdecl`) that Rust calls. build.rs
// compiles it into a static library on Apple-silicon macOS only.
//
// - Only `SystemLanguageModel.default` is used: the model on this Mac. Nothing here uses Private Cloud Compute or any
//   other service, so the mail never leaves the computer.
// - The app runs on macOS 11 and later: everything of the framework is behind `#available(macOS 26.0, *)`, and the
//   framework and Swift's concurrency library are weak-linked (`@_weakLinked`, and the linker does the same for a
//   library none of whose symbols are needed before macOS 26), so older systems start the app as before.
// - Calls block the calling thread (Rust calls them off its async threads); each answer runs in its own session.

import Foundation
@_weakLinked import FoundationModels

/// Whether the model can be used: 0 yes; 1 this Mac can't have Apple Intelligence; 2 Apple Intelligence is off;
/// 3 the model isn't ready (still downloading, or the system is busy with it); 4 unavailable for another reason;
/// 5 macOS is older than 26.
@_cdecl("brevduva_apple_availability")
public func brevduvaAppleAvailability() -> Int32 {
  guard #available(macOS 26.0, *) else { return 5 }
  switch SystemLanguageModel.default.availability {
  case .available: return 0
  case .unavailable(.deviceNotEligible): return 1
  case .unavailable(.appleIntelligenceNotEnabled): return 2
  case .unavailable(.modelNotReady): return 3
  default: return 4
  }
}

/// Whether the model reads and writes the language `code` ("sv", "en"): 1 yes, 0 no.
@_cdecl("brevduva_apple_supports_language")
public func brevduvaAppleSupportsLanguage(_ code: UnsafePointer<CChar>) -> Int32 {
  guard #available(macOS 26.0, *) else { return 0 }
  let wanted = String(cString: code)
  let model = SystemLanguageModel.default
  if model.supportedLanguages.contains(where: { $0.languageCode?.identifier == wanted }) { return 1 }
  return model.supportsLocale(Locale(identifier: wanted)) ? 1 : 0
}

/// A string for Rust, which gives it back to `brevduva_apple_free`.
private func cString(_ s: String) -> UnsafeMutablePointer<CChar>? { strdup(s) }

@_cdecl("brevduva_apple_free")
public func brevduvaAppleFree(_ p: UnsafeMutablePointer<CChar>?) { free(p) }

/// Whether `schema` (a JSON schema, as `GenerationSchema` encodes one) is a shape the framework can guide an answer
/// into: 1 yes; 0 no, with why in `*error` (freed with `brevduva_apple_free`). Needs no model, only macOS 26.
@_cdecl("brevduva_apple_check_schema")
public func brevduvaAppleCheckSchema(
  _ schema: UnsafePointer<CChar>, _ error: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>
) -> Int32 {
  error.pointee = nil
  guard #available(macOS 26.0, *) else {
    error.pointee = cString("this macOS has no on-device model")
    return 0
  }
  do {
    _ = try JSONDecoder().decode(GenerationSchema.self, from: Data(String(cString: schema).utf8))
    return 1
  } catch let e {
    error.pointee = cString("\(e)")
    return 0
  }
}

/// How an answer ended (`brevduva_apple_generate`'s result).
private enum Ended: Int32 {
  case done = 0, timeLimit = 1, cancelled = 2
  case unavailable = 10, tooLong = 11, guardrail = 12, refusal = 13, language = 14, busy = 15, failed = 16, badSchema = 17
}

/// What's shared between the answer and the watcher that stops it: the latest text, and why it was stopped.
private final class Shared: @unchecked Sendable {
  private let lock = NSLock()
  private var _text = ""
  private var _stopped: Ended?
  private var _failure: Error?
  var text: String { lock.lock(); defer { lock.unlock() }; return _text }
  func set(_ t: String) { lock.lock(); _text = t; lock.unlock() }
  var stopped: Ended? { lock.lock(); defer { lock.unlock() }; return _stopped }
  func stop(_ why: Ended) { lock.lock(); if _stopped == nil { _stopped = why }; lock.unlock() }
  var failure: Error? { lock.lock(); defer { lock.unlock() }; return _failure }
  func fail(_ e: Error) { lock.lock(); _failure = e; lock.unlock() }
}

@available(macOS 26.0, *)
private func ended(by error: Error) -> Ended {
  if let e = error as? LanguageModelSession.GenerationError {
    switch e {
    case .exceededContextWindowSize: return .tooLong
    case .guardrailViolation: return .guardrail
    case .refusal: return .refusal
    case .unsupportedLanguageOrLocale: return .language
    case .rateLimited, .concurrentRequests: return .busy
    case .assetsUnavailable: return .unavailable
    case .unsupportedGuide, .decodingFailure: return .badSchema
    default: return .failed
    }
  }
  // newer systems throw their own error type for the same cases: told by its name
  let words = String(describing: error).lowercased()
  if words.contains("contextsize") || words.contains("contextwindow") { return .tooLong }
  if words.contains("guardrail") { return .guardrail }
  if words.contains("refusal") { return .refusal }
  if words.contains("unsupportedlanguage") { return .language }
  if words.contains("ratelimit") || words.contains("concurrent") { return .busy }
  if words.contains("unavailable") { return .unavailable }
  return .failed
}

/// Answers one prompt. `instructions` are the app's own (the session's instructions); `prompt` holds the mail (the
/// model reads it as the user's turn, apart from the instructions). With `schema` (a JSON schema, as
/// `GenerationSchema` encodes one) the answer is JSON of that shape (guided generation). At most `maxTokens` tokens,
/// at `temperature` (0: always the likeliest token), for at most `maxSeconds`. `stopped(ctx)` is asked every tenth of
/// a second (non-zero: stop); `progress(ctx, characters)` hears how much is written, from the calling thread's
/// answer only. The text written (also when cut short) goes to `*text`, a description of a failure to `*error`; both
/// are freed with `brevduva_apple_free`.
@_cdecl("brevduva_apple_generate")
public func brevduvaAppleGenerate(
  _ instructions: UnsafePointer<CChar>,
  _ prompt: UnsafePointer<CChar>,
  _ schema: UnsafePointer<CChar>?,
  _ temperature: Double,
  _ maxTokens: Int32,
  _ maxSeconds: Double,
  _ ctx: UnsafeMutableRawPointer?,
  _ stopped: @convention(c) (UnsafeMutableRawPointer?) -> Int32,
  _ progress: @convention(c) (UnsafeMutableRawPointer?, Int32) -> Void,
  _ text: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>,
  _ error: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>
) -> Int32 {
  text.pointee = nil
  error.pointee = nil
  guard #available(macOS 26.0, *) else {
    error.pointee = cString("this macOS has no on-device model")
    return Ended.unavailable.rawValue
  }
  let instructions = String(cString: instructions), prompt = String(cString: prompt)
  var generationSchema: GenerationSchema?
  if let schema {
    do {
      generationSchema = try JSONDecoder().decode(GenerationSchema.self, from: Data(String(cString: schema).utf8))
    } catch let e {
      text.pointee = cString("")
      error.pointee = cString("the answer's shape could not be read: \(e)")
      return Ended.badSchema.rawValue
    }
  }
  let model = SystemLanguageModel.default
  guard case .available = model.availability else {
    error.pointee = cString("the on-device model is not available")
    return Ended.unavailable.rawValue
  }
  let options = temperature <= 0
    ? GenerationOptions(sampling: .greedy, maximumResponseTokens: Int(maxTokens))
    : GenerationOptions(temperature: temperature, maximumResponseTokens: Int(maxTokens))
  let shared = Shared()
  let finished = DispatchSemaphore(value: 0)
  // the answer, streamed: each snapshot is the whole answer so far
  let task = Task.detached {
    do {
      let session = LanguageModelSession(model: model, instructions: instructions)
      if let generationSchema {
        for try await snapshot in session.streamResponse(to: prompt, schema: generationSchema, options: options) {
          shared.set(snapshot.content.jsonString)
        }
      } else {
        for try await snapshot in session.streamResponse(to: prompt, options: options) {
          shared.set(snapshot.content)
        }
      }
    } catch {
      if !(error is CancellationError) && shared.stopped == nil { shared.fail(error) }
    }
    finished.signal()
  }
  // the watcher: asks whether to stop, tells how far the answer is, and keeps to the time
  let started = Date()
  var told = -1
  while finished.wait(timeout: .now() + .milliseconds(100)) == .timedOut {
    if stopped(ctx) != 0 {
      shared.stop(.cancelled)
      task.cancel()
    } else if Date().timeIntervalSince(started) >= maxSeconds {
      shared.stop(.timeLimit)
      task.cancel()
    }
    let n = shared.text.count
    if n != told {
      told = n
      progress(ctx, Int32(clamping: n))
    }
  }
  text.pointee = cString(shared.text)
  if let why = shared.stopped { return why.rawValue }
  if let failure = shared.failure {
    error.pointee = cString(String(describing: failure))
    return ended(by: failure).rawValue
  }
  progress(ctx, Int32(clamping: shared.text.count))
  return Ended.done.rawValue
}
