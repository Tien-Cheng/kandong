import Foundation
import Testing
@testable import KandongKit

/// Answers with a numbered reply, so a reused one can be told from a new one.
private final class NumberedBackend: AIBackend, @unchecked Sendable {
    enum Habit { case answers, stopsEarly, fails, hangsAfterFirstPiece }

    let label = "Numbered"
    var model: String? = "model-a"
    var habit = Habit.answers
    /// Turns the number of the request into the reply.
    var reply: @Sendable (Int, AIRequest) -> String = { number, _ in "reply \(number)" }
    var readingMode = ReadingMode.off
    private let lock = NSLock()
    private var sent = 0
    private var measured = 0

    var asked: Int { lock.withLock { sent } }
    var timesMeasured: Int { lock.withLock { measured } }

    func supportsImages() async -> Bool { false }
    func fits(_ request: AIRequest) async -> Bool? { lock.withLock { measured += 1 }; return true }
    func answeringModel(for task: AITask) async -> String? { model }
    func respond(to request: AIRequest) -> AsyncThrowingStream<String, Error> {
        let number = lock.withLock { sent += 1; return sent }
        return AsyncThrowingStream { continuation in
            continuation.yield(reply(number, request))
            switch habit {
            case .answers: continuation.finish()
            case .stopsEarly: request.onIncomplete?(); continuation.finish()
            case .fails: continuation.finish(throwing: BackendError.cutOff(name: "Numbered"))
            case .hangsAfterFirstPiece: break
            }
        }
    }
}

@Suite(.timeLimit(.minutes(1))) struct ReusingBackendTests {
    private let store = try! HistoryStore.inMemory()
    private let base = NumberedBackend()

    private func reusing(_ text: String = "你好", regenerates: Bool = false) -> ReusingBackend {
        ReusingBackend(base, store: store, lookupText: text, regenerates: regenerates)
    }

    /// Asks through a new wrapper, as each Lookup does, and accepts the reply.
    @discardableResult
    private func ask(_ request: AIRequest = AIRequest(system: "s", user: "u"), lookup: String = "你好", regenerates: Bool = false) async throws -> String {
        let backend = reusing(lookup, regenerates: regenerates)
        let reply = try await backend.complete(request)
        backend.accept(request)
        return reply
    }

    @Test func reusesAnIdenticalRequest() async throws {
        #expect(try await ask() == "reply 1")
        let again = reusing()
        let request = AIRequest(system: "s", user: "u")
        #expect(await again.fits(request) == true)
        #expect(base.timesMeasured == 0)
        #expect(try await again.complete(request) == "reply 1")
        #expect(again.reusedDate != nil)
        var snapshots: [String] = []
        for try await snapshot in reusing().snapshots(of: request) { snapshots.append(snapshot) }
        #expect(snapshots == ["reply 1"])
        #expect(base.asked == 1)
    }

    @Test func anyChangeAsksAgain() async throws {
        try await ask()
        var asked = 1
        for request in [
            AIRequest(system: "s2", user: "u"), AIRequest(system: "s", user: "u2"), AIRequest(system: "su", user: ""),
            AIRequest(system: "s", user: "u", schema: ["type": "object"]), AIRequest(system: "s", user: "u", task: .explain),
        ] {
            try await ask(request)
            asked += 1
            #expect(base.asked == asked)
        }
        base.model = "model-b"
        #expect(try await ask() == "reply \(asked + 1)")
        // Back to the first model: its own answer is still there.
        base.model = "model-a"
        #expect(try await ask() == "reply 1")
    }

    @Test func neverReusesWhenTheModelIsUnknownOrForImages() async throws {
        base.model = nil
        try await ask()
        try await ask()
        #expect(base.asked == 2)
        base.model = "model-a"
        let image = AIRequest(system: "s", user: "u", image: Data([1]))
        try await ask(image)
        try await ask(image)
        #expect(base.asked == 4)
    }

    @Test func keepsOnlyAcceptedReplies() async throws {
        let request = AIRequest(system: "s", user: "u")
        _ = try await reusing().complete(request)
        #expect(try await ask() == "reply 2")
    }

    @Test(arguments: [true, false]) func neverKeepsHalfAReply(fails: Bool) async throws {
        base.habit = fails ? .fails : .stopsEarly
        let backend = reusing(), request = AIRequest(system: "s", user: "u")
        _ = try? await backend.complete(request)
        backend.accept(request)
        base.habit = .answers
        #expect(try await ask() == "reply 2")
    }

    @Test func neverKeepsACancelledReply() async throws {
        base.habit = .hangsAfterFirstPiece
        let backend = reusing(), request = AIRequest(system: "s", user: "u")
        let (started, signal) = AsyncStream.makeStream(of: Void.self)
        let task = Task {
            for try await _ in backend.respond(to: request) { signal.yield() }
        }
        for await _ in started { break }
        task.cancel()
        _ = await task.result
        backend.accept(request)
        base.habit = .answers
        #expect(try await ask() == "reply 2")
    }

    @Test func regenerateReplaces() async throws {
        try await ask()
        #expect(try await ask(regenerates: true) == "reply 2")
        #expect(try await ask() == "reply 2")
    }

    @Test func aFailedRegenerateKeepsTheOldAnswer() async throws {
        try await ask()
        base.habit = .fails
        await #expect(throws: BackendError.self) { try await ask(regenerates: true) }
        base.habit = .answers
        #expect(try await ask() == "reply 1")
    }

    @Test func aRegenerateFinishedOtherwiseDropsTheOldAnswer() async throws {
        try await ask()
        let backend = reusing(regenerates: true)
        _ = try await backend.complete(AIRequest(system: "s", user: "u"))
        backend.forgetSuperseded()
        #expect(try await ask() == "reply 3")
    }

    @Test func reusedDateIsNilOnceAnythingIsAsked() async throws {
        try await ask()
        let backend = reusing()
        _ = try await backend.complete(AIRequest(system: "s", user: "u"))
        #expect(backend.reusedDate != nil)
        _ = try await backend.complete(AIRequest(system: "s", user: "new"))
        #expect(backend.reusedDate == nil)
    }

    @Test func deletingALookupDeletesItsAnswers() async throws {
        let id = store.record(source: .selection, direction: .learn, text: "你好")
        try await ask()
        try await ask(AIRequest(system: "s", user: "a passage of it", task: .explain))
        try await ask(AIRequest(system: "s", user: "other"), lookup: "再见")
        store.delete(id: id)
        #expect(try await ask(AIRequest(system: "s", user: "other"), lookup: "再见") == "reply 3")
        #expect(try await ask() == "reply 4")
        #expect(try await ask(AIRequest(system: "s", user: "a passage of it", task: .explain)) == "reply 5")
    }

    @Test func answersExpireFromWhenTheyWereLastUsed() {
        let now = Date(), day = 86_400.0
        store.keepAnswer("unused", for: "a", lookupText: "x", date: now.addingTimeInterval(-100 * day))
        store.keepAnswer("used", for: "b", lookupText: "x", date: now.addingTimeInterval(-100 * day))
        _ = store.answer(for: "b", now: now.addingTimeInterval(-10 * day))
        store.prune(olderThanDays: 90, now: now)
        #expect(!store.hasAnswer(for: "a"))
        #expect(store.answer(for: "b")?.reply == "used")
        // Using it doesn't make it a newer answer.
        #expect(store.answer(for: "b").map { now.timeIntervalSince($0.date) > 99 * day } == true)
    }
}

@Suite struct AnsweringModelTests {
    @Test func changesWithEndpointModelAndThinkingButNotName() async {
        var config = BackendConfig.openAI(.other, name: "One")
        config.openAI?.baseURL = "http://localhost:1/v1"
        config.openAI?.model = "m"
        func identity(_ edit: (inout BackendConfig) -> Void = { _ in }) async -> String? {
            var changed = config
            edit(&changed)
            return await OpenAICompatibleBackend(config: changed).answeringModel(for: .translate)
        }
        let original = await identity()
        #expect(original != nil)
        #expect(await identity { $0.name = "Two"; $0.id = "other" } == original)
        #expect(await identity { $0.openAI?.baseURL = "http://localhost:1/v1/" } == original)
        #expect(await identity { $0.openAI?.model = "n" } != original)
        #expect(await identity { $0.openAI?.baseURL = "http://localhost:2/v1" } != original)
        #expect(await identity { $0.reasoning.translate = "high" } != original)
        #expect(await identity { $0.reasoning.explain = "high" } == original)
        // No model set and no server to ask.
        #expect(await identity { $0.openAI?.model = "" } == nil)
    }

    @Test func claudeAndAppleAreToldApart() async {
        var claude = BackendConfig.anthropic()
        claude.anthropic?.model = "claude"
        let first = await AnthropicBackend(config: claude).answeringModel(for: .translate)
        claude.anthropic?.model = "claude-2"
        #expect(first != nil)
        #expect(await AnthropicBackend(config: claude).answeringModel(for: .translate) != first)
        claude.anthropic?.model = ""
        #expect(await AnthropicBackend(config: claude).answeringModel(for: .translate) == nil)
        #expect(await AppleIntelligenceBackend().answeringModel(for: .translate) != nil)
    }
}

/// Whole Lookups through `LookupEngine`.
@Suite(.enabled(if: TestData.hasDictionary, "run scripts/fetch-data.sh"), .timeLimit(.minutes(1)))
struct ReusedLookupTests {
    private let store = try! HistoryStore.inMemory()
    private let base = NumberedBackend()
    private let workspace = Workspace(folder: FileManager.default.temporaryDirectory.appendingPathComponent("kandong-reuse-\(UUID().uuidString)"))
    private let text = "今天内卷很严重。"

    private func engine() throws -> LookupEngine {
        try workspace.ensureExists()
        return LookupEngine(analyzer: TestData.analyzer!, workspace: workspace)
    }

    private func reusing(regenerates: Bool = false) -> ReusingBackend {
        ReusingBackend(base, store: store, lookupText: text, regenerates: regenerates)
    }

    @Test func aTermOrContextChangesTheAnswerOnlyWhereItApplies() async throws {
        let engine = try engine()
        base.reply = { number, _ in #"{"translation": "Competition is fierce today, number \#(number)."}"# }
        func learn() async throws -> String { try await engine.learn(engine.offline(text), backend: reusing()).translation }
        let first = try await learn()
        #expect(try await learn() == first)
        try workspace.saveTerms([Term(chinese: "图书馆", english: "library")])
        #expect(try await learn() == first)
        try workspace.saveTerms([Term(chinese: "内卷", english: "rat race")])
        let second = try await learn()
        #expect(second != first)
        try "I read the news.".write(to: workspace.contextURL, atomically: true, encoding: .utf8)
        #expect(try await learn() != second)
        #expect(base.asked == 3)
    }

    @Test func anUntranslatedReplyIsNotKept() async throws {
        let engine = try engine()
        // Copies the text the first time; its parts are then translated one by one.
        base.reply = { [text] number, _ in #"{"translation": "\#(number == 1 ? text : "Competition is fierce today, number \(number).")"}"# }
        _ = try await engine.learn(engine.offline(text), backend: reusing())
        let asked = base.asked
        #expect(asked > 1)
        let translation = try await engine.learn(engine.offline(text), backend: reusing()).translation
        #expect(base.asked == asked + 1)
        #expect(translation == "Competition is fierce today, number \(asked + 1).")
    }

    @Test func reverseIsReusedWithItsNote() async throws {
        let engine = try engine()
        base.reply = { number, _ in #"{"chinese": "你好", "note": "note \#(number)"}"# }
        _ = try await engine.reverse("Hello", backend: reusing())
        #expect(try await engine.reverse("Hello", backend: reusing()).reply == ReverseReply(chinese: "你好", note: "note 1"))
        #expect(base.asked == 1)
    }

    @Test func explanationsAreReusedAndFollowTheirTranslation() async throws {
        let engine = try engine()
        func explain(_ translation: String, regenerates: Bool = false) async throws -> String {
            var result = ""
            for try await delta in engine.explain(text, translation: translation, backend: reusing(regenerates: regenerates)) { result += delta }
            return result
        }
        #expect(try await explain("A") == "reply 1")
        #expect(try await explain("A") == "reply 1")
        #expect(try await explain("B") == "reply 2")
        #expect(try await explain("A", regenerates: true) == "reply 3")
        #expect(try await explain("A") == "reply 3")
        base.habit = .stopsEarly
        #expect(try await explain("C") == "reply 4")
        #expect(try await explain("C") == "reply 5")
    }

    @Test func passagesAreReusedOnlyWhenAllWereTranslated() async throws {
        let engine = try engine()
        let long = (1...3).map { _ in String(repeating: "今天天气很好，我们去公园散步。", count: 5) }.joined(separator: "\n\n")
        let analysis = engine.offline(long)
        let wanted = analysis.passages.map(\.passage)
        #expect(wanted.count == 3)
        let drops = Switch()
        base.reply = { _, request in
            let keys = request.user.matches(of: #/\[(p\d+)\]/#).map { String($0.1) }
            let kept = drops.isOn && keys.count > 1 ? Array(keys.dropLast()) : keys
            let english = String(repeating: "word ", count: 40)
            return #"{"passages": {"# + kept.map { #""\#($0)": "\#(english)""# }.joined(separator: ", ") + "}}"
        }
        drops.isOn = true
        #expect(try await engine.learnPassages(analysis, wanted: wanted, backend: reusing()).replies.texts.count == 3)
        #expect(base.asked == 2)
        // The incomplete reply wasn't kept, so the whole text is asked for again.
        drops.isOn = false
        #expect(try await engine.learnPassages(analysis, wanted: wanted, backend: reusing()).replies.texts.count == 3)
        #expect(base.asked == 3)
        #expect(try await engine.learnPassages(analysis, wanted: wanted, backend: reusing()).replies.texts.count == 3)
        #expect(base.asked == 3)
    }
}

private final class Switch: @unchecked Sendable { var isOn = false }
