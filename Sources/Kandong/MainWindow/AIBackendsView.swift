import SwiftUI
import KandongKit
import Translation

/// The AI section: which Backend answers Lookups, every Backend's status, and its settings.
struct AIBackendsView: View {
    @Bindable var model: AppModel
    @Binding var selectedID: String

    var body: some View {
        Form {
            Section {
                Picker("Default backend", selection: $model.settings.defaultBackendID) {
                    ForEach(model.settings.backends) { Text($0.name).tag($0.id) }
                }
                Picker("Local backend (hold ⇧)", selection: $model.settings.localBackendID) {
                    ForEach(model.settings.localCandidates) { Text($0.name).tag($0.id) }
                }
            } footer: {
                Text("Hold ⇧ with any shortcut to use the Local backend instead — for private messages you'd rather keep on this Mac. Only Backends that run on this Mac can be the Local one.")
            }

            Section {
                ForEach(model.settings.backends) { config in
                    BackendRow(model: model, config: config, isSelected: config.id == selectedID)
                        .contentShape(Rectangle())
                        .onTapGesture { selectedID = config.id }
                        .contextMenu { menu(for: config) }
                }
                Menu("Add Backend") {
                    Button("Claude (Anthropic)") { selectedID = model.addAnthropicBackend().id }
                    Divider()
                    ForEach(ACPPreset.allCases) { preset in
                        let installed = model.installedACPPresets[preset] != nil
                        Button(installed ? "\(preset.displayName) (installed)" : preset.displayName) {
                            selectedID = model.addACPBackend(preset).id
                        }
                    }
                    Divider()
                    ForEach(OpenAIPreset.allCases) { preset in
                        Button(preset.displayName) { selectedID = model.addBackend(preset).id }
                    }
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
            } header: {
                Text("Backends")
            } footer: {
                Text("Add Claude, Antigravity, Cursor, Grok Build, OpenRouter, Ollama, OpenAI or any OpenAI-compatible or ACP agent. Right-click a Backend to make it the default.")
            }

            if let config = model.settings.backend(id: selectedID) {
                if config.type == .appleTranslate {
                    AppleTranslateDetail(model: model)
                } else {
                    BackendDetail(model: model, config: binding(for: config)) { selectedID = BackendConfig.appleIntelligence.id }
                        .id(selectedID)
                }
            }
        }
        .formStyle(.grouped)
        .task {
            if !model.isPreview {
                model.refreshInstalledACPPresets()
                await model.refreshStatuses()
            }
        }
        .onChange(of: model.settings.backends.map(\.id)) { previous, current in
            guard !model.isPreview else { return }
            for id in current where !previous.contains(id) {
                Task { await model.refreshStatuses(only: id) }
            }
        }
        .onChange(of: model.chatGPTConnecting, initial: true) {
            if model.chatGPTConnecting { selectedID = BackendConfig.chatGPT.id }
        }
        .onChange(of: model.openRouterConnectingBackendID, initial: true) {
            if let id = model.openRouterConnectingBackendID { selectedID = id }
        }
        .sheet(isPresented: Binding(
            get: { model.chatGPTWelcomeAccountID != nil },
            set: { if !$0 { model.acknowledgeChatGPTWelcome(useByDefault: false) } }
        )) {
            VStack(alignment: .leading, spacing: 16) {
                Text("You're using your ChatGPT plan").font(.title2.bold())
                Text("Eligible AI requests in Kandong use your ChatGPT plan. You can review usage and manage Kandong's access in ChatGPT settings.")
                Link("Manage usage", destination: ChatGPTBackend.usageURL)
                Text("Your current default backend stays selected unless you choose ChatGPT.")
                    .foregroundStyle(.secondary)
                HStack {
                    Button("Got it") { model.acknowledgeChatGPTWelcome(useByDefault: false) }
                        .keyboardShortcut(.cancelAction)
                    Spacer()
                    Button("Use ChatGPT by default") { model.acknowledgeChatGPTWelcome(useByDefault: true) }
                        .buttonStyle(.borderedProminent)
                }
            }
            .padding(24)
            .frame(width: 440)
        }
    }

    /// Looks the Backend up by id on every access, so a removed one can't index past the list.
    private func binding(for config: BackendConfig) -> Binding<BackendConfig> {
        Binding(
            get: { model.settings.backend(id: config.id) ?? config },
            set: { updated in
                guard let index = model.settings.backends.firstIndex(where: { $0.id == config.id }) else { return }
                model.settings.backends[index] = updated
            }
        )
    }

    @ViewBuilder private func menu(for config: BackendConfig) -> some View {
        Button("Make Default") { model.settings.defaultBackendID = config.id }
            .disabled(model.settings.defaultBackendID == config.id)
        Button("Use for ⇧ (Local)") { model.settings.localBackendID = config.id }
            .disabled(!config.isOnDevice || model.settings.localBackendID == config.id)
        Button("Check Again") {
            Task {
                await model.refreshStatuses(only: config.id, clearChatGPTFailure: config.type == .chatGPT, refreshACP: true)
            }
        }
        if !config.isBuiltIn {
            Divider()
            Button("Remove", role: .destructive) { model.removeBackend(config) }
        }
    }
}

private struct BackendRow: View {
    let model: AppModel
    let config: BackendConfig
    let isSelected: Bool

    var body: some View {
        HStack(spacing: 8) {
            StatusDot(status: model.statuses[config.id])
            VStack(alignment: .leading, spacing: 1) {
                Text(config.name).fontWeight(isSelected ? .semibold : .regular)
                Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer()
            if model.settings.defaultBackendID == config.id { Chip("Default", color: .accentColor) }
            if model.settings.localBackendID == config.id { Chip("⇧ Local", color: .green) }
            Image(systemName: config.isOnDevice ? "desktopcomputer" : "cloud")
                .foregroundStyle(.secondary)
                .help(config.isOnDevice ? "Text stays on this Mac" : "Text is sent over the internet")
        }
        .padding(.vertical, 2)
        .background(isSelected ? Color.accentColor.opacity(0.08) : .clear, in: RoundedRectangle(cornerRadius: 6))
    }

    private var detail: String {
        switch model.statuses[config.id] {
        case nil: "Checking…"
        case .ready(let message): message.isEmpty ? "Ready" : message
        case let status?: status.message
        }
    }
}

struct StatusDot: View {
    let status: BackendStatus?

    var body: some View {
        Circle()
            .fill(color)
            .frame(width: 8, height: 8)
            .help(status?.message ?? "Checking…")
    }

    private var color: Color {
        switch status {
        case .ready?: .green
        case .needsSetup?: .orange
        case .unavailable?: .red
        case nil: .gray.opacity(0.5)
        }
    }
}

struct Chip: View {
    let text: String
    let color: Color

    init(_ text: String, color: Color = .gray) {
        self.text = text
        self.color = color
    }

    var body: some View {
        Text(text)
            .font(.caption2.weight(.medium))
            .lineLimit(1)
            .padding(.horizontal, 5)
            .padding(.vertical, 1)
            .background(color.opacity(0.18), in: Capsule())
    }
}

// MARK: - Detail

private struct AppleTranslateDetail: View {
    let model: AppModel
    @State private var configuration: TranslationSession.Configuration?
    @State private var downloadError: String?

    var body: some View {
        Section {
            LabeledContent("Status", value: model.statuses[BackendConfig.appleTranslate.id]?.message ?? "Checking…")
            if case .needsSetup? = model.statuses[BackendConfig.appleTranslate.id] {
                Button(configuration == nil ? "Download languages…" : "Preparing languages…") {
                    downloadError = nil
                    configuration = AppleTranslate.downloadConfiguration
                }
                .disabled(configuration != nil)
            }
            if let downloadError {
                Text(downloadError).foregroundStyle(.secondary)
            }
        } header: {
            Text("Apple Translate")
        } footer: {
            Text("Translates the whole selection between Simplified Chinese and English on this Mac once the languages are installed.")
        }
        .translationTask(configuration) { session in
            do {
                try await session.prepareTranslation()
            } catch {
                if !Task.isCancelled { downloadError = error.localizedDescription }
            }
            configuration = nil
            await model.refreshStatuses(only: BackendConfig.appleTranslate.id)
        }
        .task { await model.refreshStatuses(only: BackendConfig.appleTranslate.id) }
    }
}

private struct BackendDetail: View {
    @Bindable var model: AppModel
    @Binding var config: BackendConfig
    let onRemove: () -> Void
    @ViewState private var testResult = ""
    @ViewState private var testing = false

    var body: some View {
        Section {
            LabeledContent("Status") {
                HStack {
                    Text(testResult.isEmpty ? (model.statuses[config.id]?.message ?? "Checking…") : testResult)
                        .foregroundStyle(.secondary).lineLimit(3).textSelection(.enabled)
                        .multilineTextAlignment(.trailing)
                        .frame(maxWidth: .infinity, alignment: .trailing)
                    if let fix = model.statuses[config.id]?.fix, shouldShowInlineFix(fix) {
                        Button(model.title(for: fix)) { model.perform(fix) }
                    }
                    Button(testing ? "Testing…" : "Test", action: test)
                        .disabled(testing || !canTest)
                }
            }
            switch config.type {
            case .appleIntelligence, .appleTranslate: EmptyView()
            case .chatGPT: ChatGPTFields(model: model)
            case .anthropic: AnthropicFields(model: model, config: $config)
            case .acp: ACPFields(model: model, config: $config)
            case .openAICompatible: OpenAIFields(model: model, config: $config)
            }
            Picker("Reading corrections", selection: $config.readingModeSetting) {
                Text("Recommended: " + config.defaultReadingMode.displayName).tag(ReadingMode?.none)
                Divider()
                ForEach(ReadingMode.allCases) { mode in Text(mode.displayName).tag(ReadingMode?.some(mode)) }
            }
            .help("Whether this Backend may change the dictionary's pinyin where a character has several readings (多音字).")
            if !config.isBuiltIn {
                Button("Remove \(config.name)", role: .destructive) {
                    model.removeBackend(config)
                    onRemove()
                }
            }
        } header: {
            Text(config.name)
        } footer: {
            Text(footer)
        }
    }

    private func shouldShowInlineFix(_ fix: FixAction) -> Bool {
        if config.type == .chatGPT { return false }
        if case .connectOpenRouter = fix { return false }
        return true
    }

    private var canTest: Bool {
        switch config.type {
        case .appleTranslate:
            return false
        case .appleIntelligence:
            return true
        case .chatGPT:
            return canTestChatGPT
        case .anthropic:
            #if DEBUG
            if model.isPreview { return model.previewConnectedBackendIDs.contains(config.id) }
            #endif
            return !(Keychain.read(config.keychainAccount) ?? "").isEmpty
        case .acp:
            #if DEBUG
            if model.isPreview { return model.previewConnectedBackendIDs.contains(config.id) }
            #endif
            if let acp = config.acp {
                if !acp.command.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return true }
                return model.installedACPPresets[acp.preset] != nil || model.statuses[config.id]?.isReady == true
            }
            return false
        case .openAICompatible:
            if model.openRouterConnectingBackendID == config.id { return false }
            if config.preset?.needsKey == true {
                #if DEBUG
                if model.isPreview { return model.previewConnectedBackendIDs.contains(config.id) }
                #endif
                let credential = model.openAICredential(for: config)
                if credential.isOpenRouterOAuthKey {
                    return OpenRouterAuth.isOfficialOrigin(config.openAI?.baseURL ?? "") && !(credential.apiKey ?? "").isEmpty
                }
                return !(credential.apiKey ?? "").isEmpty
            }
            return true
        }
    }

    private var canTestChatGPT: Bool {
        guard !model.chatGPTConnecting, !model.chatGPTSigningOut,
              let account = model.chatGPTAccounts.first(where: { $0.id == model.settings.chatGPT.accountID }) else { return false }
        return account.isSignedIn && account.hasPlanPermission
    }

    private var footer: String {
        switch config.type {
        case .appleTranslate:
            ""
        case .appleIntelligence:
            "Apple's model on this Mac: nothing to install or sign in to, and text never leaves this Mac. Needs Apple Intelligence turned on in System Settings."
        case .chatGPT:
            "Use an eligible ChatGPT Plus or Pro plan. Text and any images you send go to OpenAI. No terminal setup or API key is needed."
        case .anthropic:
            "Connects directly to Anthropic's Messages API. Text and any images you send go to Anthropic. The API key is stored in your Keychain."
        case .acp:
            "Only use trusted CLIs. Text and images may go to the cloud. Kandong runs each CLI in an empty folder and denies tool and permission requests, but cannot OS-sandbox the CLI."
        case .openAICompatible:
            switch config.preset {
            case .lmStudio?: "Runs fully on this Mac. Install LM Studio and start its server (Developer tab, or `lms server start`), then download the recommended model here. Thinking makes small models slow and can stall them, so Kandong translates with it off."
            case .ollama?: "Runs fully on this Mac. Install Ollama, then `ollama pull` a model."
            case .openRouter?: "A hosted gateway to Claude, Gemini, Qwen, DeepSeek and more. Text and any images you send go to OpenRouter. Sign in with your browser or paste an API key — stored in your Keychain."
            case .openAI?: "A hosted service: text is sent to it. The key is stored in your Keychain."
            default: "Any server speaking OpenAI's chat completions API. A key, if needed, is stored in your Keychain."
            }
        }
    }

    private func test() {
        guard let backend = model.backend(for: config) else { return }
        testing = true
        testResult = ""
        let id = config.id
        Task {
            let started = Date()
            do {
                if config.type == .chatGPT, let id = model.settings.chatGPT.accountID {
                    await model.chatGPTBackendState.clear(accountID: id)
                }
                let reply = try await backend.complete(AIRequest(
                    system: "Translate to English. Reply with the translation only.", user: "你好，世界"
                ))
                testResult = "OK in \(String(format: "%.1f", Date().timeIntervalSince(started)))s: \(Prompts.visibleText(reply))"
            } catch {
                testResult = error.localizedDescription
            }
            await model.refreshStatuses(only: id)
            testing = false
        }
    }
}

private struct ChatGPTFields: View {
    @Bindable var model: AppModel
    @Environment(\.colorScheme) private var colorScheme
    @ViewState private var models: [ChatGPTModel] = []
    @ViewState private var loadingModels = false
    @ViewState private var modelError = ""

    private var account: ChatGPTAccount? {
        model.chatGPTAccounts.first { $0.id == model.settings.chatGPT.accountID }
    }

    private var busy: Bool { model.chatGPTConnecting || model.chatGPTSigningOut }

    private var logo: NSImage? {
        let name = colorScheme == .dark ? "ChatGPTLogo" : "ChatGPTLogoWhite"
        return Bundle.kandongResources.url(forResource: name, withExtension: "png").flatMap { NSImage(contentsOf: $0) }
    }

    var body: some View {
        if !model.chatGPTAccounts.isEmpty {
            Picker("ChatGPT account", selection: Binding(
                get: { model.settings.chatGPT.accountID ?? "" },
                set: { model.selectChatGPTAccount($0) }
            )) {
                if model.settings.chatGPT.accountID == nil { Text("Choose an account").tag("") }
                ForEach(model.chatGPTAccounts) { item in
                    Text(item.label + (item.isSignedIn ? "" : " (signed out)")).tag(item.id)
                }
            }
            .disabled(busy)
        }
        if model.chatGPTConnecting {
            LabeledContent("Sign-in") {
                HStack {
                    ProgressView().controlSize(.small)
                    Text("Continue in your browser…").foregroundStyle(.secondary)
                    Button("Cancel") { model.cancelChatGPTConnection() }
                }
            }
        } else if account?.isSignedIn != true {
            HStack {
                Button {
                    model.connectChatGPT(accountID: model.settings.chatGPT.accountID)
                } label: {
                    HStack(spacing: 8) {
                        if let logo {
                            Image(nsImage: logo).renderingMode(.original)
                                .resizable().frame(width: 21, height: 21)
                                .accessibilityHidden(true)
                        }
                        Text("Continue with ChatGPT").fontWeight(.medium)
                    }
                }
                .buttonStyle(.borderedProminent)
                .tint(colorScheme == .dark ? .white : .black)
                .foregroundStyle(colorScheme == .dark ? .black : .white)
                .controlSize(.large)
                .disabled(busy)
                if account != nil {
                    Button("Add Account") { model.connectChatGPT() }.disabled(busy)
                }
            }
            if account != nil {
                Button("Clear Saved Credentials") { Task { await model.signOutChatGPT() } }.disabled(busy)
            }
        } else {
            LabeledContent("Connection") {
                Text(account?.hasPlanPermission == true ? "Using ChatGPT plan" : "Plan usage not enabled")
                    .foregroundStyle(.secondary)
            }
            HStack {
                Button(account?.hasPlanPermission == true ? "Reconnect" : "Enable ChatGPT plan usage") {
                    model.connectChatGPT(accountID: model.settings.chatGPT.accountID)
                }
                Button("Add Account") { model.connectChatGPT() }
                Button(model.chatGPTSigningOut ? "Signing out…" : "Sign Out", role: .destructive) {
                    Task { await model.signOutChatGPT() }
                }
            }
            .disabled(busy)
        }
        if !model.chatGPTMessage.isEmpty {
            Text(model.chatGPTMessage).foregroundStyle(.secondary).textSelection(.enabled)
        }
        if account?.hasPlanPermission == true && account?.isSignedIn == true {
            Picker("Model", selection: $model.settings.chatGPT.model) {
                Text(loadingModels ? "Loading models…" : "First available model").tag("")
                ForEach(models) { Text($0.displayName).tag($0.id) }
                if !model.settings.chatGPT.model.isEmpty, !models.contains(where: { $0.id == model.settings.chatGPT.model }) {
                    Text(model.settings.chatGPT.model).tag(model.settings.chatGPT.model)
                }
            }
            .disabled(loadingModels || busy)
            if !modelError.isEmpty {
                Text(modelError).font(.caption).foregroundStyle(.secondary)
                Button("Reload Models") { Task { await refreshModels() } }.disabled(loadingModels || busy)
            }
            ThinkingPicker(title: "Thinking when translating", level: $model.settings.chatGPT.reasoning.translate,
                           options: [""] + Reasoning.openAILevels)
            ThinkingPicker(title: "Thinking when explaining", level: $model.settings.chatGPT.reasoning.explain,
                           options: [""] + Reasoning.openAILevels)
            Picker("Reads images", selection: $model.settings.chatGPT.vision) {
                Text("Detect (uses on-device OCR if unknown)").tag(VisionSupport.auto)
                Text("Yes").tag(VisionSupport.yes)
                Text("No, use on-device OCR").tag(VisionSupport.no)
            }
            if model.settings.defaultBackendID != BackendConfig.chatGPT.id {
                Button("Use ChatGPT by default") { model.settings.defaultBackendID = BackendConfig.chatGPT.id }
            }
        }
        HStack {
            Link("Manage usage", destination: ChatGPTBackend.usageURL)
            Button("Check Again") {
                Task { await model.refreshStatuses(only: BackendConfig.chatGPT.id, clearChatGPTFailure: true) }
            }
            .disabled(busy)
        }
            .task(id: model.settings.chatGPT.accountID) {
                await model.loadChatGPTAccounts()
                await refreshModels()
            }
            .onChange(of: model.chatGPTConnecting) {
                if !model.chatGPTConnecting { Task { await refreshModels() } }
            }
    }

    private func refreshModels() async {
        guard !model.isPreview else { return }
        let id = model.settings.chatGPT.accountID
        models = []
        modelError = ""
        guard account?.isSignedIn == true, account?.hasPlanPermission == true else { return }
        loadingModels = true
        defer { loadingModels = false }
        do {
            let backend = ChatGPTBackend(settings: model.settings.chatGPT, session: model.chatGPTSession, state: model.chatGPTBackendState)
            let result = try await backend.models()
            guard id == model.settings.chatGPT.accountID else { return }
            models = result
        } catch {
            guard id == model.settings.chatGPT.accountID else { return }
            modelError = error.localizedDescription
        }
    }
}

private struct AnthropicFields: View {
    @Bindable var model: AppModel
    @Binding var config: BackendConfig
    @ViewState private var apiKey = ""
    @ViewState private var loadedBackendID = ""
    @ViewState private var catalog = AnthropicModelCatalogState()
    @ViewState private var fetchTask: Task<Void, Never>?
    @ViewState private var showAdvanced = false

    private var settings: Binding<AnthropicSettings> {
        Binding(
            get: { config.anthropic ?? AnthropicSettings() },
            set: { config.anthropic = $0 }
        )
    }

    private var hasKey: Bool {
        #if DEBUG
        if model.isPreview { return model.previewConnectedBackendIDs.contains(config.id) }
        #endif
        return !apiKey.isEmpty
    }

    private var displayedModels: [AnthropicModel] {
        #if DEBUG
        if model.isPreview { return model.previewAnthropicModels }
        #endif
        return catalog.models
    }

    private var selectedModel: AnthropicModel? {
        if settings.wrappedValue.model.isEmpty { return displayedModels.first }
        return displayedModels.first { $0.id == settings.wrappedValue.model }
    }

    private var thinkingOptions: [String] {
        selectedModel?.allowedThinkingLevels ?? ([""] + Reasoning.anthropicLevels)
    }

    private var thinkingNote: String? {
        guard let selectedModel, !selectedModel.thinking.canDisableThinking else { return nil }
        let fallback = Reasoning.displayName(selectedModel.resolvedThinkingLevel(for: "off"))
        return "\(selectedModel.displayName) doesn't support turning thinking off; Off uses \(fallback)."
    }

    var body: some View {
        Group {
            TextField("Name", text: $config.name)
            SecureField("API key", text: $apiKey, prompt: Text("sk-ant-…"))
                .onChange(of: apiKey) {
                    guard !model.isPreview, loadedBackendID == config.id else { return }
                    let id = config.id
                    Keychain.write(apiKey, for: config.keychainAccount)
                    startModelRefresh()
                    Task { await model.refreshStatuses(only: id) }
                }
            Picker("Model", selection: settings.model) {
                Text(catalog.isLoading ? "Loading models…" : "First available model").tag("")
                ForEach(displayedModels) { Text($0.displayName).tag($0.id) }
                if !settings.wrappedValue.model.isEmpty,
                   !displayedModels.contains(where: { $0.id == settings.wrappedValue.model }) {
                    Text(settings.wrappedValue.model).tag(settings.wrappedValue.model)
                }
            }
            .disabled(catalog.isLoading || !hasKey)
            if !catalog.error.isEmpty {
                Text(catalog.error).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
            }
            ThinkingPicker(title: "Thinking when translating", level: settings.reasoning.translate,
                           options: thinkingOptions)
            ThinkingPicker(title: "Thinking when explaining", level: settings.reasoning.explain,
                           options: thinkingOptions)
            if let thinkingNote {
                Text(thinkingNote).font(.caption).foregroundStyle(.secondary)
            }
            Picker("Reads images", selection: settings.vision) {
                Text("Detect (uses on-device OCR if unknown)").tag(VisionSupport.auto)
                Text("Yes").tag(VisionSupport.yes)
                Text("No — use on-device OCR").tag(VisionSupport.no)
            }
            DisclosureGroup("Advanced", isExpanded: $showAdvanced) {
                TextField("Server URL", text: settings.baseURL)
                    .onChange(of: settings.wrappedValue.baseURL) {
                        guard !model.isPreview else { return }
                        fetchTask?.cancel()
                        fetchTask = nil
                        catalog.invalidate(clearResults: true)
                    }
                    .onSubmit {
                        guard !model.isPreview else { return }
                        let id = config.id
                        startModelRefresh()
                        Task { await model.refreshStatuses(only: id) }
                    }
            }
            HStack {
                Link("Anthropic Console", destination: AnthropicBackend.consoleKeysURL)
                Spacer()
                Button("Reload Models") { startModelRefresh() }
                    .disabled(catalog.isLoading || !hasKey)
            }
        }
        .task(id: config.id) {
            fetchTask?.cancel()
            fetchTask = nil
            loadedBackendID = ""
            catalog.invalidate(clearResults: true)
            guard !model.isPreview else {
                #if DEBUG
                if model.previewConnectedBackendIDs.contains(config.id) { apiKey = "sk-ant-preview" }
                #endif
                loadedBackendID = config.id
                return
            }
            apiKey = Keychain.read(config.keychainAccount) ?? ""
            loadedBackendID = config.id
            startModelRefresh()
        }
        .onDisappear {
            fetchTask?.cancel()
            fetchTask = nil
            catalog.invalidate()
        }
    }

    private func startModelRefresh() {
        guard !model.isPreview else { return }
        fetchTask?.cancel()
        fetchTask = nil
        let key = AnthropicModelFetchKey(
            backendID: config.id,
            baseURL: settings.wrappedValue.baseURL,
            apiKey: apiKey
        )
        guard let generation = catalog.beginFetch(for: key) else { return }
        let snapshotConfig = config
        fetchTask = Task {
            let result: Result<[AnthropicModel], Error>
            do {
                let backend = AnthropicBackend(config: snapshotConfig, apiKey: key.apiKey)
                let fetched = try await backend.models()
                result = .success(fetched)
            } catch is CancellationError {
                return
            } catch {
                result = .failure(error)
            }
            guard !Task.isCancelled else { return }
            let currentKey = AnthropicModelFetchKey(
                backendID: config.id,
                baseURL: settings.wrappedValue.baseURL,
                apiKey: apiKey
            )
            guard currentKey == key else { return }
            _ = catalog.finish(generation: generation, key: key, result: result)
        }
    }
}

private struct ACPFields: View {
    @Bindable var model: AppModel
    @Binding var config: BackendConfig
    @ViewState private var capabilities = ACPCapabilities()
    @ViewState private var loadingCapabilities = false
    @ViewState private var capabilityError = ""
    @ViewState private var fetchTask: Task<Void, Never>?
    @ViewState private var showAdvanced = false
    @ViewState private var argumentsText = ""
    @ViewState private var loadedBackendID = ""

    private var settings: Binding<ACPSettings> {
        Binding(
            get: { config.acp ?? ACPSettings(preset: .other) },
            set: { config.acp = $0 }
        )
    }

    private var preset: ACPPreset {
        settings.wrappedValue.preset
    }

    private var detectedPath: String? {
        model.installedACPPresets[preset]?.path
    }

    private var defaultModelLabel: String {
        if let currentID = capabilities.currentModelID, !currentID.isEmpty {
            let name = capabilities.models.first(where: { $0.id == currentID })?.name ?? currentID
            return "Agent default (\(name))"
        }
        return "Agent default"
    }

    private var thinkingOptions: [String] {
        var base: [String]
        if !capabilities.thoughtLevels.isEmpty {
            base = [""] + capabilities.thoughtLevels.map(\.id)
        } else {
            base = [""] + ["off", "low", "medium", "high", "xhigh"]
        }
        for saved in [settings.wrappedValue.reasoning.translate, settings.wrappedValue.reasoning.explain]
            where !saved.isEmpty && !base.contains(saved) {
            base.append(saved)
        }
        return base
    }

    var body: some View {
        Group {
            TextField("Name", text: $config.name)
            if preset == .other {
                TextField("Command", text: settings.command, prompt: Text("e.g. claude-agent-acp or /path/to/agent"))
                    .onSubmit { refreshAll() }
                TextField("Arguments", text: $argumentsText, prompt: Text("e.g. acp --stdio"))
                    .onChange(of: argumentsText) {
                        guard loadedBackendID == config.id else { return }
                        settings.wrappedValue.arguments = ACPSettings.parseArguments(argumentsText)
                    }
                    .onSubmit { refreshAll() }
            }
            Picker("Model", selection: settings.model) {
                Text(loadingCapabilities ? "Loading models…" : defaultModelLabel).tag("")
                ForEach(capabilities.models) { Text($0.name).tag($0.id) }
                if !settings.wrappedValue.model.isEmpty,
                   !capabilities.models.contains(where: { $0.id == settings.wrappedValue.model }) {
                    Text(settings.wrappedValue.model).tag(settings.wrappedValue.model)
                }
            }
            .disabled(loadingCapabilities)
            if !capabilityError.isEmpty {
                Text(capabilityError).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
            }
            ThinkingPicker(title: "Thinking when translating", level: settings.reasoning.translate,
                           options: thinkingOptions)
            ThinkingPicker(title: "Thinking when explaining", level: settings.reasoning.explain,
                           options: thinkingOptions)
            Picker("Reads images", selection: settings.vision) {
                Text("Detect (uses on-device OCR if unknown)").tag(VisionSupport.auto)
                Text("Yes").tag(VisionSupport.yes)
                Text("No — use on-device OCR").tag(VisionSupport.no)
            }
            if preset != .other {
                DisclosureGroup("Advanced", isExpanded: $showAdvanced) {
                    TextField("Executable path", text: settings.command,
                              prompt: Text(detectedPath ?? preset.executableNames.first ?? ""))
                        .onSubmit { refreshAll() }
                    if let detectedPath, settings.wrappedValue.command.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        Text("Detected: \(detectedPath)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }
                }
            }
            HStack {
                if let url = preset.installURL {
                    Link("\(preset.displayName) CLI", destination: url)
                }
                Spacer()
                Button("Reload Models") { refreshAll() }
                    .disabled(loadingCapabilities)
            }
        }
        .task(id: config.id) {
            fetchTask?.cancel()
            fetchTask = nil
            loadedBackendID = ""
            argumentsText = ACPSettings.formatArguments(settings.wrappedValue.arguments)
            loadedBackendID = config.id
            capabilities = ACPCapabilities()
            capabilityError = ""
            guard !model.isPreview else { return }
            startCapabilitiesRefresh()
        }
        .onDisappear {
            fetchTask?.cancel()
            fetchTask = nil
        }
    }

    private func refreshAll() {
        guard !model.isPreview else { return }
        startCapabilitiesRefresh(refresh: true)
    }

    private func startCapabilitiesRefresh(refresh: Bool = false) {
        guard !model.isPreview else { return }
        fetchTask?.cancel()
        let snapshot = config
        loadingCapabilities = true
        capabilityError = ""
        fetchTask = Task {
            defer { if !Task.isCancelled { loadingCapabilities = false } }
            if refresh {
                await model.refreshStatuses(only: snapshot.id, refreshACP: true)
                guard !Task.isCancelled, snapshot.id == config.id else { return }
                if let status = model.statuses[snapshot.id], !status.isReady {
                    capabilities = ACPCapabilities()
                    capabilityError = status.message
                    return
                }
            }
            do {
                let caps = try await ACPBackend(config: snapshot).capabilities()
                guard !Task.isCancelled, snapshot.id == config.id else { return }
                capabilities = caps
                capabilityError = ""
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled, snapshot.id == config.id else { return }
                capabilities = ACPCapabilities()
                capabilityError = error.localizedDescription
            }
        }
    }
}

private struct OpenAIFields: View {
    @Bindable var model: AppModel
    @Binding var config: BackendConfig
    @ViewState private var lmModels: [LMStudioModel] = []
    @ViewState private var reachable = false
    @ViewState private var apiKey = ""
    @ViewState private var hasOAuthKey = false
    @ViewState private var showAdvanced = false

    private var settings: Binding<OpenAISettings> {
        Binding(
            get: { config.openAI ?? OpenAISettings(baseURL: (config.preset ?? .other).baseURL) },
            set: { config.openAI = $0 }
        )
    }

    private var isOpenRouter: Bool {
        config.preset == .openRouter && OpenRouterAuth.isOfficialOrigin(settings.wrappedValue.baseURL)
    }

    private var isOpenRouterConnecting: Bool {
        model.openRouterConnectingBackendID == config.id
    }

    private var isOpenRouterConnected: Bool {
        #if DEBUG
        if model.isPreview { return model.previewConnectedBackendIDs.contains(config.id) }
        #endif
        return hasOAuthKey || !apiKey.isEmpty
    }

    var body: some View {
        Group {
            TextField("Name", text: $config.name)
            if isOpenRouter {
                openRouterControls
            } else {
                TextField("Server URL", text: settings.baseURL)
                    .onSubmit { Task { await refresh() } }
                if config.preset == .openRouter && hasOAuthKey {
                    HStack {
                        Text("Browser sign-in keys only work with https://openrouter.ai.")
                            .font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        Button("Restore Official URL") {
                            settings.wrappedValue.baseURL = OpenAIPreset.openRouter.baseURL
                            Task { await refresh() }
                        }
                    }
                }
            }
            if config.preset != .lmStudio && config.preset != .ollama && !(isOpenRouter && isOpenRouterConnected) {
                SecureField(
                    config.preset?.needsKey == true ? "API key" : "API key (optional)",
                    text: $apiKey,
                    prompt: isOpenRouter ? Text("Or paste an OpenRouter key") : Text("")
                )
                .onChange(of: apiKey) {
                    guard !model.isPreview else { return }
                    let id = config.id
                    Keychain.write(apiKey, for: config.keychainAccount)
                    Task { await model.refreshStatuses(only: id) }
                }
            }
            if config.isLMStudio {
                RecommendedModelRow(model: model, config: config, downloaded: lmModels.map(\.id), reachable: reachable,
                                    inUse: settings.wrappedValue.model.isEmpty ? lmModels.first?.id : settings.wrappedValue.model)
            }
            if config.isLMStudio && !lmModels.isEmpty {
                Picker("Model", selection: settings.model) {
                    Text("First loaded model").tag("")
                    ForEach(lmModels) { item in
                        Text(item.id + (item.canReadImages ? " · vision" : "") + (item.isLoaded ? " · loaded" : "")).tag(item.id)
                    }
                    if !settings.wrappedValue.model.isEmpty, !lmModels.contains(where: { $0.id == settings.wrappedValue.model }) {
                        Text(settings.wrappedValue.model).tag(settings.wrappedValue.model)
                    }
                }
            } else {
                TextField(
                    "Model",
                    text: settings.model,
                    prompt: Text(isOpenRouter ? "e.g. anthropic/claude-sonnet-4.5" : "First model the server lists")
                )
            }
            ThinkingPicker(title: "Thinking when translating", level: $config.reasoning.translate, options: thinkingOptions)
            ThinkingPicker(title: "Thinking when explaining", level: $config.reasoning.explain, options: thinkingOptions)
            if let thinkingNote {
                Text(thinkingNote).font(.caption).foregroundStyle(.secondary)
            }
            Picker("Reads images", selection: settings.vision) {
                Text(config.isLMStudio || isOpenRouter ? "Detect (vision models)" : "Auto (no)").tag(VisionSupport.auto)
                Text("Yes").tag(VisionSupport.yes)
                Text("No — use on-device OCR").tag(VisionSupport.no)
            }
            if isOpenRouter {
                DisclosureGroup("Advanced", isExpanded: $showAdvanced) {
                    if isOpenRouterConnected && !hasOAuthKey {
                        SecureField("API key", text: $apiKey)
                            .onChange(of: apiKey) {
                                guard !model.isPreview else { return }
                                let id = config.id
                                Keychain.write(apiKey, for: config.keychainAccount)
                                Task { await model.refreshStatuses(only: id) }
                            }
                    }
                    TextField("Server URL", text: settings.baseURL)
                        .onSubmit { Task { await refresh() } }
                }
            }
        }
        .task {
            guard !model.isPreview else {
                #if DEBUG
                if isOpenRouter, model.previewConnectedBackendIDs.contains(config.id) { hasOAuthKey = true }
                #endif
                return
            }
            reloadKeys()
            await refresh()
        }
        .onChange(of: model.openRouterKeyVersion[config.id]) {
            guard !model.isPreview else { return }
            reloadKeys()
        }
        // A finished download adds a model to LM Studio's list.
        .onChange(of: model.modelDownloads[config.id]?.isActive == true) { Task { await refresh() } }
    }

    private func reloadKeys() {
        apiKey = Keychain.read(config.keychainAccount) ?? ""
        hasOAuthKey = config.preset == .openRouter && !(Keychain.read(config.openRouterOAuthKeychainAccount) ?? "").isEmpty
    }

    @ViewBuilder private var openRouterControls: some View {
        let busy = model.openRouterConnectingBackendID != nil
        if isOpenRouterConnecting {
            LabeledContent("Sign-in") {
                HStack {
                    ProgressView().controlSize(.small)
                    Text("Continue in your browser…").foregroundStyle(.secondary)
                    Button("Cancel") { model.cancelOpenRouterConnection() }
                }
            }
        } else if !isOpenRouterConnected {
            HStack {
                Button {
                    model.connectOpenRouter(backendID: config.id)
                } label: {
                    Label("Sign in with OpenRouter", systemImage: "safari")
                        .fontWeight(.medium)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .disabled(busy)
                Spacer()
                Link("Manage keys", destination: OpenRouterAuth.keysURL)
            }
        } else {
            LabeledContent("Connection") {
                Text("Connected to OpenRouter").foregroundStyle(.secondary)
            }
            HStack {
                Button("Reconnect") { model.connectOpenRouter(backendID: config.id) }
                Button("Sign Out", role: .destructive) { model.disconnectOpenRouter(backendID: config.id) }
                Spacer()
                Link("Manage keys", destination: OpenRouterAuth.keysURL)
            }
            .disabled(busy)
        }
        if let message = model.openRouterMessages[config.id], !message.isEmpty {
            Text(message).foregroundStyle(.secondary).textSelection(.enabled)
        }
    }

    /// The levels the chosen LM Studio model offers; any server's otherwise. nil when it can't think.
    private var thinkingOptions: [String]? {
        guard config.isLMStudio else { return [""] + Reasoning.openAILevels }
        let chosen = settings.wrappedValue.model.isEmpty ? lmModels.first : lmModels.first { $0.id == settings.wrappedValue.model }
        // Unknown (server down, or LM Studio before 0.4 doesn't say): offer every level.
        guard let chosen, let allowed = chosen.reasoningOptions else { return Reasoning.levels.filter { $0 != "on" } }
        return allowed.isEmpty ? nil : allowed
    }

    /// Says why the menu is short when the model can only switch thinking on or off.
    private var thinkingNote: String? {
        guard let options = thinkingOptions, Set(options) == ["off", "on"] else { return nil }
        let chosen = settings.wrappedValue.model.isEmpty ? lmModels.first?.id : settings.wrappedValue.model
        return "\(chosen ?? "This model") can only turn thinking on or off; it has no levels in between. Thinking makes it much slower."
    }

    private func refresh() async {
        let id = config.id, baseURL = settings.wrappedValue.baseURL, isLMStudio = config.isLMStudio
        if isLMStudio {
            let models = try? await LMStudio.models(baseURL: baseURL)
            lmModels = models ?? []
            reachable = models != nil
        }
        await model.refreshStatuses(only: id)
    }
}

/// How much a model thinks for one task. A model that can't think shows that instead of a menu; a level
/// the model doesn't offer is used as the nearest one below it.
private struct ThinkingPicker: View {
    let title: String
    @Binding var level: String
    /// nil when the model can't think.
    let options: [String]?

    var body: some View {
        if let options {
            let shown = options.contains(level) ? options : options + [level]
            Picker(title, selection: $level) {
                ForEach(shown, id: \.self) { option in
                    Text(Reasoning.displayName(option) + (options.contains(option) ? "" : " (uses \(Reasoning.displayName(Reasoning.resolve(option, allowed: options))))"))
                        .tag(option)
                }
            }
        } else {
            LabeledContent(title) { Text("This model doesn't think").foregroundStyle(.secondary) }
        }
    }
}

/// The model Kandong recommends for this Mac, with a button to download it into LM Studio.
private struct RecommendedModelRow: View {
    let model: AppModel
    let config: BackendConfig
    /// Models LM Studio already has.
    let downloaded: [String]
    let reachable: Bool
    /// The model the Backend answers with: the chosen one, or the first LM Studio has loaded.
    let inUse: String?

    var body: some View {
        let catalog = model.modelCatalog
        let memoryGB = Int((Double(ProcessInfo.processInfo.physicalMemory) / 1_073_741_824).rounded())
        let wanted = catalog.recommendation(memoryBytes: ProcessInfo.processInfo.physicalMemory, freeDiskBytes: nil)
        LabeledContent {
            // A download under way, or a model already here, needs no more disk.
            if let active = model.modelDownloads[config.id]?.modelID, let entry = catalog.models.first(where: { $0.id == active }) {
                content(for: entry)
            } else if let wanted, downloaded.contains(wanted.id) || inUse == wanted.id {
                content(for: wanted)
            } else if let recommended = catalog.recommendationForThisMac() {
                content(for: recommended)
            } else if let wanted {
                Text("Free up about \(Int(wanted.downloadGB.rounded(.up)) + 2) GB of disk to download \(wanted.name).")
                    .foregroundStyle(.secondary)
            } else {
                Text("Local models need 16 GB of memory to run well. Apple Intelligence is the better choice on this Mac.")
                    .foregroundStyle(.secondary)
            }
        } label: {
            Text("Recommended for this Mac")
            Text("\(memoryGB) GB memory")
        }
        .task { await model.loadModelCatalog() }
    }

    @ViewBuilder private func content(for recommended: RecommendedModel) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                VStack(alignment: .leading, spacing: 1) {
                    Text(recommended.name).foregroundStyle(.primary)
                    Text("About \(String(format: "%.1f", recommended.downloadGB)) GB · \(recommended.note)")
                        .font(.caption).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer()
                action(for: recommended)
            }
            switch model.modelDownloads[config.id] {
            case .downloading(let id, let fraction, let detail)? where id == recommended.id:
                ProgressView(value: fraction) { EmptyView() } currentValueLabel: { Text(detail).font(.caption) }
            case .loading(let id)? where id == recommended.id:
                ProgressRowLabel(text: "Loading it into memory…")
            case .failed(let id, let message)? where id == recommended.id:
                Text(message).font(.caption).foregroundStyle(.orange).textSelection(.enabled)
            default:
                EmptyView()
            }
        }
    }

    @ViewBuilder private func action(for recommended: RecommendedModel) -> some View {
        if case .downloading? = model.modelDownloads[config.id] {
            Button("Stop Watching") { model.stopWatchingDownload(for: config.id) }
                .help("Kandong stops following it; LM Studio carries on unless you stop it there.")
        } else if model.modelDownloads[config.id]?.isActive == true {
            EmptyView()
        } else if inUse == recommended.id {
            Label("In use", systemImage: "checkmark.circle.fill").foregroundStyle(.green).labelStyle(.titleAndIcon)
        } else if downloaded.contains(recommended.id) {
            Button("Use It") { model.useModel(recommended.id, for: config.id) }
        } else {
            Button(model.modelDownloads[config.id] == nil ? "Download" : "Try Again") { model.download(recommended, into: config.id) }
                .disabled(!reachable)
                .help(reachable ? "Downloads it in LM Studio" : "Start LM Studio's server first")
        }
    }
}

private struct ProgressRowLabel: View {
    let text: String

    var body: some View {
        HStack(spacing: 6) {
            ProgressView().controlSize(.small)
            Text(text).font(.caption).foregroundStyle(.secondary)
        }
    }
}
