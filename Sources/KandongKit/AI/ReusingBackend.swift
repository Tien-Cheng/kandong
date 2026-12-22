import CryptoKit
import Foundation

/// Answers from the Reused answers in History when the same model was asked exactly the same thing
/// before, else asks `base` (see ADR 0011). Made for one Lookup, Retry or Explanation at a time.
///
/// A reply is kept only once `accept` says it was good, so a refusal, an untranslated copy or half an
/// answer is never shown twice.
public final class ReusingBackend: AIBackend, @unchecked Sendable {
    /// Raise when replies are read differently, so older answers aren't used.
    private static let version = "1"
    /// How long a model looked up from the server is trusted: long enough to measure a request and
    /// send it, short enough to notice another model being loaded.
    private static let identityLifetime = Duration.seconds(2)

    private let base: AIBackend
    private let store: HistoryStore
    /// The text looked up, whatever part of it is asked about: deleting its History entry deletes these answers.
    private let lookupText: String
    /// Regenerate: always asks, and replaces what was kept.
    private let regenerates: Bool

    private let lock = NSLock()
    private var identities: [AITask: (value: String?, at: ContinuousClock.Instant)] = [:]
    /// Finished replies nobody has accepted yet, by what was asked.
    private var finished: [String: (key: String, reply: String)] = [:]
    private var superseded: Set<String> = []
    private var hasAsked = false
    private var oldestReused: Date?

    public init(_ base: AIBackend, store: HistoryStore, lookupText: String, regenerates: Bool = false) {
        self.base = base
        self.store = store
        self.lookupText = lookupText
        self.regenerates = regenerates
    }

    public var label: String { base.label }
    public var readingMode: ReadingMode { base.readingMode }
    public func supportsImages() async -> Bool { await base.supportsImages() }
    public func status() async -> BackendStatus { await base.status() }
    public func answeringModel(for task: AITask) async -> String? { await base.answeringModel(for: task) }

    /// When everything so far was answered before: the date of the oldest answer. Nil once `base` was asked.
    public var reusedDate: Date? { lock.withLock { hasAsked ? nil : oldestReused } }

    public func fits(_ request: AIRequest) async -> Bool? {
        // It was answered before, so it fits; measuring may be slow.
        if !regenerates, let key = await key(for: request), store.hasAnswer(for: key) { return true }
        return await base.fits(request)
    }

    public func respond(to request: AIRequest) -> AsyncThrowingStream<String, Error> {
        reusing(request, live: { [base] in base.respond(to: $0) }) { $0 += $1 }
    }

    public func snapshots(of request: AIRequest) -> AsyncThrowingStream<String, Error> {
        reusing(request, live: { [base] in base.snapshots(of: $0) }) { $0 = $1 }
    }

    /// Keeps the reply to `request`, now that it has been read and found good.
    public func accept(_ request: AIRequest) {
        guard let answer = lock.withLock({ finished.removeValue(forKey: Self.content(of: request)) }) else { return }
        lock.withLock { _ = superseded.remove(answer.key) }
        store.keepAnswer(answer.reply, for: answer.key, lookupText: lookupText)
    }

    /// After a Regenerate that worked: drops the old answers to requests whose new reply wasn't good
    /// enough to keep (the rest of it was asked for separately), or they would come back next time.
    public func forgetSuperseded() {
        guard regenerates else { return }
        store.forgetAnswers(for: lock.withLock { superseded })
    }

    // MARK: Plumbing

    private func reusing(
        _ request: AIRequest, live: @escaping @Sendable (AIRequest) -> AsyncThrowingStream<String, Error>,
        add: @escaping @Sendable (inout String, String) -> Void
    ) -> AsyncThrowingStream<String, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    let key = await key(for: request)
                    try Task.checkCancellation()
                    if !regenerates, let key, let answer = store.answer(for: key) {
                        lock.withLock { oldestReused = min(oldestReused ?? answer.date, answer.date) }
                        continuation.yield(answer.reply)
                        return continuation.finish()
                    }
                    lock.withLock {
                        hasAsked = true
                        if let key { superseded.insert(key) }
                    }
                    let incomplete = Flag()
                    var asked = request
                    asked.onIncomplete = { incomplete.set(); request.onIncomplete?() }
                    var reply = ""
                    for try await piece in live(asked) {
                        add(&reply, piece)
                        continuation.yield(piece)
                    }
                    // A cancelled stream may end without an error, partway through.
                    try Task.checkCancellation()
                    if let key, !incomplete.isSet {
                        lock.withLock { finished[Self.content(of: request)] = (key, reply) }
                    }
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    /// Nil when the answer can't be reused: an image, or no telling which model would answer.
    private func key(for request: AIRequest) async -> String? {
        guard request.image == nil, let model = await model(for: request.task) else { return nil }
        return Self.digest([Self.version, model, Self.content(of: request)])
    }

    private func model(for task: AITask) async -> String? {
        if let known = lock.withLock({ identities[task] }), .now - known.at < Self.identityLifetime { return known.value }
        let value = await base.answeringModel(for: task)
        // Stopped while finding out: that says nothing about the model.
        if !Task.isCancelled { lock.withLock { identities[task] = (value, .now) } }
        return value
    }

    /// Everything the model is told.
    private static func content(of request: AIRequest) -> String {
        let schema = request.schema.flatMap { try? $0.encoded() }.map { String(decoding: $0, as: UTF8.self) } ?? ""
        return digest([request.system, request.user, schema, request.task.rawValue])
    }

    private static func digest(_ parts: [String]) -> String {
        var hash = SHA256()
        for part in parts {
            // Lengths first, so text can't move between parts unnoticed.
            hash.update(data: Data("\(part.utf8.count):".utf8))
            hash.update(data: Data(part.utf8))
        }
        return hash.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

private final class Flag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    func set() { lock.withLock { value = true } }
    var isSet: Bool { lock.withLock { value } }
}
