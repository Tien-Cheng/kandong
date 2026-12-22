import Foundation

/// What the Backend returns for a Learn Lookup.
public struct LearnReply: Codable, Hashable, Sendable {
    public struct ReadingCorrection: Codable, Hashable, Sendable {
        /// As the prompt listed it: "还" for every 还, or "还#3" for the one whose Segment id is 3.
        public var word: String
        public var pinyin: String

        /// The word without its label, and the Segment id the label names.
        var target: (word: String, id: Int?) {
            let text = word.trimmingCharacters(in: .whitespaces)
            guard let mark = text.lastIndex(of: "#"), let id = Int(text[text.index(after: mark)...]) else { return (text, nil) }
            return (String(text[..<mark]), id)
        }
    }

    public var translation: String
    /// `ReadingMode.choose`: the reading chosen for each word that has more than one, by `ReadingChoice.key`.
    public var readings: [String: String]
    /// `ReadingMode.free`: words whose dictionary reading is wrong here, with the right one.
    public var readingCorrections: [ReadingCorrection]

    public init(translation: String, readings: [String: String] = [:], readingCorrections: [ReadingCorrection] = []) {
        self.translation = translation
        self.readings = readings
        self.readingCorrections = readingCorrections
    }

    // Local models sometimes drop the readings; treat it as "keep the dictionary's".
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        translation = try c.decode(String.self, forKey: .translation)
        readings = (try? c.decodeIfPresent([String: String].self, forKey: .readings)) ?? [:]
        readingCorrections = (try? c.decodeIfPresent([ReadingCorrection].self, forKey: .readingCorrections)) ?? []
    }
}

/// Readings asked on their own, for Chinese the Backend wrote itself (Reverse).
struct ReadingsReply: Decodable {
    var learnReply: LearnReply

    private enum CodingKeys: String, CodingKey { case readings, readingCorrections }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        learnReply = LearnReply(
            translation: "",
            readings: (try? c.decodeIfPresent([String: String].self, forKey: .readings)) ?? [:],
            readingCorrections: (try? c.decodeIfPresent([LearnReply.ReadingCorrection].self, forKey: .readingCorrections)) ?? []
        )
    }
}

/// A word the dictionary can read more than one way (多音字), and the readings it allows: the
/// Backend picks one of these, so it can't make up pinyin.
public struct ReadingChoice: Hashable, Sendable {
    /// "w" and the word's Segment id, so each occurrence gets its own choice.
    public var key: String
    public var word: String
    /// The dictionary's reading first.
    public var options: [String]

    /// The words of `analysis` with more than one reading, at most `limit` of them.
    /// The limit only guards against huge schemas; a prompt too long for the Backend drops the
    /// readings altogether (`LookupEngine.fitted`).
    public static func all(in analysis: OfflineAnalysis, limit: Int = 200) -> [ReadingChoice] {
        analysis.segments.filter { $0.isWord && !$0.alternativeReadings.isEmpty }.prefix(limit).map {
            ReadingChoice(key: "w\($0.id)", word: $0.text, options: [$0.pinyin] + $0.alternativeReadings)
        }
    }
}

/// What the Backend returns for a Reverse Lookup.
public struct ReverseReply: Codable, Hashable, Sendable {
    public var chinese: String
    /// Register or usage remarks, possibly empty.
    public var note: String

    public init(chinese: String, note: String = "") {
        self.chinese = chinese
        self.note = note
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        chinese = try c.decode(String.self, forKey: .chinese)
        note = (try? c.decodeIfPresent(String.self, forKey: .note)) ?? ""
    }
}

/// Builds the prompts sent to Backends and reads their replies.
public enum Prompts {
    /// `ReadingMode.free`: the Translation, then any readings the model says are wrong.
    public static let learnSchema: JSONValue = [
        "type": "object",
        "additionalProperties": false,
        "required": ["translation", "readingCorrections"],
        "properties": ["translation": ["type": "string"], "readingCorrections": correctionsProperty],
    ]

    /// `ReadingMode.free` for Chinese the Backend wrote itself (Reverse): the corrections only.
    public static let readingCorrectionsSchema: JSONValue = [
        "type": "object",
        "additionalProperties": false,
        "required": ["readingCorrections"],
        "properties": ["readingCorrections": correctionsProperty],
    ]

    private static let correctionsProperty: JSONValue = [
        "type": "array",
        "items": [
            "type": "object",
            "additionalProperties": false,
            "required": ["word", "pinyin"],
            "properties": ["word": ["type": "string"], "pinyin": ["type": "string"]],
        ],
    ]

    /// `ReadingMode.choose`: the Translation, then one reading for each choice, from its options only.
    /// Without `translation`, just the readings (Reverse: the Chinese is already written).
    public static func choiceSchema(_ choices: [ReadingChoice], translation: Bool = true) -> JSONValue {
        var readings: [String: JSONValue] = [:]
        for choice in choices {
            readings[choice.key] = ["type": "string", "enum": .array(choice.options.map { .string($0) })]
        }
        var properties: [String: JSONValue] = [
            "readings": [
                "type": "object",
                "additionalProperties": false,
                "required": .array(choices.map { .string($0.key) }),
                "properties": .object(readings),
            ],
        ]
        if translation { properties["translation"] = ["type": "string"] }
        return [
            "type": "object",
            "additionalProperties": false,
            "required": translation ? ["translation", "readings"] : ["readings"],
            "properties": .object(properties),
        ]
    }

    /// Learn without reading corrections, for Backends that don't make them.
    public static let translationSchema: JSONValue = [
        "type": "object",
        "additionalProperties": false,
        "required": ["translation"],
        "properties": ["translation": ["type": "string"]],
    ]

    public static let reverseSchema: JSONValue = [
        "type": "object",
        "additionalProperties": false,
        "required": ["chinese", "note"],
        "properties": ["chinese": ["type": "string"], "note": ["type": "string"]],
    ]

    static let learnSystem = learnInstructions + """
    Reply with one JSON object and nothing else:
    {"translation": string, "readingCorrections": [{"word": string, "pinyin": string}]}
    """ + "\n\n" + correctionsInstructions

    static let chooseSystem = learnInstructions + """
    Reply with one JSON object and nothing else:
    {"translation": string, "readings": {"w1": string, ...}}
    """ + "\n\n" + choiceInstructions

    /// Reverse, `ReadingMode.free`: readings for Chinese the Backend has just written.
    static let readingCorrectionsSystem = readingsInstructions + """
    Reply with one JSON object and nothing else:
    {"readingCorrections": [{"word": string, "pinyin": string}]}
    """ + "\n\n" + correctionsInstructions

    /// Reverse, `ReadingMode.choose`.
    static let readingChoiceSystem = readingsInstructions + """
    Reply with one JSON object and nothing else:
    {"readings": {"w1": string, ...}}
    """ + "\n\n" + choiceInstructions

    private static let correctionsInstructions = """
    readingCorrections: the user gives dictionary pinyin for each word. List only words whose \
    pinyin is WRONG in this context (多音字 such as 了, 行, 得, 长, 重, 还, 着, 地). Give the correct \
    pinyin with tone marks, one space between syllables, citation tones (no tone sandhi). \
    A word that comes up more than once is listed once for each place, with a number (还#3) and the \
    words around it: judge each place by itself, and give the word with its number, exactly as \
    listed. Usually this list is empty.
    """

    /// `ReadingMode.free`: the words and their dictionary readings, for the model to correct. A word
    /// with more than one reading that comes up again is listed at each place, labelled with its
    /// Segment id, since each can be read differently (我还没还你). `eachPlace` is false for a part of
    /// `analysis`, which can't be asked about places it doesn't contain.
    private static func dictionaryReadings(_ analysis: OfflineAnalysis, eachPlace: Bool = true) -> String {
        let segments = analysis.segments
        let counts = Dictionary(analysis.words.map { ($0.text, 1) }, uniquingKeysWith: +)
        let isLabelled = { (word: Segment) in eachPlace && counts[word.text, default: 0] > 1 && !word.alternativeReadings.isEmpty }
        let unique = Set(analysis.uniqueWords.map(\.id))
        return segments.indices.compactMap { index -> String? in
            let word = segments[index]
            guard word.isWord else { return nil }
            guard isLabelled(word) else { return unique.contains(word.id) ? "\(word.text) [\(word.pinyin)]" : nil }
            let around = segments[max(index - 1, 0)...min(index + 1, segments.count - 1)].map(\.text).joined()
                .split(whereSeparator: \.isWhitespace).joined(separator: " ")
            return "\(word.text)#\(word.id) [\(word.pinyin)] in \(around)"
        }.joined(separator: "\n")
    }

    private static let choiceInstructions = """
    readings: the user lists the words that can be read more than one way (多音字 such as 还, 行, 得, \
    了, 着, 长, 觉), each with its id and the readings the dictionary allows, the dictionary's guess \
    first. For every id, give the reading the word has in this text, copied exactly from its list. \
    Keep the first unless the context calls for another (还没 hái, 还给 huán; 睡着 zháo, 挂着 zhe; \
    得走 děi, 得到 dé, 跑得快 de).
    """

    private static let readingsInstructions = """
    You help an English-speaking learner read Chinese aloud. The user gives English and the Chinese \
    it was translated into, so you know what the Chinese means.

    """

    static let translateSystem = learnInstructions + """
    Reply with one JSON object and nothing else: {"translation": string}
    """

    // MARK: Passages

    /// The replies' object of passages. It sorts before "readings", as "chinese" does before "note", so
    /// a server that writes its reply in the schema's (sorted) order starts with what the user waits for.
    static func passagesKey(_ direction: Direction) -> String { direction == .learn ? "passages" : "chinese" }

    /// "p01"; padded, so sorting keeps the passages in order.
    static func key(of passage: Passage, count: Int) -> String {
        let digits = max(String(count).count, 2)
        let number = String(passage.id + 1)
        return "p" + String(repeating: "0", count: max(digits - number.count, 0)) + number
    }

    private static let passagesInstructions = """
    The text is one continuous text in numbered passages, each marked with its id ([p01], [p02], …). \
    Read all of it, then give each passage under its own id: every id has its own whole passage, \
    nothing is moved to another id or left out, and the marks themselves are not repeated.

    """

    /// Passages by key, then (Learn) any reading corrections, or (Reverse) the note.
    private static func passagesSchema(_ direction: Direction, _ keys: [String], then extra: (key: String, schema: JSONValue)?) -> JSONValue {
        var properties: [String: JSONValue] = [
            passagesKey(direction): [
                "type": "object",
                "additionalProperties": false,
                "required": .array(keys.map { .string($0) }),
                "properties": .object(Dictionary(uniqueKeysWithValues: keys.map { ($0, ["type": "string"]) })),
            ],
        ]
        if let extra { properties[extra.key] = extra.schema }
        return [
            "type": "object",
            "additionalProperties": false,
            "required": .array(([passagesKey(direction)] + (extra.map { [$0.key] } ?? [])).map { .string($0) }),
            "properties": .object(properties),
        ]
    }

    private static func listed(_ passages: [Passage], count: Int) -> String {
        passages.map { "[\(key(of: $0, count: count))] \($0.text)" }.joined(separator: "\n\n")
    }

    /// Learn for some of a long text's passages. `count` is how many it has in all.
    public static func learn(
        passages: [Passage], count: Int, analysis: OfflineAnalysis, context: String, terms: [Term], askForCorrections: Bool, preceding: String?
    ) -> AIRequest {
        let text = passages.map(\.text).joined(separator: "\n")
        let ids = Set(passages.map(\.id))
        let segments = analysis.passages.filter { ids.contains($0.id) }.flatMap { analysis.segments[$0.segments] }
        let part = OfflineAnalysis(source: text, segments: Array(segments))
        var user = steering(context: context, terms: terms, glossary: part.uniqueWords)
        if !user.isEmpty { user += "\n\n" }
        user += precedingNote(preceding) + "Text:\n" + listed(passages, count: count)
        let keys = passages.map { key(of: $0, count: count) }
        let example = #""passages": {"\#(keys[0])": string, ...}"#
        let system = learnInstructions + passagesInstructions
        // Each key and its quotes add a little to the Translation itself.
        let length = replyLength(text) + passages.count * 10
        guard askForCorrections else {
            return AIRequest(system: system + "Reply with one JSON object and nothing else: {\(example)}", user: user,
                             schema: passagesSchema(.learn, keys, then: nil), expectedReplyLength: length)
        }
        user += "\n\nDictionary pinyin:\n" + dictionaryReadings(part)
        return AIRequest(
            system: system + "Reply with one JSON object and nothing else:\n{\(example), \"readingCorrections\": [{\"word\": string, \"pinyin\": string}]}\n\n" + correctionsInstructions,
            user: user, schema: passagesSchema(.learn, keys, then: ("readingCorrections", correctionsProperty)), expectedReplyLength: length
        )
    }

    /// Reverse for some of a long text's passages.
    public static func reverse(passages: [Passage], count: Int, context: String, terms: [Term], preceding: String?) -> AIRequest {
        var user = steering(context: context, terms: terms)
        if !user.isEmpty { user += "\n\n" }
        user += precedingNote(preceding) + "English:\n" + listed(passages, count: count)
        let keys = passages.map { key(of: $0, count: count) }
        return AIRequest(
            system: reverseInstructions + " " + passagesInstructions
                + "Reply with one JSON object and nothing else: {\"chinese\": {\"\(keys[0])\": string, ...}, \"note\": string}. " + noteInstructions,
            user: user, schema: passagesSchema(.reverse, keys, then: ("note", ["type": "string"])),
            expectedReplyLength: replyLength(passages.map(\.text).joined()) + passages.count * 10
        )
    }

    private static let learnInstructions = """
    You help an English-speaking learner read Chinese text they came across.

    translation: natural, idiomatic English as a native speaker would say it. You MUST write it in English. Keep \
    every non-Chinese fragment exactly as written (English words, @mentions, hashtags, URLs, numbers). \
    Use the user's Terms exactly when their Chinese appears. Match the tone (casual chat stays casual).

    """

    static let reverseSystem = reverseInstructions
        + " Reply with one JSON object and nothing else: {\"chinese\": string, \"note\": string}. " + noteInstructions

    private static let reverseInstructions = """
    You help an English-speaking learner say things in Chinese. Translate the user's English into \
    natural Simplified Chinese as a native speaker would write it, matching the user's tone. \
    Keep @mentions, hashtags and URLs unchanged. Use the user's Terms exactly. \
    If the text already mixes in some Chinese, keep that Chinese and translate the rest, so the \
    whole reply reads as natural Chinese.
    """

    private static let noteInstructions = """
    note: one short sentence in English on how formal or casual it sounds, or a common alternative \
    phrasing; "" if nothing useful. You MUST write the note in English.
    """

    static let explainSystem = """
    You are a patient Chinese teacher for an English-speaking adult learner. Explain the Chinese \
    text the user gives, in English, using Markdown. Be concise and concrete; skip anything obvious. \
    Cover, as relevant:
    - **Structure**: how the sentence is built, chunk by chunk.
    - **Grammar**: particles and patterns (了/过/着, 把/被, 是…的, complements, measure words) — what they do here.
    - **Words**: notable words or idioms, with pinyin, nuance and a short example.
    - **Register**: how formal or casual it is, and anything a native would read between the lines.
    Write pinyin with tone marks. Keep non-Chinese fragments as they are; don't explain them. \
    You MUST respond in English.
    """

    static let transcribeSystem = """
    Transcribe all text in the image exactly as written, preserving line breaks and reading order. \
    Do not translate, explain or add anything. If there is no text, reply with nothing.
    """

    /// Room for a reply to `text`: an English translation of Chinese runs about 0.9 tokens a character, plus the JSON.
    static func replyLength(_ text: String) -> Int {
        text.count * 6 / 5 + 200
    }

    private static func precedingNote(_ preceding: String?) -> String {
        guard let preceding = preceding?.trimmingCharacters(in: .whitespacesAndNewlines), !preceding.isEmpty else { return "" }
        return "Preceding text (for context only; don't translate it):\n\(preceding.suffix(200))\n\n"
    }

    /// Context cut to about `limit` characters at a line break, for prompts that are short of room.
    public static func trimmed(context: String, limit: Int) -> String {
        guard context.count > limit else { return context }
        let head = context.prefix(limit)
        let cut = head.lastIndex(of: "\n").map { head[..<$0] } ?? head
        return String(cut).trimmingCharacters(in: .whitespacesAndNewlines) + " …"
    }

    private static func steering(context: String, terms: [Term], glossary: [Segment] = []) -> String {
        var parts: [String] = []
        if !context.isEmpty { parts.append("About me:\n\(context)") }
        if !terms.isEmpty {
            let lines = terms.map { term in
                "- \(term.chinese) → \(term.english)" + (term.note.isEmpty ? "" : " (\(term.note))")
            }
            parts.append("My Terms (always translate these this way):\n" + lines.joined(separator: "\n"))
        }
        // Terms win; they may be written in Traditional characters.
        let known = Set(terms.flatMap { [$0.chinese, $0.chinese.applyingTransform(StringTransform("Hant-Hans"), reverse: false) ?? $0.chinese] })
        let entries = glossary.filter { !$0.addOnGlosses.isEmpty && !known.contains($0.text) && !known.contains($0.original) }.prefix(20)
        if !entries.isEmpty {
            let lines = entries.map { "- \($0.text) → " + $0.addOnGlosses.prefix(3).map(\.text).joined(separator: "; ") }
            parts.append("Glossary (specialist meanings; use them where they fit):\n" + lines.joined(separator: "\n"))
        }
        return parts.joined(separator: "\n\n")
    }

    /// `readings` sets how the reply may change dictionary readings; with `.off` it has only the
    /// Translation. `preceding` is the text just before this part of a longer text, for context only.
    public static func learn(
        text: String, analysis: OfflineAnalysis, context: String, terms: [Term], readings: ReadingMode = .free, preceding: String? = nil
    ) -> AIRequest {
        var user = steering(context: context, terms: terms, glossary: analysis.uniqueWords.filter { text.contains($0.original) || text.contains($0.text) })
        if !user.isEmpty { user += "\n\n" }
        user += precedingNote(preceding) + "Text:\n\(text)"
        switch readings {
        case .off:
            return AIRequest(system: translateSystem, user: user, schema: translationSchema, expectedReplyLength: replyLength(text), streamField: "translation")
        case .free:
            user += "\n\nDictionary pinyin:\n" + dictionaryReadings(analysis, eachPlace: text == analysis.source)
            return AIRequest(system: learnSystem, user: user, schema: learnSchema, expectedReplyLength: replyLength(text), streamField: "translation")
        case .choose:
            break
        }
        // Choices are asked only with the whole text: the ids are the whole text's words, and a part
        // can't be asked about occurrences it doesn't contain.
        let choices = text == analysis.source ? ReadingChoice.all(in: analysis) : []
        guard !choices.isEmpty else {
            return AIRequest(system: translateSystem, user: user, schema: translationSchema, expectedReplyLength: replyLength(text), streamField: "translation")
        }
        let list = choices.map { "\($0.key) \($0.word): \($0.options.joined(separator: " | "))" }.joined(separator: "\n")
        user += "\n\nWords with more than one reading:\n\(list)"
        return AIRequest(
            system: chooseSystem, user: user, schema: choiceSchema(choices),
            expectedReplyLength: replyLength(text) + choices.count * 12, streamField: "translation"
        )
    }

    public static func reverse(text: String, context: String, terms: [Term], preceding: String? = nil) -> AIRequest {
        var user = steering(context: context, terms: terms)
        if !user.isEmpty { user += "\n\n" }
        user += precedingNote(preceding) + "English:\n\(text)"
        return AIRequest(system: reverseSystem, user: user, schema: reverseSchema, expectedReplyLength: replyLength(text), streamField: "chinese")
    }

    /// Reverse: how the Chinese written for `english` reads in context, asked once it is written so
    /// that Choose can offer the dictionary's readings of its words. Nil when there is nothing to ask:
    /// Off, or no word the dictionary reads more than one way.
    public static func readings(of analysis: OfflineAnalysis, english: String, mode: ReadingMode) -> AIRequest? {
        let choices = ReadingChoice.all(in: analysis)
        guard mode != .off, !choices.isEmpty else { return nil }
        let user = "English:\n\(english)\n\nChinese:\n\(analysis.source)\n\n"
        if mode == .free {
            return AIRequest(system: readingCorrectionsSystem, user: user + "Dictionary pinyin:\n" + dictionaryReadings(analysis), schema: readingCorrectionsSchema)
        }
        let list = choices.map { "\($0.key) \($0.word): \($0.options.joined(separator: " | "))" }.joined(separator: "\n")
        return AIRequest(
            system: readingChoiceSystem, user: user + "Words with more than one reading:\n\(list)",
            schema: choiceSchema(choices, translation: false), expectedReplyLength: 50 + choices.count * 12
        )
    }

    public static func explain(text: String, translation: String?, context: String, terms: [Term], glossary: [Segment] = []) -> AIRequest {
        var user = steering(context: context, terms: terms, glossary: glossary)
        if !user.isEmpty { user += "\n\n" }
        user += "Text:\n\(text)"
        if let translation, !translation.isEmpty { user += "\n\nTranslation (for reference):\n\(translation)" }
        // Explanations run several times longer than the text.
        return AIRequest(system: explainSystem, user: user, expectedReplyLength: 800 + text.count * 4, task: .explain)
    }

    public static func transcribe(image: Data) -> AIRequest {
        AIRequest(system: transcribeSystem, user: "Transcribe the text in this image.", image: image)
    }

    // MARK: Replies

    public static func parseLearn(_ reply: String) throws -> LearnReply {
        try decode(LearnReply.self, from: reply)
    }

    public static func parseReverse(_ reply: String) throws -> ReverseReply {
        try decode(ReverseReply.self, from: reply)
    }

    /// A reply to `readings(of:english:mode:)`: a Learn reply without the Translation.
    public static func parseReadings(_ reply: String) throws -> LearnReply {
        try decode(ReadingsReply.self, from: reply).learnReply
    }

    /// Whether a reply has the readings `request` asked for, each one of its options. One without them
    /// is still used, with the dictionary's, but isn't worth showing again. A Translation that leaves
    /// out the list of corrections has none to make.
    static func answersReadings(_ reply: String, to request: AIRequest) -> Bool {
        guard case .object(let asked)? = request.schema?["properties"] else { return true }
        let object = try? decode(JSONValue.self, from: reply)
        if let choices = asked["readings"] {
            // Anything in it that isn't text makes `LearnReply` drop all of it.
            guard case .object(let given)? = object?["readings"], given.values.allSatisfy({ $0.string != nil }) else { return false }
            return (choices["required"]?.array ?? []).compactMap(\.string).allSatisfy { key in
                guard let reading = given[key]?.string else { return false }
                return choices["properties"]?[key]?["enum"]?.array?.contains { $0.string.map { isSameReading($0, reading) } ?? false } ?? false
            }
        }
        guard asked["readingCorrections"] != nil else { return true }
        guard let given = object?["readingCorrections"], !given.isNull else { return asked.count > 1 }
        return given.array?.allSatisfy { correction in
            [correction["word"]?.string, correction["pinyin"]?.string].allSatisfy { $0?.contains { !$0.isWhitespace } ?? false }
        } ?? false
    }

    /// Tone marks matter (dé, děi, de), spacing and case don't.
    static func isSameReading(_ a: String, _ b: String) -> Bool {
        let plain: (String) -> String = { $0.precomposedStringWithCanonicalMapping.lowercased().filter { !$0.isWhitespace } }
        return plain(a) == plain(b)
    }

    /// A reply to a passages request: the passages by key, the reading corrections and the note.
    static func parsePassages(
        _ reply: String, _ direction: Direction
    ) throws -> (texts: [String: String], corrections: [LearnReply.ReadingCorrection], note: String) {
        let object = try decode(JSONValue.self, from: reply)
        guard case .object(let passages)? = object[passagesKey(direction)] else {
            throw BackendError.badResponse("no passages in reply: \(reply.prefix(200))")
        }
        let corrections = (try? parseReadings(reply))?.readingCorrections ?? []
        return (passages.compactMapValues(\.string), corrections, object["note"]?.string ?? "")
    }

    /// Apple's model sometimes carries on after its answer by repeating the reply format its framework
    /// added to the prompt ("响应使用以下JSON格式：{"type": …"). From such a line on, the reply is
    /// dropped, unless the English being translated mentions JSON or has braces of its own.
    public static func withoutFormatEcho(_ text: String, source: String) -> String {
        guard !source.localizedCaseInsensitiveContains("json"), !source.contains("{") else { return text }
        let lines = text.components(separatedBy: "\n")
        guard let echo = lines.indices.dropFirst().first(where: { index in
            let line = lines[index].trimmingCharacters(in: .whitespaces)
            return line.contains("响应使用以下JSON格式") || line.hasPrefix(#"{"type":"#) || line.hasPrefix(#"{"type" :"#)
        }) else { return text }
        return lines[..<echo].joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func decode<T: Decodable>(_ type: T.Type, from reply: String) throws -> T {
        let text = visibleText(reply)
        guard let start = text.firstIndex(of: "{"), let end = text.lastIndex(of: "}"), start < end else {
            throw BackendError.badResponse("no JSON object in reply: \(text.prefix(200))")
        }
        do {
            return try JSONDecoder().decode(T.self, from: Data(text[start...end].utf8))
        } catch {
            throw BackendError.badResponse("\(error.localizedDescription) — \(text.prefix(200))")
        }
    }

    /// Removes `<think>…</think>` reasoning that some local models emit, including an unfinished one.
    public static func visibleText(_ reply: String) -> String {
        var text = reply
        while let open = text.range(of: "<think>") {
            if let close = text.range(of: "</think>", range: open.upperBound..<text.endIndex) {
                text.removeSubrange(open.lowerBound..<close.upperBound)
            } else {
                text.removeSubrange(open.lowerBound..<text.endIndex)
            }
        }
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// An Explanation without the ```markdown fence models sometimes wrap it in, which would show it
    /// as code. Only a fence opening the Explanation, or one of its parts, is a wrapper; code blocks
    /// within it stay. The closing fence may not have arrived yet while the reply streams in.
    public static func unfenced(_ text: String) -> String {
        var lines: [Substring] = []
        var wrapped = false
        for line in text.split(separator: "\n", omittingEmptySubsequences: false) {
            let trimmed = line.trimmingCharacters(in: .whitespaces).lowercased()
            let previous = lines.last { !$0.trimmingCharacters(in: .whitespaces).isEmpty }?.trimmingCharacters(in: .whitespaces)
            let opensPart = previous == nil || previous == "---" || previous?.hasPrefix("**Part ") == true
            if !wrapped, opensPart, ["```", "```markdown", "```md"].contains(trimmed) {
                wrapped = true
            } else if wrapped, trimmed == "```" {
                wrapped = false
            } else {
                lines.append(line)
            }
        }
        return lines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
    }
}
