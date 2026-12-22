import Foundation
import SQLite3

/// One past Lookup.
public struct HistoryEntry: Identifiable, Hashable, Sendable {
    public let id: Int64
    public let date: Date
    public let source: LookupSource
    public let direction: Direction
    public let text: String
    public let translation: String
    public let backend: String
    /// A long text's Translation by passage, in order ("" where there was none); empty otherwise.
    public let passages: [String]
    /// The id of the Backend that was asked ("" in entries from before it was kept), as its name can change.
    public var backendID = ""
    /// Whether that Backend kept the text on this Mac.
    public var backendWasLocal = false
}

/// History of Lookups, Encounter counts and the answers that can be reused, in SQLite under Application Support
/// (kept out of the Workspace so the app never races an agent editing the CSVs).
public final class HistoryStore: @unchecked Sendable {
    private var db: OpaquePointer?
    private let lock = NSLock()
    private var retention: Int?
    private static let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)

    public convenience init(url: URL) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try self.init(path: url.path)
    }

    private init(path: String) throws {
        guard sqlite3_open(path, &db) == SQLITE_OK else {
            throw BackendError.failed("Couldn't open history database at \(path)")
        }
        try execute("""
            PRAGMA journal_mode = WAL;
            CREATE TABLE IF NOT EXISTS lookups (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at REAL NOT NULL,
                source TEXT NOT NULL,
                direction TEXT NOT NULL,
                text TEXT NOT NULL,
                translation TEXT NOT NULL DEFAULT '',
                backend TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS lookups_created ON lookups(created_at);
            CREATE TABLE IF NOT EXISTS encounters (
                word TEXT PRIMARY KEY,
                count INTEGER NOT NULL,
                last_seen REAL NOT NULL
            );
            CREATE TABLE IF NOT EXISTS answers (
                key TEXT PRIMARY KEY,
                lookup_text TEXT NOT NULL,
                reply TEXT NOT NULL,
                answered_at REAL NOT NULL,
                last_used REAL NOT NULL
            );
            CREATE INDEX IF NOT EXISTS answers_lookup ON answers(lookup_text);
            CREATE INDEX IF NOT EXISTS answers_used ON answers(last_used);
            """)
        // Added after the first release.
        let columns = query("PRAGMA table_info(lookups)", []) { Self.string($0, 1) }
        if !columns.contains("passages") {
            try execute("ALTER TABLE lookups ADD COLUMN passages TEXT NOT NULL DEFAULT ''")
        }
        if !columns.contains("backend_id") {
            try execute("ALTER TABLE lookups ADD COLUMN backend_id TEXT NOT NULL DEFAULT ''")
        }
        if !columns.contains("backend_local") {
            try execute("ALTER TABLE lookups ADD COLUMN backend_local INTEGER NOT NULL DEFAULT 0")
        }
    }

    /// An in-memory store, for tests and as a fallback.
    public static func inMemory() throws -> HistoryStore {
        try HistoryStore(path: ":memory:")
    }

    public static var defaultURL: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Kandong/history.sqlite")
    }

    deinit { sqlite3_close(db) }

    // MARK: Lookups

    /// The entry's id; nil if it couldn't be saved.
    @discardableResult
    public func record(source: LookupSource, direction: Direction, text: String, config: BackendConfig? = nil, date: Date = Date()) -> Int64? {
        locked {
            // Checked: after a failure, the last id is still another entry's.
            let isSaved = run("INSERT INTO lookups (created_at, source, direction, text, backend_id, backend_local) VALUES (?, ?, ?, ?, ?, ?)",
                [.double(date.timeIntervalSince1970), .text(source.rawValue), .text(direction.rawValue), .text(text),
                 .text(config?.id ?? ""), .int(config?.isOnDevice == true ? 1 : 0)])
            let id = isSaved ? sqlite3_last_insert_rowid(db) : nil
            deleteExpiredAnswers(now: date)
            return id
        }
    }

    public func setTranslation(id: Int64, translation: String, backend: String, config: BackendConfig? = nil, passages: [String] = []) {
        let stored = passages.isEmpty ? "" : (try? JSONEncoder().encode(passages)).map { String(decoding: $0, as: UTF8.self) } ?? ""
        locked {
            run("UPDATE lookups SET translation = ?, backend = ?, passages = ?, backend_id = ?, backend_local = ? WHERE id = ?",
                [.text(translation), .text(backend), .text(stored), .text(config?.id ?? ""), .int(config?.isOnDevice == true ? 1 : 0), .int(id)])
        }
    }

    public func recent(limit: Int = 200, matching search: String = "") -> [HistoryEntry] {
        locked {
            var sql = "SELECT id, created_at, source, direction, text, translation, backend, passages, backend_id, backend_local FROM lookups"
            var params: [Value] = []
            if !search.isEmpty {
                sql += " WHERE text LIKE ? OR translation LIKE ?"
                params = [.text("%\(search)%"), .text("%\(search)%")]
            }
            sql += " ORDER BY created_at DESC LIMIT ?"
            params.append(.int(Int64(limit)))
            return query(sql, params) { row in
                HistoryEntry(
                    id: sqlite3_column_int64(row, 0),
                    date: Date(timeIntervalSince1970: sqlite3_column_double(row, 1)),
                    source: LookupSource(rawValue: Self.string(row, 2)) ?? .selection,
                    direction: Direction(rawValue: Self.string(row, 3)) ?? .learn,
                    text: Self.string(row, 4),
                    translation: Self.string(row, 5),
                    backend: Self.string(row, 6),
                    passages: (try? JSONDecoder().decode([String].self, from: Data(Self.string(row, 7).utf8))) ?? [],
                    backendID: Self.string(row, 8),
                    backendWasLocal: sqlite3_column_int64(row, 9) != 0
                )
            }
        }
    }

    /// Deletes a Lookup, and every answer about its text.
    public func delete(id: Int64) {
        locked {
            run("DELETE FROM answers WHERE lookup_text = (SELECT text FROM lookups WHERE id = ?)", [.int(id)])
            run("DELETE FROM lookups WHERE id = ?", [.int(id)])
        }
    }

    public func prune(olderThanDays days: Int, now: Date = Date()) {
        let cutoff = now.addingTimeInterval(-Double(days) * 86_400).timeIntervalSince1970
        locked {
            run("DELETE FROM lookups WHERE created_at < ?", [.double(cutoff)])
            run("DELETE FROM answers WHERE last_used < ?", [.double(cutoff)])
            // Without its Lookup, there would be no way to delete an answer.
            run("DELETE FROM answers WHERE lookup_text NOT IN (SELECT text FROM lookups)", [])
        }
    }

    // MARK: Reused answers

    /// How long answers are kept after they were last used, in days; nil for ever. Shorter applies at once.
    public var answerRetentionDays: Int? {
        get { locked { retention } }
        set { locked { retention = newValue; deleteExpiredAnswers(now: Date()) } }
    }

    private func answerCutoff(_ now: Date) -> Double {
        retention.map { now.addingTimeInterval(-Double($0) * 86_400).timeIntervalSince1970 } ?? -.greatestFiniteMagnitude
    }

    private func deleteExpiredAnswers(now: Date) {
        guard retention != nil else { return }
        run("DELETE FROM answers WHERE last_used < ?", [.double(answerCutoff(now))])
    }

    var answerCount: Int {
        locked { query("SELECT COUNT(*) FROM answers", []) { Int(sqlite3_column_int64($0, 0)) }.first ?? 0 }
    }

    func hasAnswer(for key: String, now: Date = Date()) -> Bool {
        locked { !query("SELECT 1 FROM answers WHERE key = ? AND last_used >= ?", [.text(key), .double(answerCutoff(now))]) { _ in true }.isEmpty }
    }

    /// The answer kept for `key` and when it was given; using it keeps it for longer.
    func answer(for key: String, now: Date = Date()) -> (reply: String, date: Date)? {
        locked {
            let found = query("SELECT reply, answered_at FROM answers WHERE key = ? AND last_used >= ?",
                              [.text(key), .double(answerCutoff(now))]) { row in
                (reply: Self.string(row, 0), date: Date(timeIntervalSince1970: sqlite3_column_double(row, 1)))
            }.first
            if found != nil { run("UPDATE answers SET last_used = ? WHERE key = ?", [.double(now.timeIntervalSince1970), .text(key)]) }
            return found
        }
    }

    /// Keeps answers about `lookupText`, forgetting those of `replacing`: all of it or, if anything
    /// fails, none. Only while the Lookup they were given to, `lookupID`, is in History: it may have
    /// been deleted while they were being written, even if the same text is there from another time.
    func keepAnswers(_ answers: [String: String], replacing old: Set<String> = [], lookupText: String, lookupID: Int64, date: Date = Date()) {
        let time = date.timeIntervalSince1970
        locked {
            guard run("BEGIN IMMEDIATE", []) else { return }
            let isDone = !query("SELECT 1 FROM lookups WHERE id = ? AND text = ?", [.int(lookupID), .text(lookupText)], { _ in true }).isEmpty
                && old.allSatisfy { run("DELETE FROM answers WHERE key = ?", [.text($0)]) }
                && answers.allSatisfy { key, reply in
                    run("INSERT OR REPLACE INTO answers (key, lookup_text, reply, answered_at, last_used) VALUES (?, ?, ?, ?, ?)",
                        [.text(key), .text(lookupText), .text(reply), .double(time), .double(time)])
                }
                && run("COMMIT", [])
            if !isDone { run("ROLLBACK", []) }
        }
    }

    // MARK: Encounters

    /// Counts one Encounter for each distinct word.
    public func recordEncounters(_ words: Set<String>, date: Date = Date()) {
        locked {
            for word in words {
                run("""
                    INSERT INTO encounters (word, count, last_seen) VALUES (?, 1, ?)
                    ON CONFLICT(word) DO UPDATE SET count = count + 1, last_seen = excluded.last_seen
                    """, [.text(word), .double(date.timeIntervalSince1970)])
            }
        }
    }

    public func encounterCounts() -> [String: Int] {
        locked {
            var counts: [String: Int] = [:]
            for (word, count) in query("SELECT word, count FROM encounters", [], { row in
                (Self.string(row, 0), Int(sqlite3_column_int64(row, 1)))
            }) {
                counts[word] = count
            }
            return counts
        }
    }

    // MARK: SQLite plumbing

    private enum Value {
        case text(String)
        case int(Int64)
        case double(Double)
    }

    @discardableResult
    private func locked<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }

    private func execute(_ sql: String) throws {
        var error: UnsafeMutablePointer<CChar>?
        guard sqlite3_exec(db, sql, nil, nil, &error) == SQLITE_OK else {
            let message = error.map { String(cString: $0) } ?? "unknown error"
            sqlite3_free(error)
            throw BackendError.failed("History database error: \(message)")
        }
    }

    private func prepare(_ sql: String, _ params: [Value]) -> OpaquePointer? {
        var statement: OpaquePointer?
        guard sqlite3_prepare_v2(db, sql, -1, &statement, nil) == SQLITE_OK else { return nil }
        for (offset, value) in params.enumerated() {
            let index = Int32(offset + 1)
            switch value {
            case .text(let text): sqlite3_bind_text(statement, index, text, -1, Self.transient)
            case .int(let int): sqlite3_bind_int64(statement, index, int)
            case .double(let double): sqlite3_bind_double(statement, index, double)
            }
        }
        return statement
    }

    @discardableResult
    private func run(_ sql: String, _ params: [Value]) -> Bool {
        guard let statement = prepare(sql, params) else { return false }
        defer { sqlite3_finalize(statement) }
        return sqlite3_step(statement) == SQLITE_DONE
    }

    private func query<T>(_ sql: String, _ params: [Value], _ map: (OpaquePointer) -> T) -> [T] {
        guard let statement = prepare(sql, params) else { return [] }
        defer { sqlite3_finalize(statement) }
        var rows: [T] = []
        while sqlite3_step(statement) == SQLITE_ROW { rows.append(map(statement)) }
        return rows
    }

    private static func string(_ row: OpaquePointer, _ column: Int32) -> String {
        sqlite3_column_text(row, column).map { String(cString: $0) } ?? ""
    }
}
