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
    /// Set to always ask, and replace what was kept.
    private let regeneration: Regeneration?

    private let lock = NSLock()
    /// Who would answer the requests that were measured and not sent yet, by what they ask.
    private var models: [String: (value: AnsweringModel?, at: ContinuousClock.Instant)] = [:]
    /// Finished replies nobody has accepted yet, by what was asked.
    private var finished: [String: (key: String, reply: String)] = [:]
    private var hasAsked = false
    private var oldestReused: Date?

    public init(_ base: AIBackend, store: HistoryStore, lookupText: String, lookupID: Int64?, regeneration: Regeneration? = nil) {
        self.base = base
        self.store = store
        self.lookupText = lookupText
        self.lookupID = lookupID
        self.regeneration = regeneration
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
        if regeneration == nil, let key = await key(for: request, isSending: false)?.key, store.hasAnswer(for: key) { return true }
        let fits = await base.fits(request)
        // It will be asked another way, though it was answered whole before.
        if let regeneration, fits == false, let asking = await key(for: request, isSending: false) {
            regeneration.supersede(asking.key)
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
        guard let answer = lock.withLock({ finished.removeValue(forKey: Self.content(of: request)) }) else { return }
        guard isKeepable else { regeneration?.spoil(); return }
        if let regeneration, regeneration.stage(answer.reply, for: answer.key) { return }
        if let lookupID { store.keepAnswers([answer.key: answer.reply], lookupText: lookupText, lookupID: lookupID) }
    }

    /// Regenerate: the whole of it worked, so the new answers replace the old. What's accepted from
    /// here on (how the new Translation's words read) is kept at once.
    public func commit() {
        guard let change = regeneration?.finish(), let lookupID else { return }
        store.keepAnswers(change.new, replacing: change.old, lookupText: lookupText, lookupID: lookupID)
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
                    if regeneration == nil, let key, let answer = store.answer(for: key) {
                        lock.withLock { oldestReused = min(oldestReused ?? answer.date, answer.date) }
                        continuation.yield(answer.reply)
                        return continuation.finish()
                    }
                    lock.withLock { hasAsked = true }
                    if let asking {
                        regeneration?.supersede(asking.key, answeredBy: asking.model)
                    } else {
                        // No telling whose answer this will be, so it can't take the old one's place.
                        regeneration?.spoil()
                    }
                    let incomplete = Flag()
                    var asked = request
                    asked.model = asking?.model.found
                    asked.onIncomplete = { [regeneration] in
                        incomplete.set()
                        regeneration?.spoil()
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

/// The new answers of a Regenerate until all of it is in. An Explanation's parts are asked for one at
/// a time, each through a `ReusingBackend` of its own with the account and settings of the moment;
/// this is what they share.
public final class Regeneration: @unchecked Sendable {
    private let lock = NSLock()
    private var staged: [String: String] = [:]
    /// What was asked for, including what had to be asked in parts this time: the old answers to it go,
    /// or they would come back.
    private var superseded: Set<String> = []
    private var model: AnsweringModel?
    /// Some of what's shown isn't worth keeping, or not all of it is one model's: the old answers stay.
    private var isSpoiled = false
    private var isFinished = false

    public init() {}

    func supersede(_ key: String, answeredBy asked: AnsweringModel? = nil) {
        lock.withLock {
            guard !isFinished else { return }
            superseded.insert(key)
            guard let asked else { return }
            if let model, model.identity != asked.identity { isSpoiled = true }
            model = asked
        }
    }

    func spoil() { lock.withLock { isSpoiled = true } }

    /// False once it's finished: nothing is held back any more.
    func stage(_ reply: String, for key: String) -> Bool {
        lock.withLock {
            if !isFinished { staged[key] = reply }
            return !isFinished
        }
    }

    /// The change to make, once; nil if the old answers stay.
    func finish() -> (new: [String: String], old: Set<String>)? {
        lock.withLock {
            guard !isFinished else { return nil }
            isFinished = true
            return isSpoiled || staged.isEmpty ? nil : (staged, superseded)
        }
    }
}

private final class Flag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    func set() { lock.withLock { value = true } }
    var isSet: Bool { lock.withLock { value } }
}
