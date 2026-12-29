import Foundation
import KandongKit
import Translation

@MainActor
enum AppleTranslate {
    private static let chinese = Locale.Language(identifier: "zh-Hans")
    private static let english = Locale.Language(identifier: "en")

    private static func languages(for direction: Direction) -> (source: Locale.Language, target: Locale.Language) {
        direction == .learn ? (chinese, english) : (english, chinese)
    }

    private static func availability(for direction: Direction) async -> LanguageAvailability.Status {
        let (source, target) = languages(for: direction)
        if #available(macOS 26.4, *) {
            return await LanguageAvailability(preferredStrategy: .lowLatency).status(from: source, to: target)
        }
        return await LanguageAvailability().status(from: source, to: target)
    }

    static func status(for direction: Direction = .learn) async -> BackendStatus {
        switch await availability(for: direction) {
        case .installed: return .ready("Simplified Chinese and English installed")
        case .supported: return .needsSetup("Download Simplified Chinese and English in AI → Apple Translate")
        case .unsupported: return .unavailable("Simplified Chinese and English are unavailable on this Mac")
        @unknown default: return .unavailable("Could not check Apple Translate languages")
        }
    }

    static var downloadConfiguration: TranslationSession.Configuration {
        if #available(macOS 26.4, *) {
            return .init(source: chinese, target: english, preferredStrategy: .lowLatency)
        }
        return .init(source: chinese, target: english)
    }

    static func translate(_ text: String, direction: Direction) async throws -> String {
        try Task.checkCancellation()
        let (source, target) = languages(for: direction)
        let session: TranslationSession
        if #available(macOS 26.4, *) {
            session = TranslationSession(installedSource: source, target: target, preferredStrategy: .lowLatency)
        } else {
            session = TranslationSession(installedSource: source, target: target)
        }
        guard await session.isReady else {
            let status = await status(for: direction)
            throw Unavailable(message: status.isReady ? "Apple Translate couldn’t start a session." : status.message)
        }
        try Task.checkCancellation()
        let result = try await session.translate(text).targetText
        try Task.checkCancellation()
        return result
    }

    private struct Unavailable: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }
}
