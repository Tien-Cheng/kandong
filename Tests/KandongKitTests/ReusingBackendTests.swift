import Foundation
import SQLite3
import Testing
@testable import KandongKit

/// Answers with a numbered reply, so a reused one can be told from a new one.
private final class NumberedBackend: AIBackend, @unchecked Sendable {
    enum Habit { case answers, stopsEarly, fails, hangsAfterFirstPiece }

    let label = "Numbered"
    var model: String? = "model-a"
    /// Whether the model had to be looked up.
    var found = false
    var habit = Habit.answers
    var fitting = true
    /// Turns the number of the request into the reply.
    var reply: @Sendable (Int, AIRequest) -> String = { number, _ in "reply \(number)" }
    var readingMode = ReadingMode.off
    private let lock = NSLock()
    private var sent = 0
    private var measured = 0

    var asked: Int { lock.withLock { sent } }
    var timesMeasured: Int { lock.withLock { measured } }

    func supportsImages() async -> Bool { false }
    func fits(_ request: AIRequest) async -> Bool? { lock.withLock { measured += 1 }; return fitting }
    func answeringModel(for task: AITask) async -> AnsweringModel? { model.map { AnsweringModel($0, found: found ? $0 : nil) } }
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

    private let ids: [String: Int64]

    init() {
        let store = store
        ids = Dictionary(uniqueKeysWithValues: ["你好", "再见"].map { ($0, store.record(source: .selection, direction: .learn, text: $0)!) })
    }

    private func reusing(_ text: String = "你好", regenerates: Bool = false) -> ReusingBackend {
        ReusingBackend(base, store: store, lookupText: text, lookupID: ids[text], regeneration: regenerates ? Regeneration() : nil)
    }

    /// Asks through a new wrapper, as each Lookup does, and accepts the reply.
    @discardableResult
    private func ask(_ request: AIRequest = AIRequest(system: "s", user: "u"), lookup: String = "你好", regenerates: Bool = false) async throws -> String {
        let backend = reusing(lookup, regenerates: regenerates)
        let reply = try await backend.complete(request)
        backend.accept(request, isKeepable: true)
        backend.commit()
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
        backend.accept(request, isKeepable: true)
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
        backend.accept(request, isKeepable: true)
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

    /// The whole text had to be asked in parts this time: the parts replace the old answer to it.
    @Test func aRegenerateInPartsDropsTheOldWhole() async throws {
        try await ask()
        let backend = reusing(regenerates: true), part = AIRequest(system: "s", user: "part")
        _ = try await backend.complete(AIRequest(system: "s", user: "u"))
        _ = try await backend.complete(part)
        backend.accept(part, isKeepable: true)
        backend.commit()
        #expect(try await ask(part) == "reply 3")
        #expect(try await ask() == "reply 4")
    }

    /// It was answered whole before, but no longer fits, so it's never even sent.
    @Test func aRegenerateThatNoLongerFitsDropsTheOldWhole() async throws {
        try await ask()
        let backend = reusing(regenerates: true), part = AIRequest(system: "s", user: "part")
        base.fitting = false
        #expect(await backend.fits(AIRequest(system: "s", user: "u")) == false)
        base.fitting = true
        _ = try await backend.complete(part)
        backend.accept(part, isKeepable: true)
        #expect(await reusing().fits(AIRequest(system: "s", user: "u")) == true)
        #expect(store.answerCount == 1)
        backend.commit()
        #expect(try await ask(part) == "reply 2")
        #expect(try await ask() == "reply 3")
    }

    /// An Explanation regenerated part by part, as Explain Next asks for them.
    @Test func partsReplaceTheOldOnesOnlyTogether() async throws {
        let parts = ["1", "2"].map { AIRequest(system: "s", user: $0, task: .explain) }
        for part in parts { try await ask(part) }
        let regeneration = Regeneration()
        var backend = reusing()
        for (index, part) in parts.enumerated() {
            // Each with a wrapper of its own, as the account or settings may have changed.
            backend = ReusingBackend(base, store: store, lookupText: "你好", lookupID: ids["你好"], regeneration: regeneration)
            #expect(try await ask(part) == "reply \(index + 1)")
            _ = try await backend.complete(part)
            backend.accept(part, isKeepable: true)
        }
        #expect(try await ask(parts[0]) == "reply 1")
        backend.commit()
        #expect(try await ask(parts[0]) == "reply 3")
        #expect(try await ask(parts[1]) == "reply 4")
    }

    /// Partway through, the model changes or can't be told: the parts don't belong together.
    @Test(arguments: ["model-b", nil]) func partsOfDifferentModelsReplaceNothing(second: String?) async throws {
        let parts = ["1", "2"].map { AIRequest(system: "s", user: $0, task: .explain) }
        for part in parts { try await ask(part) }
        let backend = reusing(regenerates: true)
        for (part, model) in zip(parts, ["model-a", second]) {
            base.model = model
            _ = try await backend.complete(part)
            backend.accept(part, isKeepable: true)
        }
        backend.commit()
        base.model = "model-a"
        #expect(try await ask(parts[0]) == "reply 1")
        #expect(try await ask(parts[1]) == "reply 2")
    }

    /// Another process has the database: the Lookup isn't saved, so nothing is kept in another's name.
    @Test func aLookupThatWasntSavedKeepsNothing() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString)/history.sqlite")
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let store = try HistoryStore(url: url)
        let first = try #require(store.record(source: .selection, direction: .learn, text: "A"))
        var db: OpaquePointer?
        sqlite3_open(url.path, &db)
        defer { sqlite3_close(db) }
        sqlite3_exec(db, "BEGIN IMMEDIATE", nil, nil, nil)
        #expect(store.record(source: .selection, direction: .learn, text: "B") == nil)
        sqlite3_exec(db, "COMMIT", nil, nil, nil)
        store.keepAnswers(["b": "about B"], lookupText: "B", lookupID: first)
        #expect(store.answerCount == 0)
        store.keepAnswers(["a": "about A"], lookupText: "A", lookupID: first)
        #expect(store.answerCount == 1)
    }

    @Test func aReplacementThatFailsHalfwayIsUndone() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString)/history.sqlite")
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let store = try HistoryStore(url: url)
        let id = try #require(store.record(source: .selection, direction: .learn, text: "x"))
        store.keepAnswers(["a": "old a", "b": "old b"], lookupText: "x", lookupID: id)
        var db: OpaquePointer?
        sqlite3_open(url.path, &db)
        sqlite3_exec(db, "CREATE TRIGGER fail BEFORE INSERT ON answers WHEN NEW.key = 'b' BEGIN SELECT RAISE(ABORT, 'no'); END", nil, nil, nil)
        store.keepAnswers(["a": "new a", "b": "new b"], replacing: ["a", "b"], lookupText: "x", lookupID: id)
        #expect(store.answer(for: "a")?.reply == "old a")
        #expect(store.answer(for: "b")?.reply == "old b")
        // Nothing is left open that would stop the next one.
        sqlite3_exec(db, "DROP TRIGGER fail", nil, nil, nil)
        sqlite3_close(db)
        store.keepAnswers(["a": "new a", "b": "new b"], replacing: ["a", "b"], lookupText: "x", lookupID: id)
        #expect(store.answer(for: "b")?.reply == "new b")
    }

    @Test func aRegenerateStoppedHalfwayChangesNothing() async throws {
        let first = AIRequest(system: "s", user: "1"), second = AIRequest(system: "s", user: "2")
        try await ask(first)
        try await ask(second)
        let backend = reusing(regenerates: true)
        _ = try await backend.complete(first)
        backend.accept(first, isKeepable: true)
        base.habit = .fails
        _ = try? await backend.complete(second)
        // Never committed.
        base.habit = .answers
        #expect(try await ask(first) == "reply 1")
        #expect(try await ask(second) == "reply 2")
    }

    @Test(arguments: [true, false]) func aRegenerateNotWorthKeepingKeepsTheOldAnswer(isCutShort: Bool) async throws {
        try await ask()
        base.habit = isCutShort ? .stopsEarly : .answers
        let backend = reusing(regenerates: true), request = AIRequest(system: "s", user: "u")
        _ = try await backend.complete(request)
        backend.accept(request, isKeepable: false)
        backend.commit()
        base.habit = .answers
        #expect(try await ask() == "reply 1")
    }

    @Test func aModelThatWasLookedUpIsTheOneAsked() async throws {
        base.found = true
        let models = Models()
        base.reply = { _, request in models.add(request.model); return "reply" }
        try await ask()
        base.found = false
        base.model = "model-b"
        try await ask()
        #expect(models.all == ["model-a", nil])
    }

    @Test func aModelLoadedBetweenRequestsIsNoticed() async throws {
        let backend = reusing(), first = AIRequest(system: "s", user: "1"), second = AIRequest(system: "s", user: "2")
        try await ask(second)
        _ = await backend.fits(first)
        _ = try await backend.complete(first)
        base.model = "model-b"
        #expect(try await backend.complete(second) == "reply 3")
    }

    @Test func textsNeverShareAnswers() async throws {
        let passage = AIRequest(system: "s", user: "a passage in both", task: .explain)
        #expect(try await ask(passage, lookup: "你好") == "reply 1")
        #expect(try await ask(passage, lookup: "再见") == "reply 2")
    }

    @Test func nothingIsKeptForALookupDeletedMeanwhile() async throws {
        // The same text from another time doesn't count.
        store.record(source: .selection, direction: .learn, text: "你好", date: Date().addingTimeInterval(-60))
        let backend = reusing(), request = AIRequest(system: "s", user: "u")
        _ = try await backend.complete(request)
        store.delete(id: try #require(ids["你好"]))
        backend.accept(request, isKeepable: true)
        #expect(store.answerCount == 0)
        // Nor for something asked from the panel still showing it.
        try await ask(AIRequest(system: "s", user: "u", task: .explain))
        #expect(store.answerCount == 0)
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
        let id = try #require(store.recent().first { $0.text == "你好" }?.id)
        try await ask()
        try await ask(AIRequest(system: "s", user: "a passage of it", task: .explain))
        try await ask(lookup: "再见")
        base.model = "model-b"
        try await ask()
        #expect(store.answerCount == 4)
        store.delete(id: id)
        #expect(store.answerCount == 1)
        base.model = "model-a"
        #expect(try await ask(lookup: "再见") == "reply 3")
    }

    private static let day = 86_400.0

    @Test func answersExpireFromWhenTheyWereLastUsed() {
        let now = Date()
        store.keepAnswers(["a": "unused", "b": "used"], lookupText: "你好", lookupID: ids["你好"]!, date: now.addingTimeInterval(-100 * Self.day))
        _ = store.answer(for: "b", now: now.addingTimeInterval(-10 * Self.day))
        store.prune(olderThanDays: 90, now: now)
        #expect(!store.hasAnswer(for: "a"))
        #expect(store.answer(for: "b")?.reply == "used")
        // Using it doesn't make it a newer answer.
        #expect(store.answer(for: "b").map { now.timeIntervalSince($0.date) > 99 * Self.day } == true)
    }

    /// The app can stay open for weeks between prunes.
    @Test func anExpiredAnswerIsNotRevived() {
        store.keepAnswers(["a": "old"], lookupText: "你好", lookupID: ids["你好"]!)
        store.answerRetentionDays = 7
        let later = Date().addingTimeInterval(8 * Self.day)
        #expect(!store.hasAnswer(for: "a", now: later))
        #expect(store.answer(for: "a", now: later) == nil)
        #expect(store.answer(for: "a") != nil)
        store.record(source: .selection, direction: .learn, text: "x", date: later)
        #expect(store.answerCount == 0)
    }

    @Test func shorterRetentionAppliesAtOnce() {
        store.answerRetentionDays = 90
        store.keepAnswers(["a": "old"], lookupText: "你好", lookupID: ids["你好"]!, date: Date().addingTimeInterval(-30 * Self.day))
        #expect(store.hasAnswer(for: "a"))
        store.answerRetentionDays = 7
        #expect(store.answerCount == 0)
    }

    /// Nothing would be left to delete them by.
    @Test func answersGoWithTheLastEntryOfTheirText() {
        let store = try! HistoryStore.inMemory()
        let id = store.record(source: .selection, direction: .learn, text: "旧", date: Date().addingTimeInterval(-100 * Self.day))!
        store.keepAnswers(["a": "recent"], lookupText: "旧", lookupID: id)
        store.prune(olderThanDays: 90)
        #expect(store.answerCount == 0)
    }

    @Test func opensHistoryFromBeforeAnswers() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString)/history.sqlite")
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        var db: OpaquePointer?
        sqlite3_open(url.path, &db)
        sqlite3_exec(db, """
            CREATE TABLE lookups (id INTEGER PRIMARY KEY AUTOINCREMENT, created_at REAL NOT NULL, source TEXT NOT NULL, direction TEXT NOT NULL,
                text TEXT NOT NULL, translation TEXT NOT NULL DEFAULT '', backend TEXT NOT NULL DEFAULT '', passages TEXT NOT NULL DEFAULT '');
            INSERT INTO lookups (created_at, source, direction, text, translation, backend) VALUES (1, 'selection', 'learn', '你好', 'Hello', 'Old');
            """, nil, nil, nil)
        sqlite3_close(db)
        for _ in 0..<2 {
            let store = try HistoryStore(url: url)
            #expect(store.recent().map(\.backend) == ["Old"])
            #expect(store.recent().first?.backendID == "")
            store.keepAnswers(["a": "kept"], lookupText: "你好", lookupID: 1)
        }
        #expect(try HistoryStore(url: url).answer(for: "a")?.reply == "kept")
    }
}

/// Which Backend a reopened History entry's text may go to.
@Suite struct ReopenedBackendTests {
    private func entry(_ config: BackendConfig?, label: String) throws -> HistoryEntry {
        let store = try HistoryStore.inMemory()
        let id = try #require(store.record(source: .selection, direction: .learn, text: "你好"))
        store.setTranslation(id: id, translation: "Hello", backend: label, config: config)
        return try #require(store.recent().first)
    }

    @Test func followsARenameButNeverMovesToAnotherOrTheCloud() throws {
        var settings = AppSettings()
        var local = BackendConfig.openAI(.other, id: "local", name: "Mine")
        local.openAI?.baseURL = "http://localhost:1/v1"
        settings.backends.append(local)
        let entry = try entry(local, label: "Mine")
        #expect(entry.backendWasLocal)
        let index = settings.backends.count - 1
        settings.backends[index].name = "Renamed"
        #expect(settings.backend(of: entry) { $0.name }?.id == "local")
        settings.backends[index].openAI?.baseURL = "https://example.com/v1"
        #expect(settings.backend(of: entry) { $0.name } == nil)
        settings.backends.remove(at: index)
        #expect(settings.backend(of: entry) { $0.name } == nil)
    }

    @Test func entriesWithoutAnIDGoByLabel() throws {
        let settings = AppSettings()
        // Something on this Mac may have had that name.
        #expect(settings.backend(of: try entry(nil, label: "ChatGPT")) { $0.name } == nil)
        #expect(settings.backend(of: try entry(nil, label: "Gone")) { $0.name } == nil)
        #expect(settings.backend(of: try entry(nil, label: "LM Studio")) { $0.name }?.id == "lmstudio")
        // It may have been on this Mac when it answered.
        var moved = AppSettings()
        var remote = BackendConfig.openAI(.other, id: "r", name: "Mine")
        remote.openAI?.baseURL = "https://example.com/v1"
        moved.backends.append(remote)
        #expect(moved.backend(of: try entry(nil, label: "Mine")) { $0.name } == nil)
        #expect(moved.backend(of: try entry(remote, label: "Mine")) { $0.name }?.id == "r")
    }

    /// A Lookup that never got its Translation still says who was asked.
    @Test func knowsTheBackendBeforeItAnswers() throws {
        let store = try HistoryStore.inMemory()
        store.record(source: .selection, direction: .learn, text: "你好", config: .appleIntelligence)
        let entry = try #require(store.recent().first)
        #expect(entry.backendID == "apple-intelligence" && entry.backendWasLocal && entry.translation.isEmpty)
    }
}

@Suite struct KeepableReplyTests {
    @Test func copiesAndBlanksAreNot() {
        #expect(!LookupEngine.isKeepable(english: "你好", source: "你好"))
        #expect(!LookupEngine.isKeepable(english: " 你好。", source: "你好"))
        #expect(!LookupEngine.isKeepable(english: " \n", source: "你好"))
        #expect(!LookupEngine.isKeepable(english: "@amy 你好", source: "@amy 你好"))
        #expect(LookupEngine.isKeepable(english: "Hello", source: "你好"))
        #expect(LookupEngine.isKeepable(english: "10", source: "十"))
        #expect(LookupEngine.isKeepable(english: "The sign says 你好", source: "你好"))
        // A part with nothing to translate.
        #expect(LookupEngine.isKeepable(english: "OK.", source: "OK."))
        #expect(!LookupEngine.isKeepable(chinese: "你好 friend", source: "你好 friend"))
        #expect(!LookupEngine.isKeepable(chinese: "你好 friend。", source: "你好 friend"))
        #expect(!LookupEngine.isKeepable(chinese: "", source: "Hello"))
        #expect(LookupEngine.isKeepable(chinese: "你好", source: "Hello"))
    }

    @Test func readingsMustBeThere() {
        let choices = [ReadingChoice(key: "w1", word: "还", options: ["hái", "huán"])]
        let choose = AIRequest(system: "", user: "", schema: Prompts.choiceSchema(choices, translation: false))
        #expect(Prompts.answersReadings(#"{"readings": {"w1": "hái"}}"#, to: choose))
        #expect(Prompts.answersReadings(#"{"readings": {"w1": "Hái "}}"#, to: choose))
        #expect(!Prompts.answersReadings(#"{"readings": {"w1": "bogus"}}"#, to: choose))
        #expect(!Prompts.answersReadings(#"{"readings": {"w1": "hái", "w2": 2}}"#, to: choose))
        #expect(!Prompts.answersReadings("{}", to: choose))
        #expect(!Prompts.answersReadings(#"{"readings": {}}"#, to: choose))
        let correct = AIRequest(system: "", user: "", schema: Prompts.readingCorrectionsSchema)
        #expect(Prompts.answersReadings(#"{"readingCorrections": []}"#, to: correct))
        #expect(!Prompts.answersReadings("{}", to: correct))
        #expect(Prompts.answersReadings(#"{"readingCorrections": [{"word": "还", "pinyin": "hái"}]}"#, to: correct))
        #expect(!Prompts.answersReadings(#"{"readingCorrections": [{}]}"#, to: correct))
        #expect(!Prompts.answersReadings(#"{"translation": "Hi", "readingCorrections": [{}]}"#, to: AIRequest(system: "", user: "", schema: Prompts.learnSchema)))
        // Beside a Translation, leaving the list out means there's nothing to correct.
        #expect(Prompts.answersReadings(#"{"translation": "Hi"}"#, to: AIRequest(system: "", user: "", schema: Prompts.learnSchema)))
        #expect(Prompts.answersReadings("Notes", to: AIRequest(system: "", user: "")))
    }
}

@Suite struct AnsweringModelTests {
    @Test func changesWithEndpointModelAndThinkingButNotName() async {
        var config = BackendConfig.openAI(.other, name: "One")
        config.openAI?.baseURL = "http://localhost:1/v1"
        config.openAI?.model = "m"
        func identity(_ edit: (inout BackendConfig) -> Void = { _ in }) async -> AnsweringModel? {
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
        store.record(source: .selection, direction: .learn, text: text)
        return LookupEngine(analyzer: TestData.analyzer!, workspace: workspace)
    }

    private func reusing(regenerates: Bool = false) -> ReusingBackend {
        ReusingBackend(base, store: store, lookupText: text, lookupID: store.recent().first?.id, regeneration: regenerates ? Regeneration() : nil)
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

    /// Too short for the engine to call it a copy, so it's shown, but the next Lookup asks again.
    @Test func aShortCopyIsNotKept() async throws {
        let engine = try engine()
        base.reply = { number, _ in number == 1 ? #"{"translation": "你好"}"# : #"{"translation": "Hello"}"# }
        #expect(try await engine.learn(engine.offline("你好"), backend: reusing()).translation == "你好")
        #expect(try await engine.learn(engine.offline("你好"), backend: reusing()).translation == "Hello")
        #expect(try await engine.learn(engine.offline("你好"), backend: reusing()).translation == "Hello")
        #expect(base.asked == 2)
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
            let backend = reusing(regenerates: regenerates)
            for try await delta in engine.explain(text, translation: translation, backend: backend) { result += delta }
            backend.commit()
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
        let drops = Switch(), malformed = Switch()
        base.reply = { _, request in
            let keys = request.user.matches(of: #/\[(p\d+)\]/#).map { String($0.1) }
            let kept = drops.isOn && keys.count > 1 ? Array(keys.dropLast()) : keys
            let english = String(repeating: "word ", count: 40)
            return #"{"passages": {"# + kept.map { #""\#($0)": "\#(english)""# }.joined(separator: ", ") + (malformed.isOn ? #"}, "readingCorrections": [{}]}"# : "}}")
        }
        // Good Translations, but corrections that can't be read.
        malformed.isOn = true
        base.readingMode = .free
        for _ in 0..<2 { #expect(try await engine.learnPassages(analysis, wanted: wanted, backend: reusing()).replies.texts.count == 3) }
        #expect(base.asked == 2)
        malformed.isOn = false
        base.readingMode = .off
        let earlier = base.asked
        drops.isOn = true
        #expect(try await engine.learnPassages(analysis, wanted: wanted, backend: reusing()).replies.texts.count == 3)
        #expect(base.asked == earlier + 2)
        // The incomplete reply wasn't kept, so the whole text is asked for again.
        drops.isOn = false
        #expect(try await engine.learnPassages(analysis, wanted: wanted, backend: reusing()).replies.texts.count == 3)
        #expect(base.asked == earlier + 3)
        #expect(try await engine.learnPassages(analysis, wanted: wanted, backend: reusing()).replies.texts.count == 3)
        #expect(base.asked == earlier + 3)
    }
}

private final class Switch: @unchecked Sendable { var isOn = false }

private final class Models: @unchecked Sendable {
    private let lock = NSLock()
    private var sent: [String?] = []
    func add(_ model: String?) { lock.withLock { sent.append(model) } }
    var all: [String?] { lock.withLock { sent } }
}
