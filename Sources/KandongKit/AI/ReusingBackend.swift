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
    /// How long a model looked up to measure a request is still right for sending it.
    private static let modelLifetime = Duration.seconds(2)

    private let base: AIBackend
    private let store: HistoryStore
    /// The text looked up, whatever part of it is asked about. Answers belong to it alone, so deleting
    /// its History entry deletes them all.
    private let lookupText: String
    /// Its History entry; without one, nothing is kept.
    private let lookupID: Int64?
    /// Regenerate: always asks, and replaces what was kept once `commit` says it all worked.
    private let regenerates: Bool

    private let lock = NSLock()
    /// Who would answer the requests that were measured and not sent yet, by what they ask.
    private var models: [String: (value: AnsweringModel?, at: ContinuousClock.Instant)] = [:]
    /// Finished replies nobody has accepted yet, by what was asked.
    private var finished: [String: (key: String, reply: String)] = [:]
    /// Regenerate: the new answers, and what was asked for, until `commit`.
    private var staged: [String: String] = [:]
    private var superseded: Set<String> = []
    /// Regenerate: part of what's shown isn't worth keeping, so the old answers stay.
    private var isSpoiled = false
    private var isCommitted = false
    private var hasAsked = false
    private var oldestReused: Date?

    public init(_ base: AIBackend, store: HistoryStore, lookupText: String, lookupID: Int64?, regenerates: Bool = false) {
        self.base = base
        self.store = store
        self.lookupText = lookupText
        self.lookupID = lookupID
        self.regenerates = regenerates
    }

    public var label: String { base.label }
    public var readingMode: ReadingMode { base.readingMode }
    public func supportsImages() async -> Bool { await base.supportsImages() }
    public func status() async -> BackendStatus { await base.status() }
    public func answeringModel(for task: AITask) async -> AnsweringModel? { await base.answeringModel(for: task) }

    /// When everything so far was answered before: the date of the oldest answer. Nil once `base` was asked.
    public var reusedDate: Date? { lock.withLock { hasAsked ? nil : oldestReused } }

    public func fits(_ request: AIRequest) async -> Bool? {
        // It was answered before, so it fits; measuring may be slow.
        if !regenerates, let key = await key(for: request, isSending: false)?.key, store.hasAnswer(for: key) { return true }
        let fits = await base.fits(request)
        // It will be asked another way, though it was answered whole before.
        if regenerates, fits == false, let key = await key(for: request, isSending: false)?.key {
            lock.withLock { if !isCommitted { superseded.insert(key) } }
        }
        return fits
    }

    public func respond(to request: AIRequest) -> AsyncThrowingStream<String, Error> {
        reusing(request, live: { [base] in base.respond(to: $0) }) { $0 += $1 }
    }

    public func snapshots(of request: AIRequest) -> AsyncThrowingStream<String, Error> {
        reusing(request, live: { [base] in base.snapshots(of: $0) }) { $0 = $1 }
    }

    /// Keeps the reply to `request`, now that it has been read; a Regenerate's waits for `commit`.
    public func accept(_ request: AIRequest, isKeepable: Bool) {
        let ready: [String: String] = lock.withLock {
            guard let answer = finished.removeValue(forKey: Self.content(of: request)) else { return [:] }
            guard isKeepable else { isSpoiled = true; return [:] }
            guard regenerates, !isCommitted else { return [answer.key: answer.reply] }
            staged[answer.key] = answer.reply
            return [:]
        }
        if !ready.isEmpty, let lookupID { store.keepAnswers(ready, lookupText: lookupText, lookupID: lookupID) }
    }

    /// Regenerate: the whole of it worked, so the new answers replace the old. That includes old answers
    /// to requests that this time had to be asked in parts, or they would come back. If some of it
    /// isn't worth keeping, nothing changes. What's accepted from here on (how the new Translation's
    /// words read) is kept at once.
    public func commit() {
        guard regenerates else { return }
        let change: (new: [String: String], old: Set<String>)? = lock.withLock {
            guard !isCommitted else { return nil }
            isCommitted = true
            defer { staged = [:]; superseded = [] }
            return isSpoiled || staged.isEmpty ? nil : (staged, superseded)
        }
        if let change, let lookupID {
            store.keepAnswers(change.new, replacing: change.old, lookupText: lookupText, lookupID: lookupID)
        }
    }

    // MARK: Plumbing

    private func reusing(
        _ request: AIRequest, live: @escaping @Sendable (AIRequest) -> AsyncThrowingStream<String, Error>,
        add: @escaping @Sendable (inout String, String) -> Void
    ) -> AsyncThrowingStream<String, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    let asking = await key(for: request, isSending: true)
                    let key = asking?.key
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
                    asked.model = asking?.model.found
                    asked.onIncomplete = { [self] in
                        incomplete.set()
                        lock.withLock { isSpoiled = true }
                        request.onIncomplete?()
                    }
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
    private func key(for request: AIRequest, isSending: Bool) async -> (key: String, model: AnsweringModel)? {
        guard request.image == nil else { return nil }
        let content = Self.content(of: request)
        let known = lock.withLock { isSending ? models.removeValue(forKey: content) : models[content] }
        let model: AnsweringModel?
        if let known, .now - known.at < Self.modelLifetime {
            model = known.value
        } else {
            model = await base.answeringModel(for: request.task)
            // Stopped while finding out: that says nothing about the model.
            if !isSending, !Task.isCancelled { lock.withLock { models[content] = (model, .now) } }
        }
        return model.map { (Self.digest([Self.version, $0.identity, lookupText, content]), $0) }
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
