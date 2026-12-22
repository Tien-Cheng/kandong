import Foundation
import Testing
@testable import KandongKit

@Suite(.serialized, .timeLimit(.minutes(1))) struct ReportClientTests {
    private static let system = SystemInfo(version: "0.5.1", build: "120", macOS: "macOS 27.0.1 (26A434)", mac: "Mac15,3", backend: "Apple Intelligence")

    private func client(_ respond: @escaping @Sendable (URLRequest) throws -> (Int, String)) -> ReportClient {
        ReportStubProtocol.handler = respond
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [ReportStubProtocol.self]
        return ReportClient(endpoint: URL(string: "https://reports.test/")!, appVersion: "0.5.1", session: URLSession(configuration: config))
    }

    @Test func sendsFeedback() async throws {
        let seen = Locked<URLRequest?>(nil)
        let client = client { request in
            seen.set(request)
            return (201, #"{"issueURL":"https://github.com/Tien-Cheng/kandong/issues/42"}"#)
        }
        try await client.send(.feedback(FeedbackSubmission(kind: .suggestion, message: " Pinyin size \n\nBigger please\n", contact: " jane@example.com ", system: Self.system)))
        let request = try #require(seen.value)
        #expect(request.url?.absoluteString == "https://reports.test/v1/feedback")
        #expect(request.httpMethod == "POST")
        #expect(request.value(forHTTPHeaderField: "User-Agent") == "Kandong/0.5.1")
        let body = try #require(try JSONSerialization.jsonObject(with: ReportStubProtocol.body(of: request)) as? [String: Any])
        #expect(body["kind"] as? String == "suggestion")
        #expect(body["title"] as? String == "Pinyin size")
        #expect(body["details"] as? String == "Bigger please")
        #expect(body["contact"] as? String == "jane@example.com")
        #expect(body["lookup"] == nil)
        #expect((body["system"] as? [String: Any])?["backend"] as? String == "Apple Intelligence")
    }

    @Test func sendsCrashesToTheCrashEndpoint() async throws {
        let seen = Locked<URLRequest?>(nil)
        let client = client { request in
            seen.set(request)
            return (200, #"{"issueURL":"https://github.com/Tien-Cheng/kandong/issues/7"}"#)
        }
        let report = try CrashReport.parse(ipsData: Data(contentsOf: try #require(Bundle.module.url(forResource: "Fixtures/crash-swift-runtime", withExtension: "ips"))))
        try await client.send(.crash(CrashSubmission(report, occurrences: 3, note: "Clicked a kandong:// link")))
        let request = try #require(seen.value)
        #expect(request.url?.path == "/v1/crash")
        let body = try #require(try JSONSerialization.jsonObject(with: ReportStubProtocol.body(of: request)) as? [String: Any])
        #expect(body["signature"] as? String == report.signature)
        #expect(body["occurrences"] as? Int == 3)
        #expect(body["note"] as? String == "Clicked a kandong:// link")
        #expect(body["report"] as? String == report.summary)
    }

    @Test func explainsFailures() async throws {
        let feedback = Report.feedback(FeedbackSubmission(kind: .problem, message: "x", system: Self.system))
        await #expect(throws: ReportError.rateLimited) { try await client { _ in (429, "{}") }.send(feedback) }
        await #expect(throws: ReportError.rejected("Title is too long.")) { try await client { _ in (400, #"{"error":"Title is too long."}"#) }.send(feedback) }
        await #expect(throws: ReportError.rejected("Paused.")) { try await client { _ in (503, #"{"error":"Paused."}"#) }.send(feedback) }
        await #expect(throws: ReportError.unavailable) { try await client { _ in (502, "bad gateway") }.send(feedback) }
        await #expect(throws: ReportError.offline) { try await client { _ in throw URLError(.notConnectedToInternet) }.send(feedback) }
        await #expect(throws: ReportError.unavailable) { try await client { _ in (200, "{}") }.send(feedback) }
    }

    @Test func theFirstLineIsTheTitle() {
        #expect(FeedbackSubmission.split("One line") == ("One line", ""))
        #expect(FeedbackSubmission.split("\nTitle \r\n\nMore\nand more\n") == ("Title", "More\nand more"))
        let long = String(repeating: "行", count: 119) + "👩‍👩‍👧 end"
        let (title, details) = FeedbackSubmission.split(long)
        #expect(title == String(repeating: "行", count: 119) + "…")
        #expect(title.utf16.count == 120)
        #expect(details == long)
    }

    @Test func excerptHasTheTextReadingsAndTranslation() {
        let words = [Segment(id: 0, kind: .word, text: "银行", original: "銀行", syllables: [Syllable(marked: "yín"), Syllable(marked: "háng")])]
        let learn = LookupExcerpt.text(source: "銀行", direction: .learn, words: words, translation: "Bank")
        #expect(learn == "Text: 銀行\n\nReadings: 銀行 \(words[0].pinyin)\n\nTranslation: Bank")
        let reverse = LookupExcerpt.text(source: "Bank", direction: .reverse, words: words, translation: "銀行")
        #expect(reverse == "Text: Bank\n\nChinese: 銀行\n\nReadings: 銀行 \(words[0].pinyin)")
        #expect(LookupExcerpt.text(source: "你好", direction: .learn, words: [], translation: nil) == "Text: 你好")
        #expect(LookupExcerpt.text(source: String(repeating: "长", count: 9_000), direction: .learn, words: [], translation: String(repeating: "x", count: 9_000)).utf16.count < 10_000)
    }

    @Test func reportsABackendsKindNotItsName() {
        #expect(BackendConfig.openAI(.other, name: "Jane's server").reportedKind == "OpenAI-compatible")
        #expect(BackendConfig.openAI(.ollama, name: "secret-model").reportedKind == "Ollama")
        #expect(BackendConfig.acp(.cursor, name: "mine").reportedKind == "Cursor")
        #expect(BackendConfig.anthropic(name: "Work").reportedKind == "Anthropic")
    }
}

private final class Locked<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Value
    init(_ value: Value) { stored = value }
    var value: Value { lock.withLock { stored } }
    func set(_ value: Value) { lock.withLock { stored = value } }
}

private final class ReportStubProtocol: URLProtocol {
    nonisolated(unsafe) static var handler: (@Sendable (URLRequest) throws -> (Int, String))?

    static func body(of request: URLRequest) -> Data {
        if let body = request.httpBody { return body }
        guard let stream = request.httpBodyStream else { return Data() }
        stream.open(); defer { stream.close() }
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 4096)
        while stream.hasBytesAvailable {
            let count = stream.read(&buffer, maxLength: buffer.count)
            if count <= 0 { break }
            data.append(contentsOf: buffer.prefix(count))
        }
        return data
    }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        do {
            let (status, text) = try Self.handler!(request)
            let response = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "application/json"])!
            client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
            client?.urlProtocol(self, didLoad: Data(text.utf8))
            client?.urlProtocolDidFinishLoading(self)
        } catch { client?.urlProtocol(self, didFailWithError: error) }
    }
    override func stopLoading() {}
}
