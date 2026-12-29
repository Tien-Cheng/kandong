import AppKit
import Observation
import OSLog
import KandongKit

let lookupLog = Logger(subsystem: "com.tiencheng.kandong", category: "lookup")

/// App-wide state and the Lookup flow.
@MainActor
@Observable
final class AppModel {

    var settings: AppSettings {
        didSet {
            guard settings != oldValue else { return }
            // e.g. a Local backend whose URL now points off this Mac stops being the Local one.
            let normalized = settings.normalized()
            if normalized != settings { settings = normalized }
            saveSettings()
            applySettings(previous: oldValue)
            stopStaleDownloads(previous: oldValue)
            stopStaleACPProcesses(previous: oldValue)
        }
    }

    private(set) var workspace: Workspace
    /// Bumped whenever Workspace files change, so views re-read them.
    private(set) var workspaceRevision = 0
    private(set) var engine: LookupEngine?
    private(set) var dictionaryError: String?
    /// The Workspace's add-on dictionaries, as last loaded.
    private(set) var addOns: [AddOnDictionary] = []
    /// A technical-terms download under way, or why the last one failed.
    private(set) var addOnStatus: AddOnStatus?
    let history: HistoryStore
    let loginItem: LoginItem
    var session: LookupSession?
    /// Last known readiness of each Backend, by id.
    private(set) var statuses: [String: BackendStatus] = [:]
    /// Bumped per Backend on each check, so a slow old check can't overwrite a newer result.
    @ObservationIgnored private var statusChecks: [String: Int] = [:]
    private(set) var chatGPTAccounts: [ChatGPTAccount] = []
    private(set) var chatGPTConnecting = false
    private(set) var chatGPTSigningOut = false
    private(set) var chatGPTMessage = ""
    var chatGPTWelcomeAccountID: String?
    @ObservationIgnored private var chatGPTAuthorization: Task<Void, Never>?
    @ObservationIgnored let chatGPTBackendState = ChatGPTBackendState()
    @ObservationIgnored lazy var chatGPTSession: ChatGPTSession = {
        let store: any ChatGPTCredentialStore = isPreview ? PreviewChatGPTCredentialStore() : MacChatGPTCredentialStore()
        return ChatGPTSession(store: store)
    }()
    private(set) var openRouterSignIn = OpenRouterSignInState()
    var openRouterConnectingBackendID: String? { openRouterSignIn.connectingBackendID }
    var openRouterMessages: [String: String] { openRouterSignIn.messages }
    var openRouterKeyVersion: [String: Int] { openRouterSignIn.keyVersion }
    @ObservationIgnored private var openRouterAuthorization: Task<Void, Never>?
    @ObservationIgnored private lazy var openRouterAuth = OpenRouterAuth()
    /// The models Kandong recommends for LM Studio; the bundled list until the latest is fetched.
    private(set) var modelCatalog = LocalModelCatalog.bundled
    @ObservationIgnored private var catalogLoaded = false
    /// A recommended model being downloaded into an LM Studio Backend, by Backend id.
    private(set) var modelDownloads: [String: ModelDownload] = [:]
    @ObservationIgnored private var downloadTasks: [String: Task<Void, Never>] = [:]
    /// Curated ACP CLIs detected on disk (binary scan only; never spawns them).
    private(set) var installedACPPresets: [ACPPreset: URL] = [:]
    @ObservationIgnored private var acpDiscoveryTask: Task<Void, Never>?

    @ObservationIgnored private var analyzerTask: Task<(OfflineAnalyzer, [AddOnDictionary])?, Never>?
    /// Bumped on each dictionary load, so an older load finishing late is ignored.
    @ObservationIgnored private var dictionaryGeneration = 0
    /// The add-on files the dictionary was loaded from, to notice changes made outside Kandong.
    @ObservationIgnored private var loadedAddOnSignature = ""
    @ObservationIgnored private var hotkeys: HotkeyCenter?
    @ObservationIgnored private var tapMonitor: ModifierTapMonitor?
    /// A model for rendering previews: no shortcuts, no saved settings, History in memory.
    @ObservationIgnored let isPreview: Bool
    @ObservationIgnored lazy var panel = ResultPanelController(model: self)

    init() {
        isPreview = false
        loginItem = LoginItem()
        let stored = UserDefaults.standard.data(forKey: "settings").flatMap { try? JSONDecoder().decode(AppSettings.self, from: $0) }
        settings = stored ?? AppSettings()
        workspace = Workspace(path: (stored ?? AppSettings()).workspacePath)
        history = (try? HistoryStore(url: HistoryStore.defaultURL)) ?? (try! HistoryStore.inMemory())

        Self.moveLegacyKeychainAccounts()
        hotkeys = HotkeyCenter { [weak self] action, local in self?.perform(action, local: local) }
        tapMonitor = ModifierTapMonitor { [weak self] local in self?.perform(.lookupSelection, local: local) }
        applySettings(previous: nil)
        history.answerRetentionDays = settings.historyRetentionDays
        history.prune(olderThanDays: settings.historyRetentionDays)
        loadDictionary()
    }

    /// A model that touches nothing outside itself, for rendering previews: `settings` as given, an
    /// empty Workspace in `workspacePath`, History in memory, no shortcuts.
    init(previewSettings: AppSettings, workspacePath: String, loginItem: LoginItem? = nil, loadsDictionary: Bool = true) {
        isPreview = true
        self.loginItem = loginItem ?? LoginItem(preview: .off)
        var settings = previewSettings
        settings.workspacePath = workspacePath
        self.settings = settings
        workspace = Workspace(path: workspacePath)
        history = try! HistoryStore.inMemory()
        try? workspace.ensureExists()
        if loadsDictionary { loadDictionary() }
    }

    // MARK: Settings

    private func saveSettings() {
        guard !isPreview else { return }
        if let data = try? JSONEncoder().encode(settings) { UserDefaults.standard.set(data, forKey: "settings") }
    }

    private func applySettings(previous: AppSettings?) {
        if previous?.hotkeys != settings.hotkeys || previous == nil { hotkeys?.register(settings.hotkeys) }
        tapMonitor?.key = settings.tapKey
        // History itself is pruned at the next launch, as before.
        if let previous, previous.historyRetentionDays != settings.historyRetentionDays { history.answerRetentionDays = settings.historyRetentionDays }
        if previous == nil || previous?.workspacePath != settings.workspacePath { openWorkspace() }
    }

    /// Lets the shortcut recorder capture keys that are currently registered.
    func suspendHotkeys(_ suspended: Bool) {
        suspended ? hotkeys?.unregisterAll() : hotkeys?.register(settings.hotkeys)
    }

    private func openWorkspace() {
        workspace.stopWatching()
        workspace = Workspace(path: settings.workspacePath)
        try? workspace.ensureExists()
        if let engine { self.engine = LookupEngine(analyzer: engine.analyzer, workspace: workspace) }
        // Another Workspace may have other add-on dictionaries (not at launch: init loads them next).
        if analyzerTask != nil { loadDictionary() }
        workspace.watch { [weak self] in
            MainActor.assumeIsolated { self?.workspaceRevision += 1 }
        }
        workspaceRevision += 1
    }

    func workspaceDidChange() {
        workspaceRevision += 1
    }

    // MARK: Opening at login

    /// Whether the panel asks, once, about opening at login. Never alongside the question about My
    /// level: it waits for a Lookup started after that was answered.
    func asksAboutOpenAtLogin(in session: LookupSession) -> Bool {
        session.mayAskOpenAtLogin && !settings.hasAnsweredOpenAtLogin && loginItem.state == .off
    }

    /// The toggle in Settings, which also answers the panel's question.
    func setOpenAtLogin(_ enabled: Bool) {
        loginItem.setEnabled(enabled)
        settings.hasAnsweredOpenAtLogin = true
    }

    /// The panel's question. It stays, with the reason, if macOS refuses.
    func answerOpenAtLogin(_ enabled: Bool) {
        if enabled {
            loginItem.setEnabled(true)
            if loginItem.state == .blocked { loginItem.openSystemSettings() }
            guard loginItem.state != .off else { return }
        }
        settings.hasAnsweredOpenAtLogin = true
    }

    // MARK: Dictionary

    static var dataDirectory: URL {
        if let resources = Bundle.main.resourceURL,
           FileManager.default.fileExists(atPath: resources.appendingPathComponent("cedict_ts.u8").path) {
            return resources
        }
        // Running from `swift run`: use the repo's Data folder.
        return URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Data")
    }

    /// Loads CC-CEDICT and the Workspace's add-on dictionaries; called again when the add-ons or the
    /// Workspace change. Lookups keep the old dictionary until the new one is ready.
    private func loadDictionary() {
        dictionaryGeneration += 1
        let generation = dictionaryGeneration
        let directory = Self.dataDirectory
        let addOnFolder = workspace.dictionariesURL
        loadedAddOnSignature = AddOnDictionary.signature(of: addOnFolder)
        let task = Task.detached(priority: .userInitiated) { () -> (OfflineAnalyzer, [AddOnDictionary])? in
            let addOns = AddOnDictionary.all(in: addOnFolder)
            guard let dict = try? CEDict(contentsOf: directory.appendingPathComponent("cedict_ts.u8"), addOns: addOns) else { return nil }
            let hsk = (try? HSKTable(contentsOf: directory.appendingPathComponent("hsk.tsv"))) ?? HSKTable()
            // The list in Settings doesn't need each file's text.
            return (OfflineAnalyzer(dictionary: dict, hsk: hsk), addOns.map { var addOn = $0; addOn.text = ""; return addOn })
        }
        analyzerTask = task
        Task {
            let result = await task.value
            guard generation == dictionaryGeneration else { return }
            if let (analyzer, addOns) = result {
                engine = LookupEngine(analyzer: analyzer, workspace: workspace)
                self.addOns = addOns
            } else {
                dictionaryError = "Dictionary data missing in \(directory.path). Run scripts/fetch-data.sh and rebuild."
            }
        }
    }

    /// Reloads the dictionary if add-on files were added, changed or removed outside Kandong.
    func reloadDictionariesIfChanged() {
        guard analyzerTask != nil, AddOnDictionary.signature(of: workspace.dictionariesURL) != loadedAddOnSignature else { return }
        loadDictionary()
    }

    // MARK: Add-on dictionaries

    /// Downloads (or updates) the technical-terms glossary into the Workspace.
    func downloadTechnicalTerms() {
        guard addOnStatus != .working else { return }
        addOnStatus = .working
        let folder = workspace.dictionariesURL
        Task {
            do {
                _ = try await ETOGlossary.download(into: folder)
                // Only if the Workspace is still the one it was downloaded into.
                guard folder == workspace.dictionariesURL else { addOnStatus = nil; return }
                addOnStatus = nil
                loadDictionary()
            } catch {
                addOnStatus = folder == workspace.dictionariesURL ? .failed(error.localizedDescription) : nil
            }
        }
    }

    func removeAddOn(_ addOn: AddOnDictionary) {
        do {
            try FileManager.default.removeItem(at: addOn.url)
            if case .failed? = addOnStatus { addOnStatus = nil }
        } catch {
            addOnStatus = .failed("Couldn't remove \(addOn.name): \(error.localizedDescription)")
        }
        loadDictionary()
    }

    enum AddOnStatus: Equatable { case working, failed(String) }

    func readyEngine() async -> LookupEngine? {
        reloadDictionariesIfChanged()
        if let engine { return engine }
        // The first load; a newer one may start while waiting, so wait for the latest.
        while true {
            let generation = dictionaryGeneration
            guard let (analyzer, _) = await analyzerTask?.value else { return nil }
            guard generation == dictionaryGeneration else { continue }
            if engine == nil { engine = LookupEngine(analyzer: analyzer, workspace: workspace) }
            return engine
        }
    }

    // MARK: Backends

    func backend(for config: BackendConfig) -> AIBackend? {
        switch config.type {
        case .appleIntelligence: return AppleIntelligenceBackend(readingMode: config.readingMode)
        case .appleTranslate: return nil
        case .chatGPT: return ChatGPTBackend(settings: settings.chatGPT, session: chatGPTSession,
                                             readingMode: config.readingMode, state: chatGPTBackendState)
        case .anthropic: return AnthropicBackend(config: config, apiKey: Keychain.read(config.keychainAccount))
        case .acp: return ACPBackend(config: config)
        case .openAICompatible:
            let credential = openAICredential(for: config)
            return OpenAICompatibleBackend(
                config: config,
                apiKey: credential.apiKey,
                isOpenRouterOAuthKey: credential.isOpenRouterOAuthKey
            )
        }
    }

    /// The Backend for one Lookup or Explanation, which reuses what it answered before.
    private func reusingBackend(for config: BackendConfig, session: LookupSession, regeneration: Regeneration? = nil) -> ReusingBackend? {
        guard let backend = backend(for: config) else { return nil }
        return ReusingBackend(backend, store: history, lookupText: session.sourceText, lookupID: session.historyID, regeneration: regeneration)
    }

    func openAICredential(for config: BackendConfig) -> (apiKey: String?, isOpenRouterOAuthKey: Bool) {
        let manualKey = Keychain.read(config.keychainAccount)
        guard config.preset == .openRouter,
              let oauthKey = Keychain.read(config.openRouterOAuthKeychainAccount), !oauthKey.isEmpty else {
            return (manualKey, false)
        }
        // On a custom (non-official) URL, an explicit manual key takes precedence; otherwise return the OAuth key
        // marked as origin-bound so OpenAICompatibleBackend withholds it and explains why.
        if !OpenRouterAuth.isOfficialOrigin(config.openAI?.baseURL ?? ""),
           let manualKey, !manualKey.isEmpty {
            return (manualKey, false)
        }
        return (oauthKey, true)
    }

    // MARK: ChatGPT accounts

    func loadChatGPTAccounts() async {
        guard !isPreview else { return }
        do {
            chatGPTAccounts = try await chatGPTSession.accounts()
        } catch {
            chatGPTMessage = error.localizedDescription
        }
    }

    /// Keeps the current account active until OAuth and identity validation both succeed.
    func connectChatGPT(accountID: String? = nil) {
        guard !isPreview, !chatGPTConnecting, !chatGPTSigningOut else { return }
        chatGPTConnecting = true
        chatGPTMessage = ""
        chatGPTAuthorization = Task {
            defer { chatGPTConnecting = false; chatGPTAuthorization = nil }
            do {
                let account = try await chatGPTSession.authorize(accountID: accountID) { url in
                    let opened = await MainActor.run { NSWorkspace.shared.open(url) }
                    guard opened else { throw ChatGPTError.unavailable("Couldn't open your browser. Try Continue with ChatGPT again.") }
                }
                try Task.checkCancellation()
                selectChatGPTAccount(account.id)
                await chatGPTBackendState.clear(accountID: account.id)
                await loadChatGPTAccounts()
                if account.hasPlanPermission && !settings.chatGPT.welcomedAccountIDs.contains(account.id) {
                    chatGPTWelcomeAccountID = account.id
                } else if !account.hasPlanPermission {
                    chatGPTMessage = "Signed in. Enable ChatGPT plan usage to translate with this account."
                }
                await refreshStatuses(only: BackendConfig.chatGPT.id)
            } catch is CancellationError {
                chatGPTMessage = "Sign-in cancelled."
            } catch {
                chatGPTMessage = error.localizedDescription
            }
        }
    }

    func cancelChatGPTConnection() {
        chatGPTAuthorization?.cancel()
    }

    func selectChatGPTAccount(_ id: String) {
        guard settings.chatGPT.accountID != id else { return }
        settings.chatGPT.accountID = id
        settings.chatGPT.model = ""
        chatGPTMessage = ""
        Task { await refreshStatuses(only: BackendConfig.chatGPT.id) }
    }

    func signOutChatGPT() async {
        guard let id = settings.chatGPT.accountID, !chatGPTConnecting, !chatGPTSigningOut else { return }
        chatGPTSigningOut = true
        defer { chatGPTSigningOut = false }
        chatGPTMessage = ""
        do { try await chatGPTSession.signOut(accountID: id) }
        catch { chatGPTMessage = error.localizedDescription }
        await chatGPTBackendState.clear(accountID: id)
        await loadChatGPTAccounts()
        await refreshStatuses(only: BackendConfig.chatGPT.id)
    }

    func acknowledgeChatGPTWelcome(useByDefault: Bool) {
        if let id = chatGPTWelcomeAccountID, !settings.chatGPT.welcomedAccountIDs.contains(id) {
            settings.chatGPT.welcomedAccountIDs.append(id)
        }
        if useByDefault { settings.defaultBackendID = BackendConfig.chatGPT.id }
        chatGPTWelcomeAccountID = nil
    }

    #if DEBUG
    private(set) var previewConnectedBackendIDs: Set<String> = []
    private(set) var previewAnthropicModels: [AnthropicModel] = []

    func prepareChatGPTPreview(accounts: [ChatGPTAccount], status: BackendStatus, connecting: Bool = false) {
        guard isPreview else { return }
        chatGPTAccounts = accounts
        statuses[BackendConfig.chatGPT.id] = status
        chatGPTConnecting = connecting
    }

    func prepareProviderPreview(
        statuses: [String: BackendStatus],
        connectedIDs: Set<String> = [],
        openRouterConnectingID: String? = nil,
        openRouterMessages: [String: String] = [:],
        anthropicModels: [AnthropicModel] = []
    ) {
        guard isPreview else { return }
        self.statuses = statuses
        self.previewConnectedBackendIDs = connectedIDs
        self.openRouterSignIn = OpenRouterSignInState()
        if let openRouterConnectingID { _ = self.openRouterSignIn.begin(backendID: openRouterConnectingID) }
        for (id, message) in openRouterMessages { self.openRouterSignIn.setMessage(message, for: id) }
        self.previewAnthropicModels = anthropicModels
    }
    #endif

    // MARK: OpenRouter OAuth PKCE

    func connectOpenRouter(backendID: String) {
        guard !isPreview,
              let config = settings.backend(id: backendID),
              config.type == .openAICompatible, config.preset == .openRouter else { return }
        guard OpenRouterAuth.isOfficialOrigin(config.openAI?.baseURL ?? "") else {
            openRouterSignIn.setMessage(OpenRouterAuthError.untrustedOrigin.localizedDescription, for: backendID)
            return
        }
        guard let attemptID = openRouterSignIn.begin(backendID: backendID) else { return }
        openRouterAuthorization = Task {
            defer {
                if openRouterSignIn.activeAttemptID == attemptID {
                    openRouterAuthorization = nil
                }
            }
            do {
                try await openRouterAuth.authorizeAndSave(
                    attemptID: attemptID,
                    currentBaseURL: {
                        await MainActor.run {
                            guard self.openRouterSignIn.canCommit(attemptID: attemptID, backendID: backendID, isCancelled: Task.isCancelled),
                                  let current = self.settings.backend(id: backendID),
                                  current.type == .openAICompatible, current.preset == .openRouter else { return nil }
                            return current.openAI?.baseURL
                        }
                    },
                    saveKey: { key in
                        try await MainActor.run {
                            guard self.openRouterSignIn.canCommit(attemptID: attemptID, backendID: backendID, isCancelled: Task.isCancelled) else {
                                throw OpenRouterAuthError.cancelled
                            }
                            guard let current = self.settings.backend(id: backendID),
                                  current.type == .openAICompatible, current.preset == .openRouter,
                                  OpenRouterAuth.isOfficialOrigin(current.openAI?.baseURL ?? "") else {
                                throw OpenRouterAuthError.untrustedOrigin
                            }
                            guard Keychain.write(key, for: current.openRouterOAuthKeychainAccount) else {
                                throw OpenRouterAuthError.unavailable("Couldn't save the OpenRouter key in your login Keychain. Unlock it and try again.")
                            }
                            // Durable credential write and successful state transition occur in one uninterrupted MainActor turn.
                            _ = self.openRouterSignIn.succeed(attemptID: attemptID, backendID: backendID)
                            self.openRouterAuthorization = nil
                        }
                    },
                    openBrowser: { url in
                        try await MainActor.run {
                            guard self.openRouterSignIn.canCommit(attemptID: attemptID, backendID: backendID, isCancelled: Task.isCancelled) else {
                                throw OpenRouterAuthError.cancelled
                            }
                            guard NSWorkspace.shared.open(url) else {
                                throw OpenRouterAuthError.unavailable("Couldn't open your browser. Try Sign in with OpenRouter again.")
                            }
                        }
                    }
                )
                await refreshStatuses(only: backendID)
            } catch is CancellationError {
                _ = openRouterSignIn.fail(attemptID: attemptID, backendID: backendID, message: "Sign-in cancelled.")
            } catch {
                _ = openRouterSignIn.fail(attemptID: attemptID, backendID: backendID, message: error.localizedDescription)
            }
        }
    }

    func cancelOpenRouterConnection() {
        let cancelled = openRouterSignIn.cancel()
        openRouterAuthorization?.cancel()
        openRouterAuthorization = nil
        if let attemptID = cancelled?.attemptID {
            Task { await openRouterAuth.cancelAuthorization(attemptID: attemptID) }
        }
    }

    func disconnectOpenRouter(backendID: String) {
        guard !isPreview, openRouterConnectingBackendID != backendID,
              let config = settings.backend(id: backendID) else { return }
        let oauthRemoved = Keychain.write("", for: config.openRouterOAuthKeychainAccount)
        let manualRemoved = Keychain.write("", for: config.keychainAccount)
        openRouterSignIn.bumpKeyVersion(for: backendID)
        if oauthRemoved && manualRemoved {
            openRouterSignIn.setMessage("", for: backendID)
        } else {
            openRouterSignIn.setMessage("Couldn't remove the OpenRouter key from your login Keychain. Unlock it and try again.", for: backendID)
        }
        Task { await refreshStatuses(only: backendID) }
    }

    // MARK: Local models

    /// Fetches the latest recommended models once per launch.
    func loadModelCatalog() async {
        guard !catalogLoaded else { return }
        catalogLoaded = true
        modelCatalog = await LocalModelCatalog.load()
    }

    /// Downloads a recommended model into an LM Studio Backend, loads it, and makes it the Backend's model.
    func download(_ recommended: RecommendedModel, into configID: String) {
        guard modelDownloads[configID]?.isActive != true, let config = settings.backend(id: configID),
              let baseURL = config.openAI?.baseURL else { return }
        let modelBefore = config.openAI?.model ?? ""
        modelDownloads[configID] = .downloading(model: recommended.id, fraction: 0, detail: "Starting…")
        downloadTasks[configID] = Task {
            do {
                let job: String?
                do {
                    job = try await LMStudio.startDownload(recommended.id, baseURL: baseURL)
                } catch BackendError.http(let status, _) where status == 404 {
                    // LM Studio before 0.4 can't download through its API; show the model in LM Studio instead.
                    finishDownload(configID, nil)
                    if let url = LMStudio.deepLink(huggingFaceRepo: recommended.huggingFace) { NSWorkspace.shared.open(url) }
                    return
                }
                if let job {
                    polling: while true {
                        let progress = try await LMStudio.download(job, baseURL: baseURL)
                        switch progress.state {
                        case .completed: break polling
                        case .failed(let message): throw BackendError.failed(message)
                        case .paused:
                            modelDownloads[configID] = .downloading(model: recommended.id, fraction: progress.fraction, detail: "Paused in LM Studio")
                        case .downloading:
                            let detail = "\(Self.gigabytes(progress.downloadedBytes)) of \(Self.gigabytes(progress.totalBytes)) GB"
                            modelDownloads[configID] = .downloading(model: recommended.id, fraction: progress.fraction, detail: detail)
                        }
                        try await Task.sleep(for: .seconds(1))
                    }
                }
                modelDownloads[configID] = .loading(model: recommended.id)
                try await LMStudio.load(recommended.id, baseURL: baseURL)
                try Task.checkCancellation()
                // Only if the Backend still talks to that server and no other model was picked meanwhile.
                if let index = settings.backends.firstIndex(where: { $0.id == configID }),
                   settings.backends[index].openAI?.baseURL == baseURL, (settings.backends[index].openAI?.model ?? "") == modelBefore {
                    settings.backends[index].openAI?.model = recommended.id
                }
                finishDownload(configID, nil)
            } catch {
                // Stopped by `stopWatchingDownload`, which has already cleared it.
                guard !Task.isCancelled else { return }
                let message = LMStudio.isOutOfMemory(error)
                    ? "This Mac doesn't have enough free memory to load \(recommended.name). Quit some apps, or unload other models in LM Studio, then try again."
                    : error.localizedDescription
                finishDownload(configID, .failed(model: recommended.id, message: message))
            }
            await refreshStatuses(only: configID)
        }
    }

    private func finishDownload(_ configID: String, _ state: ModelDownload?) {
        modelDownloads[configID] = state
        downloadTasks[configID] = nil
    }

    /// Stops following a download; LM Studio carries on with it unless it's stopped there.
    func stopWatchingDownload(for configID: String) {
        downloadTasks[configID]?.cancel()
        finishDownload(configID, nil)
    }

    /// A download is for one server: stop following it when its Backend goes or points elsewhere.
    private func stopStaleDownloads(previous: AppSettings) {
        for id in downloadTasks.keys where settings.backend(id: id)?.openAI?.baseURL != previous.backend(id: id)?.openAI?.baseURL {
            stopWatchingDownload(for: id)
        }
    }

    /// Stops any warm ACP subprocess whose Backend was removed or whose launch command/arguments changed.
    private func stopStaleACPProcesses(previous: AppSettings) {
        guard !isPreview else { return }
        let prevACP = previous.backends.filter { $0.type == .acp }
        let currACP = settings.backends.filter { $0.type == .acp }
        let changed = prevACP.contains { old in
            guard let now = currACP.first(where: { $0.id == old.id }) else { return true }
            return old.acp?.command != now.acp?.command
                || old.acp?.effectiveArguments != now.acp?.effectiveArguments
                || old.acp?.preset != now.acp?.preset
        }
        guard changed else { return }
        let snapshot = settings.backends
        Task { await ACPProcessPool.shared.sync(with: snapshot) }
    }

    /// Scans common macOS CLI locations for installed ACP agents without launching them.
    func refreshInstalledACPPresets() {
        guard !isPreview else { return }
        acpDiscoveryTask?.cancel()
        acpDiscoveryTask = Task {
            let detected = await Task.detached(priority: .utility) {
                ACPDiscovery.installedPresets()
            }.value
            guard !Task.isCancelled else { return }
            installedACPPresets = detected
        }
    }

    /// Makes an LM Studio Backend use a model it already has.
    func useModel(_ id: String, for configID: String) {
        guard let index = settings.backends.firstIndex(where: { $0.id == configID }) else { return }
        settings.backends[index].openAI?.model = id
        Task { await refreshStatuses(only: configID) }
    }

    private static func gigabytes(_ bytes: Int64) -> String {
        String(format: "%.1f", Double(bytes) / 1e9)
    }

    /// Checks every Backend (or one) and remembers whether it can answer.
    func refreshStatuses(only id: String? = nil, clearChatGPTFailure: Bool = false, refreshACP: Bool = false) async {
        if clearChatGPTFailure, let accountID = settings.chatGPT.accountID {
            await chatGPTBackendState.clear(accountID: accountID)
        }
        let configs = settings.backends.filter { id == nil || $0.id == id }
        await withTaskGroup(of: (String, Int, BackendStatus).self) { group in
            for config in configs {
                let backend = backend(for: config)
                let check = (statusChecks[config.id] ?? 0) + 1
                statusChecks[config.id] = check
                group.addTask {
                    if refreshACP, let acp = backend as? ACPBackend {
                        return (config.id, check, await acp.status(refresh: true))
                    }
                    if let backend { return (config.id, check, await backend.status()) }
                    return (config.id, check, await AppleTranslate.status())
                }
            }
            for await (id, check, status) in group where statusChecks[id] == check && settings.backend(id: id) != nil {
                statuses[id] = status
            }
        }
        if configs.contains(where: { $0.type == .chatGPT }) { await loadChatGPTAccounts() }
    }

    func addBackend(_ preset: OpenAIPreset) -> BackendConfig {
        let config = BackendConfig.openAI(preset)
        settings.backends.append(config)
        return config
    }

    func addAnthropicBackend() -> BackendConfig {
        let config = BackendConfig.anthropic()
        settings.backends.append(config)
        return config
    }

    func addACPBackend(_ preset: ACPPreset) -> BackendConfig {
        let config = BackendConfig.acp(preset)
        settings.backends.append(config)
        return config
    }

    func removeBackend(_ config: BackendConfig) {
        if openRouterConnectingBackendID == config.id { cancelOpenRouterConnection() }
        if config.type == .acp, !isPreview {
            let id = config.id
            Task { await ACPProcessPool.shared.stop(backendID: id) }
        }
        Keychain.write("", for: config.keychainAccount)
        Keychain.write("", for: config.openRouterOAuthKeychainAccount)
        settings.removeBackend(id: config.id)
        statuses[config.id] = nil
        openRouterSignIn.removeBackend(config.id)
    }

    /// A fix's button title, e.g. "Get LM Studio" when the app it would open isn't installed.
    func title(for fix: FixAction) -> String {
        if case .openApp(let bundleID, _) = fix, bundleID == LMStudio.bundleID,
           NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID) == nil {
            return "Get LM Studio"
        }
        return fix.label
    }

    /// Does what a Backend's status suggests to make it ready.
    func perform(_ fix: FixAction) {
        switch fix {
        case .connectChatGPT:
            AppDelegate.shared?.showMainWindow(tab: .ai)
            connectChatGPT(accountID: settings.chatGPT.accountID)
        case .connectOpenRouter(let backendID):
            AppDelegate.shared?.showMainWindow(tab: .ai)
            connectOpenRouter(backendID: backendID)
        case .openURL(let url, _):
            NSWorkspace.shared.open(url)
        case .copyCommand(let command, _):
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(command, forType: .string)
            if let terminal = NSWorkspace.shared.urlForApplication(withBundleIdentifier: "com.apple.Terminal") {
                NSWorkspace.shared.openApplication(at: terminal, configuration: NSWorkspace.OpenConfiguration())
            }
        case .openApp(let bundleID, _):
            if let app = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID) {
                NSWorkspace.shared.openApplication(at: app, configuration: NSWorkspace.OpenConfiguration())
            } else if bundleID == LMStudio.bundleID {
                NSWorkspace.shared.open(LMStudio.website)
            }
        }
        Task {
            try? await Task.sleep(for: .seconds(3))
            await refreshStatuses()
        }
    }

    /// Moves keys to their new accounts, deleting an old one only once the new one reads back.
    private static func moveLegacyKeychainAccounts() {
        for (old, new) in legacyKeychainAccounts {
            guard let key = Keychain.read(old) else { continue }
            if Keychain.read(new) == key {
                Keychain.write("", for: old)
                continue
            }
            // Something else is there, or the Keychain can't say: leave both alone.
            guard Keychain.contains(new) == false else { continue }
            guard Keychain.write(key, for: new), Keychain.read(new) == key else { continue }
            Keychain.write("", for: old)
        }
    }

    // MARK: Lookups

    func perform(_ action: HotkeyAction, local: Bool) {
        let config = settings.backend(local: local)
        switch action {
        case .lookupSelection: lookupSelection(config: config)
        case .captureScreen: captureScreen(config: config)
        case .lookupClipboard: lookupClipboard(config: config)
        }
    }

    private func lookupSelection(config: BackendConfig) {
        // Asked again while the panel still has the keyboard: the user hasn't gone back to select
        // something else. Mixed Chinese and English is said the other way; anything else closes.
        if panel.isVisible, panel.isKey, let session {
            session.canFlip ? flip(session) : panel.close()
            return
        }
        Task {
            let anchor = NSEvent.mouseLocation
            guard Permissions.accessibilityGranted else {
                Permissions.requestAccessibility()
                showMessage("Kandong needs Accessibility access to read selected text. Enable it in System Settings → Privacy & Security → Accessibility, then try again.", source: .selection, anchor: anchor)
                return
            }
            guard let selection = await SelectionReader.read() else {
                showMessage("No selection — highlight some text first.", source: .selection, anchor: anchor)
                return
            }
            // The same mixed Chinese and English again (e.g. with the panel pinned) says it the other way.
            if let session, panel.isVisible, session.canFlip,
               session.sourceText == selection.text.trimmingCharacters(in: .whitespacesAndNewlines) {
                flip(session)
                return
            }
            lookup(text: selection.text, source: .selection, config: config, anchor: selection.bounds ?? CGRect(origin: anchor, size: .zero))
        }
    }

    private func captureScreen(config: BackendConfig) {
        Task {
            guard let image = await ScreenCapture.captureRegion() else { return }
            lookup(image: image, source: .screenCapture, config: config, anchor: CGRect(origin: NSEvent.mouseLocation, size: .zero))
        }
    }

    private func lookupClipboard(config: BackendConfig) {
        let anchor = CGRect(origin: NSEvent.mouseLocation, size: .zero)
        switch ClipboardReader.read() {
        case .image(let data): lookup(image: data, source: .clipboard, config: config, anchor: anchor)
        case .text(let text): lookup(text: text, source: .clipboard, config: config, anchor: anchor)
        case nil: showMessage("The clipboard has no text or image.", source: .clipboard, anchor: anchor.origin)
        }
    }

    private func startSession(source: LookupSource, config: BackendConfig) -> LookupSession {
        session?.cancel()
        let session = LookupSession(source: source)
        if config.type == .appleIntelligence { AppleIntelligenceBackend.prewarm() }
        session.backend = config
        session.backendLabel = backend(for: config)?.label ?? config.name
        session.backendIsLocal = config.isOnDevice
        session.mayAskOpenAtLogin = !settings.asksAboutLevel
        if !settings.hasAnsweredOpenAtLogin {
            loginItem.refresh()
            loginItem.errorMessage = nil
        }
        self.session = session
        return session
    }

    private func showMessage(_ message: String, source: LookupSource, anchor: CGPoint) {
        let session = startSession(source: source, config: settings.backend(local: false))
        session.message = message
        session.status = .done
        panel.show(near: CGRect(origin: anchor, size: .zero))
    }

    private func lookup(image: Data, source: LookupSource, config: BackendConfig, anchor: CGRect?) {
        let session = startSession(source: source, config: config)
        session.image = image
        session.status = .readingImage
        if let anchor { panel.show(near: anchor) } else { panel.show(near: nil) }
        let backend = backend(for: config)
        session.tasks.append(Task {
            let png = ImageData.normalized(image)
            // On-device OCR runs alongside as the fallback and as a check on the model's reading order.
            let ocrTask = Task.detached(priority: .userInitiated) { (try? await OCR.recognize(png)) ?? "" }
            var text = ""
            // Vision-capable Backend reads the image; otherwise (or if that fails) Apple's on-device OCR.
            if let backend, await backend.supportsImages(), let engine = await readyEngine() {
                do {
                    text = try await engine.transcribe(image: png, backend: backend)
                } catch {
                    lookupLog.error("transcription failed: \(error.localizedDescription, privacy: .public)")
                }
            }
            // When the model already read the image, don't hold the Lookup up for a slow OCR pass.
            let ocrText = text.isEmpty ? await ocrTask.value : (await Self.value(of: ocrTask, within: .milliseconds(1500)) ?? "")
            lookupLog.debug("image read: model \(text.count) chars, OCR \(ocrText.count) chars")
            text = Self.preferredTranscription(model: text, ocr: ocrText)
            guard !Task.isCancelled, self.session === session else { return }
            if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                session.message = "No text found in the image."
                session.status = .done
                return
            }
            run(session, text: text, config: config)
        })
    }

    /// The model's transcription, unless it is empty or merely reorders the same characters OCR read
    /// (vision models occasionally shuffle a line; OCR keeps the true order).
    static func preferredTranscription(model: String, ocr: String) -> String {
        let modelText = model.trimmingCharacters(in: .whitespacesAndNewlines)
        let ocrText = ocr.trimmingCharacters(in: .whitespacesAndNewlines)
        if modelText.isEmpty { return ocrText }
        let significant: (String) -> [Character] = { $0.filter { !$0.isWhitespace }.sorted() }
        if !ocrText.isEmpty, significant(modelText) == significant(ocrText), modelText != ocrText { return ocrText }
        return modelText
    }

    /// The task's value if it finishes within `timeout`, else nil (the task keeps running).
    static func value<T: Sendable>(of task: Task<T, Never>, within timeout: Duration) async -> T? {
        let once = ResumeOnce<T?>()
        return await withCheckedContinuation { continuation in
            Task { once.resume(continuation, with: await task.value) }
            Task {
                try? await Task.sleep(for: timeout)
                once.resume(continuation, with: nil)
            }
        }
    }

    func lookup(text: String, source: LookupSource, local: Bool, anchor: CGRect? = nil) {
        lookup(text: text, source: source, config: settings.backend(local: local), anchor: anchor)
    }

    func lookup(text: String, source: LookupSource, config: BackendConfig, anchor: CGRect? = nil, direction: Direction? = nil,
                regenerates: Bool = false) {
        let session = startSession(source: source, config: config)
        if let anchor { panel.show(near: anchor) } else { panel.show(near: nil) }
        run(session, text: text, config: config, direction: direction, regenerates: regenerates)
    }

    /// Reads mixed Chinese and English the other way: as it is, or said all in Chinese.
    func flip(_ session: LookupSession) {
        guard session.canFlip else { return }
        if session.isBackendMissing { return askForBackend(session) { [weak self] in self?.flip($0, with: $1) } }
        flip(session, with: session.backend)
    }

    private func flip(_ session: LookupSession, with config: BackendConfig) {
        lookup(text: session.sourceText, source: session.source, config: config, direction: session.direction.flipped)
    }

    /// Shows a History entry's Result again without asking the AI; looks it up again if it has none.
    func reopen(_ entry: HistoryEntry, showPanel: Bool = true) {
        let config = settings.backend(of: entry) { backend(for: $0)?.label ?? $0.name }
        if entry.translation.isEmpty {
            // The Backend it was meant for, else the Default if that keeps text on this Mac; else ask.
            let fallback = settings.backend(local: false)
            if let config = config ?? (entry.backendID.isEmpty && fallback.isOnDevice ? fallback : nil) {
                return lookup(text: entry.text, source: .history, config: config, direction: entry.direction)
            }
        }
        let session = startSession(source: entry.source, config: config ?? settings.backend(local: false))
        session.backendLabel = entry.backend
        if config == nil {
            // Named, but never asked: `askForBackend` comes first.
            session.backend = BackendConfig(id: "", name: entry.backend.isEmpty ? "No Backend" : entry.backend, type: .openAICompatible)
            session.backendIsLocal = entry.backendWasLocal
            session.isBackendMissing = true
            if entry.translation.isEmpty {
                askForBackend(session) { [weak self] in
                    self?.lookup(text: $0.sourceText, source: .history, config: $1, direction: $0.direction)
                }
            }
        }
        session.sourceText = entry.text
        session.direction = entry.direction
        session.historyID = entry.id
        session.isReopened = true
        session.status = .done
        let usesAppleTranslate = config?.type == .appleTranslate
        if usesAppleTranslate { session.translation = entry.translation }
        if showPanel { panel.show(near: nil) }
        session.tasks.append(Task {
            guard let engine = await readyEngine() else {
                if !usesAppleTranslate, !Task.isCancelled, self.session === session {
                    session.status = .failed(dictionaryError ?? "Dictionary not loaded.")
                }
                return
            }
            let isLearn = entry.direction == .learn
            if usesAppleTranslate {
                let text = isLearn ? entry.text : entry.translation
                let analysis = await Self.analyseWhole(text, with: engine)
                guard !Task.isCancelled, self.session === session else { return }
                session.analysis = analysis
                return
            }
            let split = await Self.split(entry.text)
            // Passages read the way they were translated; an older entry's Translation is shown whole.
            let isKept = !split.isEmpty && split.count == entry.passages.count
            let states = split.map { PassageState($0, direction: entry.direction) }
            for (state, translation) in zip(states, entry.passages) where isKept {
                state.translation = translation.isEmpty ? nil : translation
                state.status = translation.isEmpty && state.needsTranslation ? .missing : .done
            }
            if !isKept { states.forEach { $0.status = .done } }
            let analysis: OfflineAnalysis
            if !isLearn, isKept {
                let chinese = Self.chinesePassages(of: states)
                analysis = await Task.detached(priority: .userInitiated) { engine.analyzer.analyze(chinese, source: entry.translation) }.value
            } else {
                analysis = await Self.analyse(isLearn ? entry.text : entry.translation, with: engine)
            }
            guard !Task.isCancelled, self.session === session else { return }
            session.translation = entry.translation.isEmpty ? nil : entry.translation
            if isLearn || isKept {
                session.show(states)
            } else if !analysis.passages.isEmpty {
                // An old Reverse entry's Chinese, long enough for passages of its own, has no English beside them.
                session.split(into: analysis.passages.map(\.passage))
                session.passages.forEach { $0.status = .done }
                session.hidesSourcePassages = true
            }
            session.analysis = analysis
        })
    }

    private static func split(_ text: String) async -> [Passage] {
        await Task.detached(priority: .userInitiated) { Passage.split(text) }.value
    }

    /// Reverse: the passages' Chinese so far, as passages of their own.
    private static func chinesePassages(of states: [PassageState]) -> [Passage] {
        states.compactMap { state in
            let chinese = state.translation ?? (state.needsTranslation ? nil : state.passage.text)
            return chinese.map { Passage(id: state.id, text: $0.replacingOccurrences(of: "\n", with: ""), leading: state.passage.leading) }
        }
    }

    /// The dictionary's Reading, off the main thread: a long text takes a tenth of a second or more.
    private static func analyse(_ text: String, with engine: LookupEngine) async -> OfflineAnalysis {
        await Task.detached(priority: .userInitiated) { engine.offline(text) }.value
    }

    private static func analyseWhole(_ text: String, with engine: LookupEngine) async -> OfflineAnalysis {
        await Task.detached(priority: .userInitiated) { engine.analyzer.analyze(text) }.value
    }

    private func askForBackend(_ session: LookupSession, forExplanation: Bool = false,
                               then action: @escaping @MainActor (LookupSession, BackendConfig) -> Void) {
        session.backendQuestionForExplanation = forExplanation
        session.backendQuestion = action
    }

    func answerBackendQuestion(_ session: LookupSession, with config: BackendConfig) {
        guard let action = session.backendQuestion else { return }
        session.backendQuestion = nil
        action(session, config)
    }

    /// Looks the same thing up again with another Backend, once; settings stay as they are.
    func retry(_ session: LookupSession, with config: BackendConfig) {
        if config.type == .appleTranslate { return lookUpAgain(session, with: config) }
        // A long text that's partly translated: only the rest.
        if session.status != .translating, session.passages.contains(where: { $0.status == .done && $0.needsTranslation }),
           !session.untranslated.isEmpty {
            translateRest(of: session, with: config)
        } else if case .failed = session.status {
            lookUpAgain(session, with: config)
        } else if session.explanationError != nil {
            explain(session, with: config)
        } else {
            lookUpAgain(session, with: config)
        }
    }

    func canRegenerate(_ session: LookupSession) -> Bool {
        guard !session.sourceText.isEmpty else { return false }
        switch session.status {
        case .done, .failed: return true
        case .readingImage, .translating: return false
        }
    }

    /// Asks the same Backend for a new Translation of the whole text, replacing the Reused answer.
    func regenerate(_ session: LookupSession) {
        guard canRegenerate(session) else { return }
        if session.isBackendMissing { return askForBackend(session) { [weak self] in self?.regenerate($0, with: $1) } }
        regenerate(session, with: settings.latest(of: session.backend))
    }

    private func regenerate(_ session: LookupSession, with config: BackendConfig) {
        lookup(text: session.sourceText, source: session.source, config: config,
               direction: session.direction, regenerates: true)
    }

    private func lookUpAgain(_ session: LookupSession, with config: BackendConfig) {
        // Still reading an image (or it had no text yet): read it again with the new Backend.
        if session.sourceText.isEmpty, let image = session.image {
            lookup(image: image, source: session.source, config: config, anchor: nil)
        } else {
            lookup(text: session.sourceText, source: session.source, config: config, direction: session.direction)
        }
    }

    private func run(_ session: LookupSession, text rawText: String, config: BackendConfig, direction: Direction? = nil,
                     regenerates: Bool = false) {
        let text = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        session.sourceText = text
        session.direction = direction ?? Direction.of(text)
        session.status = .translating
        session.historyID = history.record(source: session.source, direction: session.direction, text: text, config: config)
        if config.type == .appleTranslate {
            translateWithApple(session, text: text)
            return
        }
        guard let backend = reusingBackend(for: config, session: session, regeneration: regenerates ? Regeneration() : nil) else { return }

        session.tasks.append(Task {
            guard let engine = await readyEngine() else {
                session.status = .failed(dictionaryError ?? "Dictionary not loaded.")
                return
            }
            let passages = session.direction == .reverse ? await Self.split(text) : []
            guard !Task.isCancelled, self.session === session else { return }
            if !passages.isEmpty {
                session.split(into: passages)
                await translatePassages(session.untranslated, of: session, engine: engine, backend: backend, config: config)
            } else if session.direction == .learn {
                let analysis = await Self.analyse(text, with: engine)
                guard !Task.isCancelled, self.session === session else { return }
                session.split(into: analysis.passages.map(\.passage))
                session.analysis = analysis
                countEncounters(in: analysis)
                if session.isLong {
                    await translatePassages(session.untranslated, of: session, engine: engine, backend: backend, config: config)
                    return
                }
                do {
                    let (translation, corrected) = try await engine.learn(analysis, backend: backend, progress: { progress in
                        await MainActor.run { session.progress = progress; session.isThinking = false }
                    }, thinking: {
                        await MainActor.run { session.isThinking = true }
                    })
                    session.progress = nil
                    session.isThinking = false
                    guard !Task.isCancelled else { return }
                    session.analysis = corrected
                    session.translation = translation
                    session.reusedDate = backend.reusedDate
                    backend.commit()
                    session.status = .done
                    Self.announce("Translation ready")
                    if let id = session.historyID { history.setTranslation(id: id, translation: translation, backend: backend.label, config: config) }
                    if settings.alwaysExplain { explain(session) }
                } catch {
                    guard !Task.isCancelled else { return }
                    session.progress = nil
                    session.isThinking = false
                    session.status = .failed(error.localizedDescription)
                    Task { await refreshStatuses(only: config.id) }
                }
            } else {
                do {
                    let (reply, analysis) = try await engine.reverse(text, backend: backend, progress: { progress in
                        await MainActor.run { session.progress = progress; session.isThinking = false }
                    }, thinking: {
                        await MainActor.run { session.isThinking = true }
                    })
                    session.progress = nil
                    session.isThinking = false
                    guard !Task.isCancelled else { return }
                    session.analysis = analysis
                    session.translation = reply.chinese
                    session.note = reply.note.isEmpty ? nil : reply.note
                    session.reusedDate = backend.reusedDate
                    backend.commit()
                    session.status = .done
                    Self.announce("Chinese ready")
                    if let id = session.historyID { history.setTranslation(id: id, translation: reply.chinese, backend: backend.label, config: config) }
                    // The Reading shows the dictionary's pinyin until the same Backend says how its Chinese
                    // reads in context; the Chinese is ready either way, so a failure here only keeps those.
                    do {
                        let corrected = try await engine.contextReadings(analysis, english: text, backend: backend)
                        guard !Task.isCancelled, self.session === session else { return }
                        session.analysis = corrected
                    } catch {
                        guard !Task.isCancelled else { return }
                        lookupLog.error("context readings failed: \(error.localizedDescription, privacy: .public)")
                    }
                } catch {
                    guard !Task.isCancelled else { return }
                    session.progress = nil
                    session.isThinking = false
                    session.status = .failed(error.localizedDescription)
                    Task { await refreshStatuses(only: config.id) }
                }
            }
        })
    }

    private func translateWithApple(_ session: LookupSession, text: String) {
        let direction = session.direction
        session.tasks.append(Task {
            async let translation = AppleTranslate.translate(text, direction: direction)
            let engine = await readyEngine()
            if direction == .learn, let engine {
                let analysis = await Self.analyseWhole(text, with: engine)
                guard !Task.isCancelled, self.session === session else { return }
                session.analysis = analysis
                countEncounters(in: analysis)
            }
            do {
                let result = try await translation
                guard !Task.isCancelled, self.session === session else { return }
                if direction == .reverse, let engine {
                    let analysis = await Self.analyseWhole(result, with: engine)
                    guard !Task.isCancelled, self.session === session else { return }
                    session.analysis = analysis
                }
                session.translation = result
                session.status = .done
                Self.announce(direction == .learn ? "Translation ready" : "Chinese ready")
                if let id = session.historyID {
                    history.setTranslation(id: id, translation: result, backend: session.backendLabel, config: session.backend)
                }
            } catch {
                guard !Task.isCancelled, self.session === session else { return }
                session.status = .failed(error.localizedDescription)
            }
            await refreshStatuses(only: session.backendID)
        })
    }

    // MARK: Passages

    /// Translates some of a long text's passages, keeping whatever could be translated.
    private func translatePassages(
        _ wanted: [PassageState], of session: LookupSession, engine: LookupEngine, backend: ReusingBackend, config: BackendConfig
    ) async {
        let all = session.passages.map(\.passage)
        session.readingTask?.cancel()
        wanted.forEach { $0.status = .waiting }
        session.status = .translating
        let progress: PassageHandler = { progress in
            await MainActor.run {
                guard self.session === session, !Task.isCancelled else { return }
                session.isThinking = false
                for state in wanted {
                    guard let text = progress.texts[state.id] else {
                        // One that was shown but didn't count (a copy, say) is waiting again.
                        if state.status != .waiting { state.status = .waiting; state.translation = nil }
                        continue
                    }
                    if state.translation != text { state.translation = text }
                    let status: PassageState.Status = progress.current == state.id ? .translating : .done
                    if state.status != status { state.status = status }
                }
            }
        }
        let thinking: ThinkingHandler = { await MainActor.run { session.isThinking = true } }
        do {
            let replies: PassageReplies
            if session.direction == .learn {
                guard let analysis = session.analysis else { throw BackendError.failed("The text hasn't been read yet.") }
                let (learned, corrected) = try await engine.learnPassages(analysis, wanted: wanted.map(\.passage), backend: backend, progress: progress, thinking: thinking)
                replies = learned
                guard !Task.isCancelled, self.session === session else { return }
                if corrected != session.analysis { session.analysis = corrected }
            } else {
                let reading = Task { await readChinese(as: session, engine: engine) }
                defer { reading.cancel() }
                replies = try await engine.reversePassages(wanted.map(\.passage), of: all, backend: backend, progress: progress, thinking: thinking)
                guard !Task.isCancelled, self.session === session else { return }
            }
            session.isThinking = false
            for state in wanted {
                state.translation = replies.texts[state.id]
                state.status = replies.texts[state.id] == nil ? .missing : .done
            }
            session.translation = session.joinedTranslation
            if session.note == nil, !replies.note.isEmpty { session.note = replies.note }
            if session.direction == .reverse { await analyseChinese(of: session, engine: engine) }
            guard !Task.isCancelled, self.session === session else { return }
            let failure = session.untranslated.isEmpty ? nil : replies.error
            // Only if this was all of the Translation: the rest may be new.
            session.reusedDate = wanted.count == session.passages.count(where: \.needsTranslation) ? backend.reusedDate : nil
            if session.untranslated.isEmpty { backend.commit() }
            session.status = failure.map { .failed($0.localizedDescription) } ?? .done
            if replies.texts.isEmpty {
                if failure != nil { Task { await refreshStatuses(only: config.id) } }
                return
            }
            Self.announce(session.direction == .learn ? "Translation ready" : "Chinese ready")
            if let id = session.historyID {
                history.setTranslation(id: id, translation: session.translation ?? "", backend: backend.label, config: config,
                                       passages: session.passages.map { $0.translation ?? "" })
            }
            if failure != nil { Task { await refreshStatuses(only: config.id) } }
            if settings.alwaysExplain, let first = session.passages.first(where: { $0.hasWords && !$0.isExplained && $0.status == .done }),
               session.passages.allSatisfy({ !$0.isExplained }) {
                explain(first, of: session)
            }
            session.readingTask = Task { await readInContext(session, engine: engine, backend: backend) }
        } catch {
            guard !Task.isCancelled else { return }
            session.isThinking = false
            for state in wanted where state.status != .done { state.status = .missing; state.translation = nil }
            session.status = .failed(error.localizedDescription)
            Task { await refreshStatuses(only: config.id) }
        }
    }

    /// Reverse: shows each passage's Reading soon after its Chinese is in, rather than all at the end.
    private func readChinese(as session: LookupSession, engine: LookupEngine) async {
        var read = 0
        while !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(400))
            let finished = session.passages.count { $0.status == .done }
            guard !Task.isCancelled, finished > read else { continue }
            read = finished
            await analyseChinese(of: session, engine: engine)
        }
    }

    private func analyseChinese(of session: LookupSession, engine: LookupEngine) async {
        let finished = Set(session.passages.filter { $0.status == .done }.map(\.id))
        let chinese = Self.chinesePassages(of: session.passages).filter { finished.contains($0.id) }
        let source = Passage.join(chinese) { $0.text }
        guard !chinese.isEmpty, source != session.analysis?.source else { return }
        let analysis = await Task.detached(priority: .userInitiated) { engine.analyzer.analyze(chinese, source: source) }.value
        guard !Task.isCancelled, self.session === session else { return }
        session.analysis = analysis
    }

    /// The dictionary's readings stand until the Backend says how the words read in context. Runs in
    /// `session.readingTask`; once that's cancelled, nothing more is written.
    private func readInContext(_ session: LookupSession, engine: LookupEngine, backend: AIBackend) async {
        guard let analysis = session.analysis else { return }
        do {
            if session.direction == .reverse {
                // The whole of it: its Chinese was read again, from the dictionary, as passages came in.
                let corrected = try await engine.contextReadings(analysis, english: session.sourceText, backend: backend)
                guard !Task.isCancelled, self.session === session else { return }
                session.analysis = corrected
                return
            }
            var translations: [Int: String] = [:]
            for state in session.passages where state.status == .done && !session.readInContext.contains(state.id) {
                translations[state.id] = state.translation
            }
            try await engine.contextReadings(analysis, translations: translations, backend: backend) { corrected, read in
                await MainActor.run {
                    guard self.session === session, !Task.isCancelled else { return }
                    session.analysis = corrected
                    session.readInContext.formUnion(read)
                }
            }
        } catch {
            guard !Task.isCancelled else { return }
            lookupLog.error("context readings failed: \(error.localizedDescription, privacy: .public)")
        }
    }

    /// Asks `config` for the passages that are still missing, or for one of them.
    func translateRest(of session: LookupSession, with config: BackendConfig? = nil, only passage: PassageState? = nil) {
        guard session.status != .translating else { return }
        let wanted = passage.map { [$0] } ?? session.untranslated
        guard !wanted.isEmpty else { return }
        if config == nil, session.isBackendMissing {
            return askForBackend(session) { [weak self] in self?.translateRest(of: $0, with: $1, only: passage) }
        }
        // The Backend this Lookup used unless the user picked another, never a silent switch.
        let chosen = config ?? settings.latest(of: session.backend)
        if chosen.type == .appleTranslate { return lookUpAgain(session, with: chosen) }
        guard let backend = reusingBackend(for: chosen, session: session) else { return }
        session.backend = chosen
        session.isBackendMissing = false
        session.backendQuestion = nil
        session.reusedDate = nil
        session.backendLabel = backend.label
        session.backendIsLocal = chosen.isOnDevice
        session.status = .translating
        session.tasks.append(Task {
            guard let engine = await readyEngine() else { return }
            await translatePassages(wanted, of: session, engine: engine, backend: backend, config: chosen)
        })
    }

    /// Explains one passage of a long text.
    func explain(_ state: PassageState, of session: LookupSession, with config: BackendConfig? = nil, regenerates: Bool = false) {
        // A passage's Translation counts once the whole reply has been read.
        guard !state.isExplaining, session.status != .translating, state.status == .done, state.hasWords, let engine else { return }
        if config == nil, session.explanationBackend == nil, session.isBackendMissing || !session.backend.supportsExplanations {
            return askForBackend(session, forExplanation: true) { [weak self] in self?.explain(state, of: $0, with: $1, regenerates: regenerates) }
        }
        if let config { session.explanationBackend = config }
        let chosen = session.explanationBackend ?? session.backend
        guard let backend = reusingBackend(for: settings.latest(of: chosen), session: session,
                                           regeneration: regenerates ? Regeneration() : nil) else { return }
        let isLearn = session.direction == .learn
        let chinese = isLearn ? state.passage.text : state.translation ?? state.passage.text
        let english = isLearn ? state.translation : state.passage.text
        state.isExplaining = true
        state.explanation = ""
        state.explanationError = nil
        session.tasks.append(Task {
            defer { state.isExplaining = false; state.isThinking = false }
            do {
                let thinking: ThinkingHandler = { await MainActor.run { state.isThinking = true } }
                for try await delta in engine.explain(chinese, translation: english, backend: backend, thinking: thinking) {
                    state.isThinking = false
                    state.explanation += delta
                }
                if !Task.isCancelled { backend.commit() }
            } catch {
                guard !Task.isCancelled else { return }
                state.explanationError = error.localizedDescription
            }
        })
    }

    /// Explains the text, or for a text too long for the Backend, its next part.
    func explain(_ session: LookupSession, with config: BackendConfig? = nil, regenerates: Bool = false) {
        // Explain uses the Translation as a reference, so it waits for it.
        // There must be Chinese to explain: a History entry may still be being read.
        guard !session.isExplaining, session.status != .translating, session.status != .readingImage,
              session.analysis?.hasChinese == true, let engine else { return }
        if config == nil, session.explanationBackend == nil, session.isBackendMissing || !session.backend.supportsExplanations {
            return askForBackend(session, forExplanation: true) { [weak self] in self?.explain($0, with: $1, regenerates: regenerates) }
        }
        if regenerates { session.explanationParts = nil }
        if let config { session.explanationBackend = config }
        // The Backend this Lookup used (its current settings if it still exists), never a silent
        // switch to another one: a Local Lookup's text must stay on this Mac.
        let chosen = session.explanationBackend ?? session.backend
        // A Regenerate goes on through the parts still to come, and replaces the old Explanation once
        // they're all in. Another Backend or an ordinary Retry ends it, and the old one stays.
        if regenerates {
            session.explanationRegeneration = Regeneration()
        } else if config != nil || session.explanationError != nil {
            session.explanationRegeneration = nil
        }
        let regeneration = session.explanationRegeneration
        guard let backend = reusingBackend(for: settings.latest(of: chosen), session: session, regeneration: regeneration) else { return }
        session.isExplaining = true
        session.explanationError = nil
        let translation = session.direction == .learn ? session.translation : session.sourceText
        session.tasks.append(Task {
            defer { session.isExplaining = false; session.isExplanationThinking = false }
            if session.explanationParts == nil {
                session.explanation = ""
                session.explanationParts = await engine.explanationParts(session.chineseText, translation: translation, backend: backend)
            }
            while !Task.isCancelled, var parts = session.explanationParts, let part = parts.current {
                // A failed attempt is rolled back, so retrying never repeats a heading or half an answer.
                let checkpoint = session.explanation
                if parts.count > 1 {
                    session.explanation += (parts.done > 0 ? "\n\n---\n\n" : "") + "**Part \(parts.done + 1) of \(parts.count)**\n\n"
                }
                do {
                    let reference = parts.count == 1 ? translation : nil
                    let thinking: ThinkingHandler = { await MainActor.run { session.isExplanationThinking = true } }
                    for try await delta in engine.explain(part, translation: reference, backend: backend, thinking: thinking) {
                        session.isExplanationThinking = false
                        session.explanation += delta
                    }
                    parts.finishCurrent()
                    session.explanationParts = parts
                    if !Task.isCancelled, parts.isFinished {
                        backend.commit()
                        session.explanationRegeneration = nil
                    }
                    return
                } catch BackendError.contextTooLong {
                    session.explanation = checkpoint
                    // Backends that can't measure only find out by trying; explain a smaller part.
                    guard parts.splitCurrent() else {
                        session.explanationError = BackendError.contextTooLong.localizedDescription
                        return
                    }
                    session.explanationParts = parts
                } catch {
                    session.explanation = checkpoint
                    if !Task.isCancelled { session.explanationError = error.localizedDescription }
                    return
                }
            }
        })
    }

    /// Explains the whole text anew, replacing the Reused answer; its later parts too, as they're asked for.
    func regenerateExplanation(of session: LookupSession) {
        explain(session, regenerates: true)
    }

    /// Tells VoiceOver users that something they're waiting for has arrived.
    static func announce(_ message: String) {
        NSAccessibility.post(element: NSApp as Any, notification: .announcementRequested,
                             userInfo: [.announcement: message, .priority: NSAccessibilityPriorityLevel.medium.rawValue])
    }

    /// "Highlight Chinese anywhere and tap right ⌘, or press ⌃⌥L.", from the user's own shortcuts.
    var lookupHint: String {
        var ways: [String] = []
        if settings.tapKey != .off { ways.append("tap \(settings.tapKey.displayName.lowercased())") }
        if let combo = settings.hotkeys[.lookupSelection] { ways.append("press \(combo.displayString)") }
        return ways.isEmpty ? "Highlight Chinese anywhere and use the menu bar icon." : "Highlight Chinese anywhere and " + ways.joined(separator: ", or ") + "."
    }

    // MARK: Learning

    private func countEncounters(in analysis: OfflineAnalysis) {
        let saved = workspace.vocabularyWords()
        let seen = Set(analysis.words.map(\.text)).intersection(saved)
        if !seen.isEmpty { history.recordEncounters(seen) }
    }

    /// The Vocabulary's words.
    var savedWords: Set<String> {
        _ = workspaceRevision
        return workspace.vocabularyWords()
    }

    func isSaved(_ word: String) -> Bool {
        savedWords.contains(word)
    }

    func toggleSaved(_ segment: Segment, sentence: String) {
        do {
            if isSaved(segment.text) {
                try workspace.removeFromVocabulary(segment.text)
            } else {
                try workspace.addToVocabulary(VocabularyItem(
                    simplified: segment.text, traditional: segment.isTraditional ? segment.original : "",
                    pinyin: segment.pinyin, gloss: segment.definitions.prefix(4).joined(separator: "; "),
                    sourceSentence: sentence
                ))
            }
        } catch {
            NSSound.beep()
        }
        workspaceRevision += 1
    }

    func addTerm(_ term: Term) {
        try? workspace.upsertTerm(term)
        workspaceRevision += 1
    }

    func term(for word: String) -> Term? {
        _ = workspaceRevision
        return workspace.terms().first { $0.chinese == word }
    }

    func encounterCounts() -> [String: Int] {
        _ = workspaceRevision
        return history.encounterCounts()
    }

    /// Words at or below My level count as known.
    func isKnown(_ segment: Segment) -> Bool {
        guard settings.myLevel > 0, let level = segment.hskLevel else { return false }
        return level <= settings.myLevel
    }
}

/// Resumes a continuation with whichever result arrives first.
private final class ResumeOnce<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var resumed = false

    func resume(_ continuation: CheckedContinuation<T, Never>, with value: T) {
        lock.lock()
        defer { lock.unlock() }
        guard !resumed else { return }
        resumed = true
        continuation.resume(returning: value)
    }
}
