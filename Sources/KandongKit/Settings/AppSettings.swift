import Foundation

/// Whether an OpenAI-compatible model can read images.
public enum VisionSupport: String, Codable, CaseIterable, Sendable {
    case auto, yes, no
}

/// Preferences only. ChatGPT credentials are kept separately in the login Keychain.
public struct ChatGPTSettings: Codable, Hashable, Sendable {
    public var accountID: String?
    /// Empty chooses the first visible model offered by the account.
    public var model = ""
    public var vision: VisionSupport = .auto
    public var reasoning: ReasoningSettings = .modelDefault
    /// Acknowledged registrations, so ordinary reconnects don't repeat the welcome message.
    public var welcomedAccountIDs: [String] = []

    public init() {}

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        accountID = try c.decodeIfPresent(String.self, forKey: .accountID)
        model = (try? c.decodeIfPresent(String.self, forKey: .model)) ?? ""
        vision = (try? c.decodeIfPresent(VisionSupport.self, forKey: .vision)) ?? .auto
        reasoning = (try? c.decodeIfPresent(ReasoningSettings.self, forKey: .reasoning)) ?? .modelDefault
        welcomedAccountIDs = (try? c.decodeIfPresent([String].self, forKey: .welcomedAccountIDs)) ?? []
    }
}

public struct OpenAISettings: Codable, Hashable, Sendable {
    /// Base URL including the `/v1` suffix.
    public var baseURL: String
    /// Model id; empty means the first available model.
    public var model = ""
    public var vision: VisionSupport = .auto
    /// How much the model thinks per task; nil means the Backend's preset default.
    public var reasoning: ReasoningSettings?

    public init(baseURL: String) {
        self.baseURL = baseURL
    }
}

/// Settings for a native Claude (Anthropic Messages API) Backend. API keys live in the login Keychain.
public struct AnthropicSettings: Codable, Hashable, Sendable {
    public static let defaultBaseURL = "https://api.anthropic.com"
    /// Base URL without the `/v1/...` suffix.
    public var baseURL: String
    /// Model id; empty means the first model returned by `/v1/models`.
    public var model = ""
    public var vision: VisionSupport = .auto
    public var reasoning: ReasoningSettings = .modelDefault

    public init(baseURL: String = Self.defaultBaseURL) {
        self.baseURL = baseURL
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        baseURL = (try? c.decodeIfPresent(String.self, forKey: .baseURL)) ?? Self.defaultBaseURL
        model = (try? c.decodeIfPresent(String.self, forKey: .model)) ?? ""
        vision = (try? c.decodeIfPresent(VisionSupport.self, forKey: .vision)) ?? .auto
        reasoning = (try? c.decodeIfPresent(ReasoningSettings.self, forKey: .reasoning)) ?? .modelDefault
    }
}

/// Settings for an ACP (Agent Client Protocol) coding-agent Backend.
public struct ACPSettings: Codable, Hashable, Sendable {
    public var preset: ACPPreset
    /// Optional executable override for curated presets; required command or path for `.other`.
    public var command: String
    /// Launch arguments for `.other` (curated presets always use `preset.defaultArguments`).
    public var arguments: [String]
    /// Model id; empty uses the agent's own default.
    public var model = ""
    public var vision: VisionSupport = .auto
    public var reasoning: ReasoningSettings = ACPPreset.defaultReasoning

    public init(
        preset: ACPPreset,
        command: String = "",
        arguments: [String]? = nil,
        model: String = "",
        vision: VisionSupport = .auto,
        reasoning: ReasoningSettings = ACPPreset.defaultReasoning
    ) {
        self.preset = preset
        self.command = command
        self.arguments = arguments ?? preset.defaultArguments
        self.model = model
        self.vision = vision
        self.reasoning = reasoning
    }

    /// Arguments actually passed when launching the ACP subprocess.
    public var effectiveArguments: [String] {
        preset == .other ? arguments : preset.defaultArguments
    }

    /// Splits a shell-like argument string into tokens, respecting single/double quotes and backslash escapes.
    public static func parseArguments(_ text: String) -> [String] {
        var result: [String] = []
        var current = ""
        var inToken = false
        var quote: Character?
        var escaping = false

        for ch in text {
            if escaping {
                current.append(ch)
                inToken = true
                escaping = false
                continue
            }
            if let q = quote {
                if ch == "\\" && q == "\"" {
                    escaping = true
                } else if ch == q {
                    quote = nil
                } else {
                    current.append(ch)
                }
                continue
            }
            if ch == "\\" {
                escaping = true
                inToken = true
            } else if ch == "\"" || ch == "'" {
                quote = ch
                inToken = true
            } else if ch.isWhitespace {
                if inToken {
                    result.append(current)
                    current = ""
                    inToken = false
                }
            } else {
                current.append(ch)
                inToken = true
            }
        }
        if escaping { current.append("\\") }
        if inToken { result.append(current) }
        return result
    }

    /// Formats an argument array back into a single editable string.
    public static func formatArguments(_ arguments: [String]) -> String {
        arguments.map { arg in
            guard arg.isEmpty || arg.contains(where: { $0.isWhitespace || $0 == "\"" || $0 == "'" || $0 == "\\" }) else {
                return arg
            }
            let escaped = arg.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"")
            return "\"\(escaped)\""
        }.joined(separator: " ")
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let decodedPreset = (try? c.decodeIfPresent(ACPPreset.self, forKey: .preset)) ?? .other
        preset = decodedPreset
        command = (try? c.decodeIfPresent(String.self, forKey: .command)) ?? ""
        arguments = (try? c.decodeIfPresent([String].self, forKey: .arguments)) ?? decodedPreset.defaultArguments
        model = (try? c.decodeIfPresent(String.self, forKey: .model)) ?? ""
        vision = (try? c.decodeIfPresent(VisionSupport.self, forKey: .vision)) ?? .auto
        reasoning = (try? c.decodeIfPresent(ReasoningSettings.self, forKey: .reasoning)) ?? ACPPreset.defaultReasoning
    }
}

/// A key and modifiers, independent of AppKit/Carbon.
public struct KeyCombo: Codable, Hashable, Sendable {
    public var keyCode: UInt32
    public var command = false
    public var option = false
    public var control = false
    public var shift = false

    public init(keyCode: UInt32, command: Bool = false, option: Bool = false, control: Bool = false, shift: Bool = false) {
        self.keyCode = keyCode
        self.command = command
        self.option = option
        self.control = control
        self.shift = shift
    }

    public var withShift: KeyCombo {
        var combo = self
        combo.shift = true
        return combo
    }
}

public enum HotkeyAction: String, Codable, CodingKeyRepresentable, CaseIterable, Sendable, Identifiable {
    case lookupSelection
    case captureScreen
    case lookupClipboard

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .lookupSelection: "Look up selection"
        case .captureScreen: "Capture screen region"
        case .lookupClipboard: "Look up clipboard"
        }
    }
}

public struct AppSettings: Codable, Hashable, Sendable {
    /// Every Backend the user can choose, built-in ones first.
    public var backends: [BackendConfig] = AppSettings.defaultBackends
    public var defaultBackendID = BackendConfig.appleIntelligence.id
    /// Used when the user holds ⇧.
    public var localBackendID = BackendConfig.appleIntelligence.id
    public var chatGPT = ChatGPTSettings()

    public var hotkeys: [HotkeyAction: KeyCombo] = AppSettings.defaultHotkeys
    /// Modifier key that looks up the selection when tapped alone. Right ⌘ by default; right ⌥ is
    /// common for dictation tools.
    public var tapKey: TapKey = .rightCommand

    /// HSK band at or below which words count as known; 0 = off.
    public var myLevel = 0
    /// Whether the user has answered the panel's one-time question about My level.
    public var hasChosenLevel = false
    /// Whether the user has answered the panel's one-time question about opening at login. Whether
    /// Kandong does open at login isn't kept here: macOS knows, and the user can change it there.
    public var hasAnsweredOpenAtLogin = false
    public var pinyinForUnknownOnly = false
    /// How the Chinese in the Reading is set.
    public var readingTypeface: ReadingTypeface = .kai
    public var alwaysExplain = false
    public var workspacePath = "~/.config/kandong"
    public var historyRetentionDays = 90

    // Carbon virtual key codes: L = 37, S = 1, V = 9.
    public static let defaultHotkeys: [HotkeyAction: KeyCombo] = [
        .lookupSelection: KeyCombo(keyCode: 37, option: true, control: true),
        .captureScreen: KeyCombo(keyCode: 1, option: true, control: true),
        .lookupClipboard: KeyCombo(keyCode: 9, option: true, control: true),
    ]

    static let defaultBackends: [BackendConfig] = [.appleIntelligence, .appleTranslate, .chatGPT, .openAI(.lmStudio, id: "lmstudio")]

    public init() {}

    public func backend(id: String) -> BackendConfig? {
        backends.first { $0.id == id }
    }

    /// The Backend that was asked for a History entry, to ask it more. Nil if it's gone, or may have
    /// kept text on this Mac then and doesn't now: the user has to say where the text may go. Entries
    /// from before ids were kept go by the Backend's `label`, which doesn't say where it was: only a
    /// Backend on this Mac is taken at its word.
    public func backend(of entry: HistoryEntry, label: (BackendConfig) -> String) -> BackendConfig? {
        guard !entry.backendID.isEmpty else {
            return backends.first { label($0) == entry.backend && $0.isOnDevice }
        }
        guard let config = backend(id: entry.backendID), config.isOnDevice || !entry.backendWasLocal else { return nil }
        return config
    }

    /// Whether the panel still asks which words the user already knows.
    public var asksAboutLevel: Bool { !hasChosenLevel && myLevel == 0 }

    /// The Backend for a Lookup: the Local one when ⇧ is held. The Local one must keep text on this
    /// Mac, even if its URL was edited since it was chosen; otherwise Apple Intelligence answers.
    public func backend(local: Bool) -> BackendConfig {
        guard local else { return backend(id: defaultBackendID) ?? .appleIntelligence }
        guard let config = backend(id: localBackendID), config.isOnDevice else { return .appleIntelligence }
        return config
    }

    /// The Backend a Lookup used, with its current settings, to ask it something more. A Backend that
    /// kept the text on this Mac and has since been pointed elsewhere is used as it was: sending the
    /// text to another machine is for the user to choose.
    public func latest(of used: BackendConfig) -> BackendConfig {
        guard let current = backend(id: used.id), current.isOnDevice || !used.isOnDevice else { return used }
        return current
    }

    /// The same settings with Default and Local pointing at Backends that exist (and a Local one on
    /// this Mac), so edits like changing a URL or removing a Backend can't leave them dangling.
    public func normalized() -> AppSettings {
        var settings = self
        if backend(id: defaultBackendID) == nil { settings.defaultBackendID = BackendConfig.appleIntelligence.id }
        if backend(id: localBackendID)?.isOnDevice != true { settings.localBackendID = BackendConfig.appleIntelligence.id }
        return settings
    }

    /// Backends that keep text on this Mac, which may be the Local backend.
    public var localCandidates: [BackendConfig] {
        backends.filter(\.isOnDevice)
    }

    /// Removes a user-added Backend; if it was the Default or Local one, Apple Intelligence takes its place.
    public mutating func removeBackend(id: String) {
        guard let config = backend(id: id), !config.isBuiltIn else { return }
        backends.removeAll { $0.id == id }
        if defaultBackendID == id { defaultBackendID = BackendConfig.appleIntelligence.id }
        if localBackendID == id { localBackendID = BackendConfig.appleIntelligence.id }
    }

    enum CodingKeys: String, CodingKey {
        case backends, defaultBackendID, localBackendID, chatGPT, hotkeys, tapKey, myLevel, hasChosenLevel, pinyinForUnknownOnly
        case hasAnsweredOpenAtLogin, readingTypeface, alwaysExplain, workspacePath, historyRetentionDays
    }

    /// Before Backends were a list there was one LM Studio and one custom endpoint, chosen by kind.
    private enum LegacyKeys: String, CodingKey {
        case defaultBackend, localBackend, lmStudio, custom
    }

    private struct StoredBackend: Decodable {
        let config: BackendConfig
        let wasCodex: Bool
        private enum CodingKeys: String, CodingKey { case type }
        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            wasCodex = try c.decode(String.self, forKey: .type) == "codex"
            config = try BackendConfig(from: decoder)
        }
    }

    // Decoding tolerates missing keys so settings survive app updates.
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let d = AppSettings()
        if let stored = try? c.decodeIfPresent([StoredBackend].self, forKey: .backends) {
            // An explicit ChatGPT configuration wins over the old Codex entry in transitional releases.
            let backends = stored.filter { !$0.wasCodex }.map(\.config)
            // Built-ins always exist, even if an edited settings file lost them.
            let missing = [BackendConfig.appleIntelligence].filter { builtIn in !backends.contains { $0.id == builtIn.id } }
            self.backends = missing + backends
            if !self.backends.contains(where: { $0.id == BackendConfig.chatGPT.id }) {
                let index = self.backends.firstIndex(where: { $0.id == BackendConfig.appleIntelligence.id }).map { $0 + 1 } ?? 0
                self.backends.insert(stored.first(where: \.wasCodex)?.config ?? .chatGPT, at: index)
            }
            if !self.backends.contains(where: { $0.id == BackendConfig.appleTranslate.id }) {
                let index = self.backends.firstIndex(where: { $0.id == BackendConfig.appleIntelligence.id }).map { $0 + 1 } ?? 0
                self.backends.insert(.appleTranslate, at: index)
            }
            defaultBackendID = (try? c.decodeIfPresent(String.self, forKey: .defaultBackendID)) ?? d.defaultBackendID
            localBackendID = (try? c.decodeIfPresent(String.self, forKey: .localBackendID)) ?? d.localBackendID
            if defaultBackendID == "codex" { defaultBackendID = BackendConfig.chatGPT.id }
        } else {
            try migrateLegacyBackends(from: decoder)
        }
        self = normalized()
        chatGPT = (try? c.decodeIfPresent(ChatGPTSettings.self, forKey: .chatGPT)) ?? d.chatGPT
        hotkeys = d.hotkeys.merging((try? c.decodeIfPresent([HotkeyAction: KeyCombo].self, forKey: .hotkeys)) ?? [:]) { $1 }
        tapKey = (try? c.decodeIfPresent(TapKey.self, forKey: .tapKey)) ?? d.tapKey
        myLevel = (try? c.decodeIfPresent(Int.self, forKey: .myLevel)) ?? d.myLevel
        // Someone who already set a level has answered the question.
        hasChosenLevel = (try? c.decodeIfPresent(Bool.self, forKey: .hasChosenLevel)) ?? (myLevel != 0)
        hasAnsweredOpenAtLogin = (try? c.decodeIfPresent(Bool.self, forKey: .hasAnsweredOpenAtLogin)) ?? d.hasAnsweredOpenAtLogin
        readingTypeface = (try? c.decodeIfPresent(ReadingTypeface.self, forKey: .readingTypeface)) ?? d.readingTypeface
        pinyinForUnknownOnly = (try? c.decodeIfPresent(Bool.self, forKey: .pinyinForUnknownOnly)) ?? d.pinyinForUnknownOnly
        alwaysExplain = (try? c.decodeIfPresent(Bool.self, forKey: .alwaysExplain)) ?? d.alwaysExplain
        workspacePath = (try? c.decodeIfPresent(String.self, forKey: .workspacePath)) ?? d.workspacePath
        historyRetentionDays = (try? c.decodeIfPresent(Int.self, forKey: .historyRetentionDays)) ?? d.historyRetentionDays
    }

    /// Turns the old fixed LM Studio and custom endpoints into Backends, keeping the user's choices.
    private mutating func migrateLegacyBackends(from decoder: Decoder) throws {
        let legacy = try decoder.container(keyedBy: LegacyKeys.self)
        var lmStudio = BackendConfig.openAI(.lmStudio, id: "lmstudio")
        if let settings = try? legacy.decodeIfPresent(OpenAISettings.self, forKey: .lmStudio) { lmStudio.openAI = settings }
        backends = [.appleIntelligence, .appleTranslate, .chatGPT, lmStudio]
        let kinds = [LegacyKeys.defaultBackend, .localBackend].map { try? legacy.decodeIfPresent(String.self, forKey: $0) }
        // Old versions always saved the custom endpoint; if it's missing but chosen, use its old default.
        let customSettings = (try? legacy.decodeIfPresent(OpenAISettings.self, forKey: .custom))
            ?? (kinds.contains("custom") ? OpenAISettings(baseURL: "http://localhost:11434/v1") : nil)
        if let settings = customSettings {
            let preset: OpenAIPreset = URL(string: settings.baseURL)?.port == 11434 ? .ollama : .other
            var custom = BackendConfig.openAI(preset, id: "custom")
            custom.openAI = settings
            backends.append(custom)
        }
        func id(forKind kind: String?) -> String? {
            switch kind {
            case "appleIntelligence": BackendConfig.appleIntelligence.id
            case "codex", "chatGPT": BackendConfig.chatGPT.id
            case "lmStudio": "lmstudio"
            case "custom": backend(id: "custom")?.id
            default: nil
            }
        }
        defaultBackendID = id(forKind: kinds[0] ?? nil) ?? BackendConfig.appleIntelligence.id
        localBackendID = id(forKind: kinds[1] ?? nil) ?? BackendConfig.appleIntelligence.id
    }
}

extension OpenAISettings {
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        baseURL = try c.decode(String.self, forKey: .baseURL)
        model = (try? c.decodeIfPresent(String.self, forKey: .model)) ?? ""
        vision = (try? c.decodeIfPresent(VisionSupport.self, forKey: .vision)) ?? .auto
        reasoning = try? c.decodeIfPresent(ReasoningSettings.self, forKey: .reasoning)
    }
}

/// How the Chinese in the Reading is set: in LXGW WenKai, the regular-script face of Kandong's icon,
/// or in the system's PingFang, as most apps show it.
public enum ReadingTypeface: String, Codable, CaseIterable, Sendable, Identifiable {
    case kai
    case system

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .kai: "LXGW WenKai"
        case .system: "System (PingFang)"
        }
    }
}
