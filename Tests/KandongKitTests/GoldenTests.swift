import CryptoKit
import Foundation
import Testing
@testable import KandongKit

/// Writes what KandongKit does to `fixtures/`, for the Rust Core's tests to match (ADR 0013).
///
/// `logic.json` is pure logic, so these tests fail when it is out of date. `readings.json` records the
/// system tokenizer's Readings, which change with macOS and CC-CEDICT, so it is only ever written.
/// Rewrite both with `KANDONG_WRITE_GOLDENS=1 swift test --filter GoldenTests`.
@Suite struct GoldenTests {
    static let writes = ProcessInfo.processInfo.environment["KANDONG_WRITE_GOLDENS"] == "1"
    static let folder = TestData.repoRoot.appendingPathComponent("fixtures")

    static func encoded(_ value: some Encodable) throws -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes, .prettyPrinted]
        return String(decoding: try encoder.encode(value), as: UTF8.self) + "\n"
    }

    @Test func logicMatches() throws {
        let url = Self.folder.appendingPathComponent("logic.json")
        let current = try Self.encoded(Logic.current())
        if Self.writes {
            try current.write(to: url, atomically: true, encoding: .utf8)
        } else {
            let saved = try String(contentsOf: url, encoding: .utf8)
            #expect(saved == current, "fixtures/logic.json is out of date: rewrite it and update the Rust Core to match")
        }
    }

    @Test(.enabled(if: GoldenTests.writes && TestData.hasDictionary))
    func writesReadings() throws {
        let analyzer = TestData.analyzer!
        let data = TestData.repoRoot.appendingPathComponent("Data")
        let hash = SHA256.hash(data: try Data(contentsOf: data.appendingPathComponent("cedict_ts.u8"))).map { String(format: "%02x", $0) }.joined()
        // More text to read, a sentence a line, for comparing on a published set.
        let extra = try ProcessInfo.processInfo.environment["KANDONG_EXTRA_SENTENCES"].map {
            try String(contentsOfFile: $0, encoding: .utf8).split(whereSeparator: \.isNewline).map(String.init)
        } ?? []
        let marked = try String(contentsOf: Self.folder.appendingPathComponent("readings-sentences.txt"), encoding: .utf8)
            .split(whereSeparator: \.isNewline).filter { !$0.hasPrefix("#") }.map(String.init)
        let sentences = marked.map { $0.replacing(#/\[([^|\]]+)\|[^\]]+\]/#) { $0.output.1 } }
            + extra
            + KandongEval.learnChecks.map(\.text)
        let readings = Readings(
            system: ProcessInfo.processInfo.operatingSystemVersionString, cedict: hash,
            sentences: sentences.map { sentence in
                Readings.Sentence(text: sentence, words: analyzer.analyze(sentence).segments.map {
                    Readings.Word(text: $0.text, original: $0.isTraditional ? $0.original : nil, pinyin: $0.isWord ? $0.pinyin : nil)
                })
            }
        )
        try Self.encoded(readings).write(to: Self.folder.appendingPathComponent("readings.json"), atomically: true, encoding: .utf8)
    }
}

private struct Readings: Encodable {
    struct Word: Encodable { var text: String; var original: String?; var pinyin: String? }
    struct Sentence: Encodable { var text: String; var words: [Word] }
    var system: String
    var cedict: String
    var sentences: [Sentence]
}

// MARK: - Logic

private struct Logic: Encodable {
    struct PassageCase: Encodable { var text: String; var passages: [Passage] }
    struct ChunkCase: Encodable { var text: String; var sentences: [String]; var clauses: [String]; var halves: [String] }
    struct Request: Encodable {
        var system: String, user: String, schema: JSONValue?, expectedReplyLength: Int, streamField: String?

        init(_ request: AIRequest) {
            system = request.system
            user = request.user
            schema = request.schema
            expectedReplyLength = request.expectedReplyLength
            streamField = request.streamField
        }
    }
    struct RequestCase: Encodable { var name: String; var request: Request }
    struct Inputs: Encodable {
        var analysis: OfflineAnalysis, longAnalysis: OfflineAnalysis, english: String
        var context: String, terms: [Term], preceding: String, translation: String
    }
    struct ReplyCase: Encodable { var reply: String; var learn: LearnReply?; var reverse: ReverseReply?; var visible: String; var unfenced: String }
    struct Value: Encodable { var key: String; var value: String; var isComplete: Bool }
    struct PartialCase: Encodable { var text: String; var translation: String?; var passages: [Value] }
    struct CSVCase: Encodable { var text: String; var rows: [[String]]; var written: String }
    struct Run: Encodable { var text: String; var face: String; var x: Double; var y: Double; var width: Double; var tone: Int? }
    struct Item: Encodable { var word: Int?; var frame: [Double]; var runs: [Run] }
    struct LayoutCase: Encodable { var segments: [Segment]; var style: String; var width: Double; var height: Double; var baselines: [Double]; var items: [Item] }

    var passages: [PassageCase]
    var chunks: [ChunkCase]
    var inputs: Inputs
    var requests: [RequestCase]
    var replies: [ReplyCase]
    var partial: [PartialCase]
    var csv: [CSVCase]
    var layouts: [LayoutCase]

    static func current() -> Logic {
        Logic(
            passages: texts.map { PassageCase(text: $0, passages: Passage.split($0)) },
            chunks: (texts + chunkTexts).map {
                ChunkCase(text: $0, sentences: TextChunker.sentences($0), clauses: TextChunker.clauses($0), halves: TextChunker.halves($0))
            },
            inputs: inputs, requests: requests(),
            replies: replies.map {
                ReplyCase(reply: $0, learn: try? Prompts.parseLearn($0), reverse: try? Prompts.parseReverse($0),
                          visible: Prompts.visibleText($0), unfenced: Prompts.unfenced($0))
            },
            partial: partials.map { text in
                PartialCase(text: text, translation: PartialJSON.stringValue(of: "translation", in: text),
                            passages: PartialJSON.stringValues(inObject: "passages", in: text).map { Value(key: $0.key, value: $0.value, isComplete: $0.isComplete) })
            },
            csv: csvTexts.map { text in
                let rows = CSV.parse(text)
                return CSVCase(text: text, rows: rows, written: CSV.write(header: rows.first ?? [], rows: Array(rows.dropFirst())))
            },
            layouts: layouts()
        )
    }

    // MARK: Inputs

    static let article = """
    新能源汽车今年的销量又创下了新的纪录。根据行业协会上周公布的数据，前十个月国内一共卖出了1280万辆，比去年同期增长了32%，其中纯电动车占了六成以上。
    不过，价格战也让很多企业的日子越来越难过。BYD 在三月份率先降价，其他品牌只好跟着降，有些车型一个季度就便宜了4万块钱，利润几乎被压缩到了零。

    　　充电仍然是最大的问题。国庆节那几天，高速公路服务区里排队的车一眼望不到头，有人等了整整5个小时才充上电，最后干脆在车里睡了一觉。
    """

    static let texts = [
        "你好！", article, article.replacingOccurrences(of: "\n", with: ""),
        // Lines a screenshot wrapped.
        "新能源汽车今年的销量又创下了新的纪录。根据行业协\n会上周公布的数据，前十个月国内一共卖出了1280万辆，\n比去年同期增长了32%，其中纯电动车占了六成以上。不\n过，价格战也让很多企业的日子越来越难过。有些车型一\n个季度就便宜了4万块钱，利润几乎被压缩到了零。",
        // A chat: the lines are the author's.
        (1...12).map { "\($0 % 2 == 0 ? "小明" : "Lily")：今天晚上一起吃火锅吧，我七点到第\($0)家店" }.joined(separator: "\n"),
        String(repeating: "很长的句子没有标点", count: 30),
        "看这个 https://example.com/" + String(repeating: "abcdef/", count: 80) + " 很有意思，" + String(repeating: "真的很有意思，", count: 20),
        "The first paragraph is in English and runs on for a while, so that it weighs enough. " + String(repeating: "Another sentence follows it here. ", count: 12) + "\r\n\r\nA second one.",
        "👨‍👩‍👧 我们一家人" + String(repeating: "去了很多地方，吃了很多好吃的东西。", count: 10) + "é cafe\u{301}",
    ]
    static let chunkTexts = ["", "a", "他说：“你好！” 然后走了。版本3.5发布了…真的？Yes. No", "一，二、三,四, five; six：七"]

    static func word(_ id: Int, _ text: String, _ pinyin: String, _ gloss: String, also: [String] = [], original: String? = nil, addOn: String? = nil) -> Segment {
        var segment = Segment(id: id, kind: .word, text: text, original: original ?? text,
                              syllables: pinyin.split(separator: " ").map { Syllable(marked: String($0)) },
                              definitions: [gloss], hskLevel: id % 2 == 0 ? 1 : nil, alternativeReadings: also)
        if let addOn { segment.addOnGlosses = [AddOnGloss(source: "Technical terms", text: addOn)] }
        return segment
    }
    static func pass(_ id: Int, _ text: String) -> Segment { Segment(id: id, kind: .passThrough, text: text, original: text) }

    static let segments = [
        word(0, "我", "wǒ", "I"), word(1, "还", "hái", "still", also: ["huán"]), word(2, "没", "méi", "not", also: ["mò"]),
        word(3, "还", "huán", "to pay back", also: ["hái"]), word(4, "你", "nǐ", "you"), pass(5, "，@Xiao Ming "),
        word(6, "问题", "wèn tí", "question", original: "問題"), word(7, "模型", "mó xíng", "model", addOn: "trained network"),
        pass(8, "“OK”，see https://example.com/a?b=c（3.5%）\n"), word(9, "一点儿", "yī diǎnr", "a bit"), pass(10, "！"),
    ]

    static let inputs: Inputs = {
        let analysis = OfflineAnalysis(source: segments.map(\.original).joined(), segments: segments)
        let long = [Passage(id: 0, text: "我还没还你，", leading: ""), Passage(id: 1, text: "問題模型", leading: "\n\n")]
        let longAnalysis = OfflineAnalysis(source: "我还没还你，\n\n問題模型", segments: segments, passages: [
            AnalysedPassage(passage: long[0], segments: 0..<6), AnalysedPassage(passage: long[1], segments: 6..<8),
        ])
        return Inputs(analysis: analysis, longAnalysis: longAnalysis, english: "I still haven't paid you back.", context: "I read tech news.",
                      terms: [Term(chinese: "微信", english: "WeChat"), Term(chinese: "加油", english: "you've got this", note: "casual")],
                      preceding: "上次吃饭是你请的。", translation: "I still haven't paid you back.")
    }()

    static func requests() -> [RequestCase] {
        let i = inputs, text = i.analysis.source, passages = i.longAnalysis.passages.map(\.passage)
        var cases: [RequestCase] = []
        func add(_ name: String, _ request: AIRequest?) {
            if let request { cases.append(RequestCase(name: name, request: Request(request))) }
        }
        for mode in ReadingMode.allCases {
            add("learn-\(mode.rawValue)", Prompts.learn(text: text, analysis: i.analysis, context: i.context, terms: i.terms, readings: mode, preceding: i.preceding))
            add("learn-bare-\(mode.rawValue)", Prompts.learn(text: text, analysis: i.analysis, context: "", terms: [], readings: mode))
            add("readings-\(mode.rawValue)", Prompts.readings(of: i.analysis, english: i.english, mode: mode))
        }
        for corrections in [true, false] {
            add("learn-passages-\(corrections)", Prompts.learn(passages: passages, count: 120, analysis: i.longAnalysis, context: i.context, terms: i.terms,
                                                               askForCorrections: corrections, preceding: i.preceding))
        }
        add("reverse", Prompts.reverse(text: i.english, context: i.context, terms: i.terms, preceding: nil))
        add("reverse-passages", Prompts.reverse(passages: passages, count: 2, context: i.context, terms: i.terms, preceding: i.preceding))
        add("explain", Prompts.explain(text: text, translation: i.translation, context: i.context, terms: i.terms, glossary: i.analysis.uniqueWords))
        return cases
    }

    static let replies = [
        #"{"translation": "Hi", "readings": {"w1": "hái"}}"#,
        #"<think>hm {"x":1}</think>Sure: {"translation": "Hi", "readingCorrections": [{"word": "还#3", "pinyin": "huán"}]} done"#,
        #"{"translation": "Hi", "readings": {"w1": 3}, "readingCorrections": "none"}"#,
        #"{"chinese": "你好", "note": "casual"}"#, #"{"chinese": "你好"}"#, "no json", "<think>unfinished",
        "```markdown\n**Structure**\n```\n\n---\n```md\nMore\n```", "Text\n```\ncode\n```",
    ]
    static let partials = [
        "", #"{"transl"#, #"{"translation": "Chinese class at"#, #"{"note": "translation", "translation": "a\"b\n\u4f60\ud83d\ude00"}"#, #"{"translation": "cut \u4f"#,
        #"{"passages": {"p01": "One.", "p02": "Tw"#, #"{"passages": {"p01": "One.", "p02": "Two."}, "readingCorrections": []}"#,
    ]
    static let csvTexts = [
        "chinese,english,note\n微信,WeChat,\n加油,\"you've got this, \"\"really\"\"\",\n", "\u{FEFF}a,b\r\n1,\"two\nlines\"\r\n\r\n3,4", "",
    ]

    /// Every character is as wide as its size, as in `ReadingLayoutTests`.
    struct Measure: ReadingMeasuring {
        var style: ReadingStyle
        func width(of text: String, in face: ReadingFace) -> CGFloat {
            switch face {
            case .han: CGFloat(text.count) * style.hanSize
            case .latin: CGFloat(text.count) * style.latinSize / 2
            case .pinyin: CGFloat(text.count) * style.pinyinSize / 2
            }
        }
        func ascent(of face: ReadingFace) -> CGFloat { face == .han ? 24 : face == .latin ? 23 : 11 }
        func descent(of face: ReadingFace) -> CGFloat { face == .han ? 7 : face == .latin ? 5 : 3 }
    }

    static func layouts() -> [LayoutCase] {
        [("short", ReadingStyle.short), ("passage", .passage)].flatMap { name, style in
            [60.0, 200, 340, 900].map { width in
                let layout = ReadingLayout(units: ReadingUnit.all(in: segments), width: width, style: style, measure: Measure(style: style))
                return LayoutCase(segments: segments, style: name, width: width, height: layout.size.height, baselines: layout.rows.map { Double($0.baseline) }, items: layout.items.map { item in
                    Item(word: item.segment?.id, frame: [item.frame.minX, item.frame.minY, item.frame.width, item.frame.height].map { Double($0) }, runs: item.runs.map { run in
                        Run(text: run.text, face: run.face == .han ? "han" : run.face == .latin ? "latin" : "pinyin",
                            x: Double(run.origin.x), y: Double(run.origin.y), width: Double(run.width), tone: run.tone)
                    })
                })
            }
        }
    }
}
