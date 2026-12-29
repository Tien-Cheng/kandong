import Foundation

/// How Kandong talks to a Backend.
public enum BackendType: String, Codable, Sendable {
    case appleIntelligence
    case appleTranslate
    case chatGPT
    case anthropic
    case openAICompatible
    case acp
}

/// A starting point for an ACP (Agent Client Protocol) Backend.
public enum ACPPreset: String, Codable, CaseIterable, Sendable, Identifiable {
    case antigravity, cursor, grokBuild, other

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .antigravity: "Antigravity"
        case .cursor: "Cursor"
        case .grokBuild: "Grok Build"
        case .other: "Other ACP agent"
        }
    }

    /// CLI executable names searched in order when auto-discovering this preset.
    public var executableNames: [String] {
        switch self {
        case .antigravity: ["agy"]
        case .cursor: ["agent", "cursor-agent"]
        case .grokBuild: ["grok"]
        case .other: []
        }
    }

    /// Arguments passed to launch this CLI as a stdio ACP server.
    public var defaultArguments: [String] {
        switch self {
        case .antigravity:
            // --settings is a global flag and must precede the ACP subcommand.
            ["--settings", #"{"permissions":{"deny":["read_file(*)","write_file(*)","command(*)","read_url(*)","execute_url(*)","mcp(*)"]}}"#,
             "acp", "--include-default-customizations=false"]
        case .cursor:
            // Cursor rejects `session/new` in an untrusted cwd. --trust (a global flag, so it precedes
            // the subcommand) trusts only the launch cwd: Kandong's empty per-launch scratch folder.
            // Never --yolo/-f: those also auto-approve tool calls.
            ["--trust", "acp"]
        case .grokBuild: ["agent", "stdio"]
        case .other: []
        }
    }

    /// Non-interactive ACP auth method to invoke if `session/new` reports authentication required.
    public var preferredAuthMethodID: String? {
        switch self {
        case .cursor: "cursor_login"
        case .antigravity, .grokBuild, .other: nil
        }
    }

    /// Terminal command the user can run to sign in to this CLI.
    public var loginCommand: String? {
        switch self {
        case .antigravity: "agy login"
        case .cursor: "agent login"
        case .grokBuild: "grok login"
        case .other: nil
        }
    }

    /// Official page for installing this CLI.
    public var installURL: URL? {
        switch self {
        case .antigravity: URL(string: "https://antigravity.google")
        case .cursor: URL(string: "https://cursor.com/cli")
        case .grokBuild: URL(string: "https://grok.com/product/build")
        case .other: nil
        }
    }

    /// Coding agents often default to high reasoning effort; translate low keeps Lookups snappy.
    public static let defaultReasoning = ReasoningSettings(translate: "low", explain: "")

    /// Curated presets that can be auto-discovered on this Mac.
    public static let discoverable: [ACPPreset] = [.antigravity, .cursor, .grokBuild]
}

/// A starting point for an OpenAI-compatible Backend.
public enum OpenAIPreset: String, Codable, CaseIterable, Sendable, Identifiable {
    case lmStudio, ollama, openRouter, openAI, other

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .lmStudio: "LM Studio"
        case .ollama: "Ollama"
        case .openRouter: "OpenRouter"
        case .openAI: "OpenAI"
        case .other: "Other OpenAI-compatible server"
        }
    }

    public var baseURL: String {
        switch self {
        case .lmStudio: "http://localhost:1234/v1"
        case .ollama: "http://localhost:11434/v1"
        case .openRouter: "https://openrouter.ai/api/v1"
        case .openAI: "https://api.openai.com/v1"
        case .other: "http://localhost:8080/v1"
        }
    }

    /// Hosted services need an API key; local servers don't.
    public var needsKey: Bool { self == .openRouter || self == .openAI }

    /// Small local models translate without thinking; hosted ones are left to decide.
    public var defaultReasoning: ReasoningSettings {
        switch self {
        case .lmStudio: .local
        case .ollama: ReasoningSettings(translate: "off", explain: "off")
        case .openRouter, .openAI, .other: .modelDefault
        }
    }
}

/// How a Backend may change the dictionary's readings (多音字) for the context.
public enum ReadingMode: String, Codable, CaseIterable, Sendable, Identifiable {
    /// The dictionary's readings stand.
    case off
    /// For each word with more than one reading, the model picks one of the dictionary's.
    case choose
    /// The model names any reading it thinks is wrong and gives the right one.
    case free

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .off: "Off — keep the dictionary's"
        case .choose: "Choose among the dictionary's readings"
        case .free: "Correct freely"
        }
    }
}

/// One AI endpoint the user can choose for Lookups.
public struct BackendConfig: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var name: String
    public var type: BackendType
    /// For OpenAI-compatible Backends: what they were set up as.
    public var preset: OpenAIPreset?
    public var openAI: OpenAISettings?
    public var anthropic: AnthropicSettings?
    public var acp: ACPSettings?
    /// The user's choice; nil follows `defaultReadingMode`, which may change with the Backend's URL or
    /// a later release.
    public var readingModeSetting: ReadingMode?

    public init(id: String, name: String, type: BackendType, preset: OpenAIPreset? = nil,
                openAI: OpenAISettings? = nil, anthropic: AnthropicSettings? = nil, acp: ACPSettings? = nil) {
        self.id = id
        self.name = name
        self.type = type
        self.preset = preset
        self.openAI = openAI
        self.anthropic = anthropic
        self.acp = acp
    }

    public static let appleIntelligence = BackendConfig(id: "apple-intelligence", name: "Apple Intelligence", type: .appleIntelligence)
    public static let appleTranslate = BackendConfig(id: "apple-translate", name: "Apple Translate", type: .appleTranslate)
    public static let chatGPT = BackendConfig(id: "chatgpt", name: "ChatGPT", type: .chatGPT)

    /// A new native Claude (Anthropic Messages API) Backend.
    public static func anthropic(id: String = UUID().uuidString.lowercased(), name: String = "Claude") -> BackendConfig {
        BackendConfig(id: id, name: name, type: .anthropic, anthropic: AnthropicSettings())
    }

    /// A new OpenAI-compatible Backend from a preset.
    public static func openAI(_ preset: OpenAIPreset, id: String = UUID().uuidString.lowercased(), name: String? = nil) -> BackendConfig {
        BackendConfig(id: id, name: name ?? preset.displayName, type: .openAICompatible, preset: preset,
                      openAI: OpenAISettings(baseURL: preset.baseURL))
    }

    /// A new ACP Backend from a preset.
    public static func acp(_ preset: ACPPreset, id: String = UUID().uuidString.lowercased(), name: String? = nil,
                           command: String = "", arguments: [String]? = nil) -> BackendConfig {
        BackendConfig(
            id: id,
            name: name ?? preset.displayName,
            type: .acp,
            acp: ACPSettings(preset: preset, command: command, arguments: arguments ?? preset.defaultArguments)
        )
    }

    public var isBuiltIn: Bool { type == .appleIntelligence || type == .appleTranslate || type == .chatGPT }

    public var supportsExplanations: Bool { type != .appleTranslate }

    public var isLMStudio: Bool { preset == .lmStudio }

    /// How this Backend may change readings.
    public var readingMode: ReadingMode {
        get { readingModeSetting ?? defaultReadingMode }
        set { readingModeSetting = newValue }
    }

    /// From `KandongEval` (39 多音字 sentences, 12 the dictionary gets wrong): Apple Intelligence and
    /// Gemma 4 E4B fix none freely but 4 and 9 when choosing among the dictionary's readings; Codex
    /// fixes all 12 freely and 11 choosing (一行 has no right option). Small models on this Mac choose;
    /// large hosted ones correct freely.
    public var defaultReadingMode: ReadingMode {
        switch type {
        case .appleIntelligence: .choose
        case .appleTranslate: .off
        case .chatGPT, .acp: .free
        case .anthropic, .openAICompatible: isOnDevice ? .choose : .free
        }
    }

    /// How much an OpenAI-compatible, Anthropic or ACP Backend's model thinks per task.
    public var reasoning: ReasoningSettings {
        get {
            switch type {
            case .anthropic: anthropic?.reasoning ?? .modelDefault
            case .acp: acp?.reasoning ?? ACPPreset.defaultReasoning
            default: openAI?.reasoning ?? (preset ?? .other).defaultReasoning
            }
        }
        set {
            switch type {
            case .anthropic:
                var current = anthropic ?? AnthropicSettings()
                current.reasoning = newValue
                anthropic = current
            case .acp:
                var current = acp ?? ACPSettings(preset: .other)
                current.reasoning = newValue
                acp = current
            default:
                openAI?.reasoning = newValue
            }
        }
    }

    /// Where its manual API key is kept in the Keychain.
    public var keychainAccount: String { "api-key-\(id)" }

    /// Where a browser-issued OpenRouter OAuth key is kept in the Keychain (bound to `https://openrouter.ai`).
    public var openRouterOAuthKeychainAccount: String { "openrouter-oauth-key-\(id)" }

    /// Whether text sent to it stays on this Mac.
    public var isOnDevice: Bool {
        switch type {
        case .appleIntelligence, .appleTranslate: return true
        case .chatGPT, .acp: return false
        case .anthropic:
            guard let host = anthropic.flatMap({ URL(string: $0.baseURL) })?.host else { return false }
            return ["localhost", "127.0.0.1", "::1", "[::1]"].contains(host)
        case .openAICompatible:
            guard let host = openAI.flatMap({ URL(string: $0.baseURL) })?.host else { return false }
            return ["localhost", "127.0.0.1", "::1", "[::1]"].contains(host)
        }
    }
}

/// Keychain accounts renamed when Backends became a list; moved once at launch.
public let legacyKeychainAccounts: [(from: String, to: String)] = [("custom-api-key", "api-key-custom")]

extension BackendConfig {
    private enum CodingKeys: String, CodingKey { case id, name, type, preset, openAI, anthropic, acp, readingModeSetting }

    // A reading mode this version doesn't know (from a newer one) falls back to the default rather
    // than losing the Backend.
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        if try c.decode(String.self, forKey: .type) == "codex" {
            self = .chatGPT
            readingModeSetting = (try? c.decodeIfPresent(String.self, forKey: .readingModeSetting)).flatMap { $0.flatMap(ReadingMode.init(rawValue:)) }
            return
        }
        id = try c.decode(String.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
        type = try c.decode(BackendType.self, forKey: .type)
        preset = try c.decodeIfPresent(OpenAIPreset.self, forKey: .preset)
        openAI = try c.decodeIfPresent(OpenAISettings.self, forKey: .openAI)
        anthropic = try c.decodeIfPresent(AnthropicSettings.self, forKey: .anthropic)
        acp = try c.decodeIfPresent(ACPSettings.self, forKey: .acp)
        readingModeSetting = (try? c.decodeIfPresent(String.self, forKey: .readingModeSetting)).flatMap { $0.flatMap(ReadingMode.init(rawValue:)) }
    }
}
