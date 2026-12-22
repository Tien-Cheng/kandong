import Foundation

/// A selectable option advertised by an ACP server (such as a model or thought level).
public struct ACPSelectOption: Hashable, Sendable, Identifiable {
    public let id: String
    public let name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

/// Capabilities and model/thinking options discovered from an ACP server handshake.
public struct ACPCapabilities: Equatable, Sendable {
    public var agentName: String?
    public var supportsImages: Bool
    public var supportsSessionClose: Bool
    public var models: [ACPSelectOption]
    public var currentModelID: String?
    public var modelConfigID: String?
    public var thoughtLevels: [ACPSelectOption]
    public var currentThoughtLevel: String?
    public var thoughtConfigID: String?
    /// Read-only mode id (e.g. Cursor's `"ask"`) if advertised by the server.
    public var readOnlyModeID: String?
    public var modeConfigID: String?
    var canDisableTools = false

    public init(
        agentName: String? = nil,
        supportsImages: Bool = false,
        supportsSessionClose: Bool = false,
        models: [ACPSelectOption] = [],
        currentModelID: String? = nil,
        modelConfigID: String? = nil,
        thoughtLevels: [ACPSelectOption] = [],
        currentThoughtLevel: String? = nil,
        thoughtConfigID: String? = nil,
        readOnlyModeID: String? = nil,
        modeConfigID: String? = nil
    ) {
        self.agentName = agentName
        self.supportsImages = supportsImages
        self.supportsSessionClose = supportsSessionClose
        self.models = models
        self.currentModelID = currentModelID
        self.modelConfigID = modelConfigID
        self.thoughtLevels = thoughtLevels
        self.currentThoughtLevel = currentThoughtLevel
        self.thoughtConfigID = thoughtConfigID
        self.readOnlyModeID = readOnlyModeID
        self.modeConfigID = modeConfigID
    }
}

/// Exact command specification used to spawn and key a warm ACP subprocess.
public struct ACPLaunchSpec: Hashable, Sendable {
    public let executable: URL
    public let arguments: [String]
    public let preferredAuthMethodID: String?

    public init(executable: URL, arguments: [String], preferredAuthMethodID: String? = nil) {
        self.executable = executable
        self.arguments = arguments
        self.preferredAuthMethodID = preferredAuthMethodID
    }
}

/// Errors specific to ACP subprocess startup, authentication, and protocol exchange.
public enum ACPError: LocalizedError, Equatable, Sendable {
    case notInstalled(preset: ACPPreset, command: String)
    case notAuthenticated(preset: ACPPreset, detail: String?)
    case rpc(code: Int, message: String)
    case processExited(String)
    case handshakeTimedOut

    public var errorDescription: String? {
        switch self {
        case .notInstalled(let preset, let command):
            if preset == .other {
                return command.isEmpty
                    ? "Enter the ACP agent command in the AI tab."
                    : "Couldn't find executable \"\(command)\"."
            }
            return "\(preset.displayName) CLI isn't installed."
        case .notAuthenticated(let preset, let detail):
            if let login = preset.loginCommand {
                return "Sign in to \(preset.displayName) in Terminal (`\(login)`)."
            }
            return detail?.isEmpty == false ? detail! : "This ACP agent requires sign-in."
        case .rpc(_, let message):
            return message
        case .processExited(let detail):
            return detail
        case .handshakeTimedOut:
            return "The ACP agent didn't respond in time."
        }
    }
}

/// Events streamed by an active ACP `session/prompt` turn.
enum ACPTurnEvent: Sendable {
    /// The session's model, before it answers.
    case answering(model: String?)
    case text(String)
    case thought
}

/// Manages one warm ACP subprocess per configured Backend, shutting down idle processes automatically.
public actor ACPProcessPool {
    public static let shared = ACPProcessPool()

    private struct Entry {
        let spec: ACPLaunchSpec
        let process: ACPProcess
    }

    private var entries: [String: Entry] = [:]
    private let idleTimeout: Duration
    private let handshakeTimeout: Duration
    private let authTimeout: Duration

    public init(
        idleTimeout: Duration = .seconds(300),
        handshakeTimeout: Duration = .seconds(10),
        authTimeout: Duration = .seconds(6)
    ) {
        self.idleTimeout = idleTimeout
        self.handshakeTimeout = handshakeTimeout
        self.authTimeout = authTimeout
    }

    func process(for backendID: String, spec: ACPLaunchSpec) async -> ACPProcess {
        if let existing = entries[backendID] {
            if existing.spec == spec {
                return existing.process
            }
            await existing.process.stop()
        }
        let process = ACPProcess(
            spec: spec,
            idleTimeout: idleTimeout,
            handshakeTimeout: handshakeTimeout,
            authTimeout: authTimeout
        )
        entries[backendID] = Entry(spec: spec, process: process)
        return process
    }

    /// Stops and removes any running ACP subprocess for `backendID`.
    public func stop(backendID: String) async {
        guard let entry = entries.removeValue(forKey: backendID) else { return }
        await entry.process.stop()
    }

    /// Stops all warm ACP subprocesses (called on app termination).
    public func stopAll() async {
        let current = entries
        entries.removeAll()
        for entry in current.values {
            await entry.process.stop()
        }
    }

    /// Synchronously sends SIGTERM to every running ACP child process without awaiting actors.
    /// Safe to call from `NSApplicationDelegate.applicationWillTerminate`.
    public static func terminateAllSynchronously() {
        ActiveACPProcesses.shared.terminateAll()
    }

    /// Stops any running ACP subprocess whose Backend was removed or whose launch command changed.
    public func sync(with configs: [BackendConfig], searchDirectories: [String]? = nil) async {
        let acpConfigs = Dictionary(uniqueKeysWithValues: configs.filter { $0.type == .acp }.map { ($0.id, $0) })
        let ids = Array(entries.keys)
        for id in ids {
            guard let config = acpConfigs[id], let settings = config.acp,
                  let executable = ACPDiscovery.locateExecutable(for: settings, searchDirectories: searchDirectories) else {
                await stop(backendID: id)
                continue
            }
            let spec = ACPLaunchSpec(
                executable: executable,
                arguments: settings.effectiveArguments,
                preferredAuthMethodID: settings.preset.preferredAuthMethodID
            )
            if entries[id]?.spec != spec {
                await stop(backendID: id)
            }
        }
    }
}

/// One long-lived ACP JSON-RPC 2.0 child process communicating over stdio.
///
/// Runs in an isolated empty scratch directory, advertises zero client filesystem/terminal
/// capabilities, and automatically denies any server-initiated tool or permission request.
actor ACPProcess {
    private let spec: ACPLaunchSpec
    private let idleTimeout: Duration
    private let handshakeTimeout: Duration
    private let authTimeout: Duration

    private var process: Process?
    private var generation = UUID()
    private var scratch: URL?
    private var writer = DispatchQueue(label: "Kandong.ACP.stdin")
    private var stdin: FileHandle?
    private var buffer = Data()
    private var nextID = 1
    private var pending: [Int: CheckedContinuation<JSONValue, Error>] = [:]
    private var sessionHandlers: [String: @Sendable (ACPTurnEvent) -> Void] = [:]
    private var stderrTail = ""
    private var reader: Task<Void, Never>?
    private var idleTask: Task<Void, Never>?
    private var activeUses = 0
    private var startupWaiters: [UUID: CheckedContinuation<ACPCapabilities, Error>] = [:]
    private var initialized = false
    private var cachedCapabilities: ACPCapabilities?
    private var initInfo: InitInfo?

    private struct InitInfo: Sendable {
        var agentName: String?
        var supportsImages: Bool
        var supportsSessionClose: Bool
    }

    init(
        spec: ACPLaunchSpec,
        idleTimeout: Duration = .seconds(300),
        handshakeTimeout: Duration = .seconds(10),
        authTimeout: Duration = .seconds(3)
    ) {
        self.spec = spec
        self.idleTimeout = idleTimeout
        self.handshakeTimeout = handshakeTimeout
        self.authTimeout = authTimeout
    }

    /// Whether the child process is currently running (used by tests).
    var isRunning: Bool {
        process?.isRunning == true
    }

    /// Reuses a successful probe unless the caller explicitly requests a fresh session.
    func probe(preset: ACPPreset, refresh: Bool = false) async throws -> ACPCapabilities {
        beginUse()
        defer { endUse() }
        return try await ensureStartedAndProbed(preset: preset, forceSessionProbe: refresh)
    }

    /// Returns cached capabilities if already probed, otherwise runs a probe.
    func capabilities(preset: ACPPreset) async throws -> ACPCapabilities {
        if let cachedCapabilities, initialized, process?.isRunning == true {
            return cachedCapabilities
        }
        return try await probe(preset: preset)
    }

    /// Runs a single isolated ACP session turn and streams text deltas and thinking notifications.
    func runPrompt(
        preset: ACPPreset,
        model: String,
        thoughtLevel: String,
        contentBlocks: [JSONValue],
        onEvent: @escaping @Sendable (ACPTurnEvent) -> Void
    ) async throws -> String {
        beginUse()
        defer { endUse() }

        let caps = try await ensureStartedAndProbed(preset: preset, forceSessionProbe: false)
        try Task.checkCancellation()
        let turn = generation
        let sessionResult = try await createSession(preset: preset, allowAuthRetry: true)
        let sessionCaps = Self.parseSessionCapabilities(sessionResult, initInfo: initInfo)

        guard let sessionID = sessionResult["sessionId"]?.string, !sessionID.isEmpty else {
            throw BackendError.badResponse("ACP server returned no sessionId.")
        }

        // Always clean up the ephemeral session so Lookups never share conversation state.
        let closeSupported = sessionCaps.supportsSessionClose || caps.supportsSessionClose
        defer {
            if generation == turn {
                sessionHandlers.removeValue(forKey: sessionID)
                if closeSupported {
                    Task { [weak self] in
                        try? await self?.closeSession(sessionID, generation: turn)
                    }
                }
            }
        }

        // Apply model selection if requested; refresh config options returned by the server.
        var activeCaps = sessionCaps
        if !model.isEmpty {
            if let modelConfigID = activeCaps.modelConfigID {
                let updated = try await setConfigOption(sessionID: sessionID, configID: modelConfigID, value: model)
                if let parsed = Self.parseConfigOptions(updated["configOptions"], into: activeCaps) {
                    activeCaps = parsed
                }
            } else {
                _ = try await request("session/set_model", [
                    "sessionId": .string(sessionID),
                    "modelId": .string(model),
                ], timeout: handshakeTimeout)
            }
        }

        // Apply per-task Thinking if the server exposes `thought_level`.
        if !thoughtLevel.isEmpty, let thoughtConfigID = activeCaps.thoughtConfigID, !activeCaps.thoughtLevels.isEmpty {
            let resolved = Self.resolveThoughtLevel(thoughtLevel, allowed: activeCaps.thoughtLevels.map(\.id))
            if !resolved.isEmpty {
                let updated = try await setConfigOption(sessionID: sessionID, configID: thoughtConfigID, value: resolved)
                if let parsed = Self.parseConfigOptions(updated["configOptions"], into: activeCaps) {
                    activeCaps = parsed
                }
            }
        }

        try await restrictToolsBestEffort(sessionID: sessionID, capabilities: activeCaps)
        try Task.checkCancellation()
        guard generation == turn else { throw ACPError.processExited("ACP server stopped.") }
        cachedCapabilities = activeCaps
        onEvent(.answering(model: activeCaps.currentModelID))
        sessionHandlers[sessionID] = onEvent
        let response = try await request("session/prompt", [
            "sessionId": .string(sessionID),
            "prompt": .array(contentBlocks),
        ], timeout: nil)

        return response["stopReason"]?.string ?? "end_turn"
    }

    /// Sends an ACP `session/cancel` notification for an in-flight session.
    private func sendCancel(sessionID: String) {
        try? send([
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": ["sessionId": .string(sessionID)],
        ])
    }

    /// Terminates the child process and fails any in-flight requests.
    func stop() {
        stop(failingWith: ACPError.processExited("ACP server stopped."))
    }

    private func stop(failingWith error: Error) {
        generation = UUID()
        scratch = nil
        cachedCapabilities = nil
        finishStartup(.failure(error))
        idleTask?.cancel()
        idleTask = nil
        initialized = false
        initInfo = nil
        if let process {
            ActiveACPProcesses.shared.unregister(process)
            if process.isRunning {
                process.terminate()
            }
        }
        process = nil
        stdin = nil
        reader?.cancel()
        reader = nil
        buffer = Data()
        sessionHandlers.removeAll()
        failAll(error)
    }

    // MARK: Startup & Session helpers

    private func beginUse() {
        activeUses += 1
        idleTask?.cancel()
        idleTask = nil
    }

    private func endUse() {
        activeUses = max(0, activeUses - 1)
        guard activeUses == 0, process?.isRunning == true else { return }
        let timeout = idleTimeout
        idleTask?.cancel()
        idleTask = Task { [weak self] in
            try? await Task.sleep(for: timeout)
            guard !Task.isCancelled else { return }
            await self?.stopIfIdle()
        }
    }

    private func stopIfIdle() {
        guard !Task.isCancelled, activeUses == 0 else { return }
        stop()
    }

    private func ensureStartedAndProbed(preset: ACPPreset, forceSessionProbe: Bool) async throws -> ACPCapabilities {
        if initialized, process?.isRunning == true {
            if !forceSessionProbe, let cachedCapabilities {
                return cachedCapabilities
            }
            cachedCapabilities = nil
            return try await probeSession(preset: preset)
        }

        // Each caller can stop waiting independently, even during a shared cold start.
        let token = UUID()
        return try await withTaskCancellationHandler {
            try Task.checkCancellation()
            return try await withCheckedThrowingContinuation { waiter in
                if startupWaiters.isEmpty {
                    stop()
                    do { try launch() } catch {
                        waiter.resume(throwing: error)
                        return
                    }
                    let launchID = generation
                    Task { await self.startAndProbe(preset: preset, launchID: launchID) }
                }
                startupWaiters[token] = waiter
            }
        } onCancel: {
            Task { await self.cancelStartupWaiter(token) }
        }
    }

    private func cancelStartupWaiter(_ token: UUID) {
        guard let waiter = startupWaiters.removeValue(forKey: token) else { return }
        waiter.resume(throwing: CancellationError())
        if startupWaiters.isEmpty { stop() }
    }

    private func finishStartup(_ result: Result<ACPCapabilities, Error>) {
        let waiters = startupWaiters
        startupWaiters.removeAll()
        for waiter in waiters.values { waiter.resume(with: result) }
    }

    private func startAndProbe(preset: ACPPreset, launchID: UUID) async {
        guard generation == launchID else { return }
        do {
            let caps = try await initialize(preset: preset)
            guard generation == launchID else { return }
            initialized = true
            finishStartup(.success(caps))
        } catch {
            guard generation == launchID else { return }
            stop(failingWith: error)
        }
    }

    private func initialize(preset: ACPPreset) async throws -> ACPCapabilities {
        let initResult = try await request("initialize", [
            "protocolVersion": 1,
            "clientCapabilities": [
                "_meta": ["parameterizedModelPicker": true],
            ],
            "clientInfo": ["name": "kandong", "version": "1.0"],
        ], timeout: handshakeTimeout)

        let agentCaps = initResult["agentCapabilities"]
        let promptCaps = agentCaps?["promptCapabilities"]
        let sessionCaps = agentCaps?["sessionCapabilities"] ?? agentCaps?["session_capabilities"]
        initInfo = InitInfo(
            agentName: initResult["agentInfo"]?["name"]?.string,
            supportsImages: promptCaps?["image"]?.bool ?? false,
            supportsSessionClose: sessionCaps?["close"] != nil
        )
        return try await probeSession(preset: preset)
    }

    private func probeSession(preset: ACPPreset) async throws -> ACPCapabilities {
        let session = try await createSession(preset: preset, allowAuthRetry: true)
        let caps = Self.parseSessionCapabilities(session, initInfo: initInfo)
        guard let id = session["sessionId"]?.string, !id.isEmpty else {
            throw BackendError.badResponse("ACP server returned no sessionId.")
        }
        let launchID = generation
        defer {
            if caps.supportsSessionClose {
                Task { try? await self.closeSession(id, generation: launchID) }
            }
        }
        guard generation == launchID else { throw ACPError.processExited("ACP server stopped.") }
        cachedCapabilities = caps
        return caps
    }

    /// Best-effort session-level tool lockdown when advertised by the server (e.g. Cursor's Ask
    /// mode or a custom `tools: none` selector). Stock Antigravity, Cursor and Grok Build do not
    /// advertise a `tools` selector, so missing, rejected or ignored options never block Lookups.
    /// Only cancellation is thrown.
    private func restrictToolsBestEffort(sessionID: String, capabilities: ACPCapabilities) async throws {
        var caps = capabilities
        if let ask = caps.readOnlyModeID {
            if let id = caps.modeConfigID {
                // Selecting Ask can add or remove other options; the reply lists them all.
                if let updated = try? await setConfigOption(sessionID: sessionID, configID: id, value: ask),
                   let parsed = Self.parseConfigOptions(updated["configOptions"], into: caps) {
                    caps = parsed
                }
            } else {
                _ = try? await request("session/set_mode", [
                    "sessionId": .string(sessionID), "modeId": .string(ask),
                ], timeout: handshakeTimeout)
            }
            try Task.checkCancellation()
        }
        if caps.canDisableTools {
            _ = try? await setConfigOption(sessionID: sessionID, configID: "tools", value: "none")
        }
    }

    private func createSession(preset: ACPPreset, allowAuthRetry: Bool) async throws -> JSONValue {
        guard let scratch else { throw ACPError.processExited("ACP server stopped.") }
        do {
            return try await request("session/new", [
                "cwd": .string(scratch.path),
                "mcpServers": .array([]),
            ], timeout: handshakeTimeout)
        } catch let error as ACPError {
            guard case .rpc(let code, let message) = error, Self.isAuthError(code: code, message: message) else {
                throw error
            }
            if allowAuthRetry, let methodID = spec.preferredAuthMethodID {
                do {
                    _ = try await request("authenticate", ["methodId": .string(methodID)], timeout: authTimeout)
                    return try await createSession(preset: preset, allowAuthRetry: false)
                } catch {
                    try Task.checkCancellation()
                    throw ACPError.notAuthenticated(preset: preset, detail: message)
                }
            }
            throw ACPError.notAuthenticated(preset: preset, detail: message)
        }
    }

    private func setConfigOption(sessionID: String, configID: String, value: String) async throws -> JSONValue {
        try await request("session/set_config_option", [
            "sessionId": .string(sessionID),
            "configId": .string(configID),
            "value": .string(value),
        ], timeout: handshakeTimeout)
    }

    private func closeSession(_ sessionID: String, generation expected: UUID) async throws {
        guard expected == generation else { return }
        _ = try await request("session/close", ["sessionId": .string(sessionID)], timeout: .seconds(3))
    }

    // MARK: Subprocess & JSON-RPC transport

    private func launch() throws {
        let scratch = try Self.scratchDirectory()
        let launchID = generation
        writer = DispatchQueue(label: "Kandong.ACP.stdin")
        let child = Process()
        child.executableURL = spec.executable
        child.arguments = spec.arguments
        var environment = ProcessInfo.processInfo.environment
        environment["PATH"] = ACPDiscovery.searchPath
        child.environment = environment
        child.currentDirectoryURL = scratch

        let input = Pipe(), output = Pipe(), errors = Pipe()
        // A server that exits or closes stdin must fail our next write with EPIPE (handled in `send`),
        // not raise SIGPIPE, which would kill Kandong.
        _ = fcntl(input.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
        child.standardInput = input
        child.standardOutput = output
        child.standardError = errors

        stderrTail = ""
        buffer = Data()

        let (chunks, sink) = AsyncStream.makeStream(of: Data.self)
        output.fileHandleForReading.readabilityHandler = { handle in
            let data = handle.availableData
            if data.isEmpty {
                handle.readabilityHandler = nil
                sink.finish()
            } else {
                sink.yield(data)
            }
        }
        errors.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            if data.isEmpty {
                handle.readabilityHandler = nil
            } else if let text = String(data: data, encoding: .utf8) {
                Task { await self?.recordStderr(text, launchID: launchID) }
            }
        }
        child.terminationHandler = { [weak self] proc in
            try? FileManager.default.removeItem(at: scratch)
            let status = proc.terminationStatus
            Task {
                try? await Task.sleep(for: .seconds(1))
                await self?.handleExit(status: status, launchID: launchID)
            }
        }

        do {
            try child.run()
        } catch {
            output.fileHandleForReading.readabilityHandler = nil
            errors.fileHandleForReading.readabilityHandler = nil
            sink.finish()
            try? FileManager.default.removeItem(at: scratch)
            throw ACPError.processExited("Couldn't launch \(spec.executable.lastPathComponent): \(error.localizedDescription)")
        }

        self.scratch = scratch
        self.process = child
        ActiveACPProcesses.shared.register(child)
        self.stdin = input.fileHandleForWriting
        self.reader = Task { [weak self] in
            for await chunk in chunks {
                await self?.receive(chunk, launchID: launchID)
            }
            await self?.handleStdoutClosed(launchID: launchID)
        }
    }

    private func recordStderr(_ text: String, launchID: UUID) {
        guard generation == launchID else { return }
        stderrTail += text
        if stderrTail.count > 4000 {
            stderrTail = String(stderrTail.suffix(4000))
        }
    }

    private func receive(_ data: Data, launchID: UUID) {
        guard generation == launchID else { return }
        buffer.append(data)
        while let newline = buffer.firstIndex(of: 0x0A) {
            let line = buffer.prefix(upTo: newline)
            buffer.removeSubrange(buffer.startIndex...newline)
            handleLine(Data(line))
        }
    }

    private func handleLine(_ data: Data) {
        guard let raw = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty, raw.first == "{" else {
            return
        }
        guard let message = try? JSONDecoder().decode(JSONValue.self, from: Data(raw.utf8)) else {
            return
        }

        let hasID = message["id"] != nil && message["id"]?.isNull != true
        let method = message["method"]?.string

        if hasID, let method {
            // Server-initiated RPC request: deny all permissions and reject all tool/fs/terminal calls.
            handleServerRequest(id: message["id"]!, method: method, params: message["params"])
        } else if hasID {
            handleResponse(message)
        } else if let method {
            handleNotification(method: method, params: message["params"])
        }
    }

    private func handleResponse(_ message: JSONValue) {
        guard let id = message["id"]?.intValue, let continuation = pending.removeValue(forKey: id) else { return }
        if let error = message["error"] {
            let code = error["code"]?.intValue ?? -1
            let baseMessage = error["message"]?.string ?? "ACP error \(code)"
            let detail = error["data"]?["message"]?.string
            let fullMessage = (detail != nil && detail != baseMessage) ? detail! : baseMessage
            continuation.resume(throwing: ACPError.rpc(code: code, message: fullMessage))
        } else {
            continuation.resume(returning: message["result"] ?? .null)
        }
    }

    private func handleServerRequest(id: JSONValue, method: String, params: JSONValue?) {
        if method == "session/request_permission" {
            let outcome = Self.denyPermissionResult(from: params)
            try? send(["jsonrpc": "2.0", "id": id, "result": outcome])
        } else {
            try? send([
                "jsonrpc": "2.0",
                "id": id,
                "error": [
                    "code": -32601,
                    "message": "Tool access is disabled by Kandong.",
                ],
            ])
        }
    }

    private func handleNotification(method: String, params: JSONValue?) {
        guard method == "session/update", let params else { return }
        guard let sessionID = params["sessionId"]?.string ?? params["session_id"]?.string,
              let handler = sessionHandlers[sessionID],
              let update = params["update"] else { return }

        let kind = update["sessionUpdate"]?.string ?? update["type"]?.string ?? ""
        switch kind {
        case "agent_message_chunk":
            if let text = Self.extractText(from: update["content"]), !text.isEmpty {
                handler(.text(text))
            }
        case "agent_thought_chunk":
            handler(.thought)
        default:
            break
        }
    }

    private func handleStdoutClosed(launchID: UUID) {
        guard generation == launchID else { return }
        let status = process?.isRunning == false ? process?.terminationStatus : nil
        handleExit(status: status, launchID: launchID)
    }

    private func handleExit(status: Int32?, launchID: UUID) {
        guard generation == launchID else { return }
        let tail = stderrTail.trimmingCharacters(in: .whitespacesAndNewlines)
        let summary: String
        if !tail.isEmpty {
            summary = "ACP server exited: \(tail.prefix(300))"
        } else if let status {
            summary = "ACP server exited with status \(status)."
        } else {
            summary = "ACP server closed unexpectedly."
        }
        stop(failingWith: ACPError.processExited(summary))
    }

    private func request(_ method: String, _ params: JSONValue, timeout: Duration?) async throws -> JSONValue {
        let id = nextID
        nextID += 1

        var timeoutTask: Task<Void, Never>?
        if let timeout {
            timeoutTask = Task { [weak self] in
                try? await Task.sleep(for: timeout)
                guard !Task.isCancelled else { return }
                await self?.timeoutRequest(id: id)
            }
        }
        defer { timeoutTask?.cancel() }

        let launchID = generation
        let response: JSONValue = try await withTaskCancellationHandler {
            try Task.checkCancellation()
            return try await withCheckedThrowingContinuation { continuation in
                pending[id] = continuation
                do {
                    try send([
                        "jsonrpc": "2.0",
                        "id": .number(Double(id)),
                        "method": .string(method),
                        "params": params,
                    ])
                } catch {
                    pending.removeValue(forKey: id)?.resume(throwing: error)
                }
            }
        } onCancel: {
            Task { await self.cancelRequest(id, session: method == "session/prompt" ? params["sessionId"]?.string : nil) }
        }
        guard generation == launchID else { throw ACPError.processExited("ACP server stopped.") }
        try Task.checkCancellation()
        return response
    }

    private func cancelRequest(_ id: Int, session: String?) {
        guard let waiter = pending.removeValue(forKey: id) else { return }
        waiter.resume(throwing: CancellationError())
        if let session { sendCancel(sessionID: session) }
    }

    private func timeoutRequest(id: Int) {
        guard let continuation = pending.removeValue(forKey: id) else { return }
        continuation.resume(throwing: ACPError.handshakeTimedOut)
    }

    private func send(_ object: JSONValue) throws {
        guard let stdin else { throw ACPError.processExited("ACP server is not running.") }
        var data = try JSONEncoder().encode(object)
        data.append(0x0A)
        // A server that stops reading stdin must not block the actor's cancellation handlers.
        let launchID = generation
        writer.async { [weak self, data] in
            do { try stdin.write(contentsOf: data) }
            catch { Task { await self?.handleExit(status: nil, launchID: launchID) } }
        }
    }

    private func failAll(_ error: Error) {
        let waiting = pending
        pending.removeAll()
        for continuation in waiting.values {
            continuation.resume(throwing: error)
        }
    }

    // MARK: Parsing & Isolation helpers

    static func scratchDirectory(in root: URL = FileManager.default.temporaryDirectory) throws -> URL {
        let dir = root.appendingPathComponent("kandong-acp-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(
            at: dir, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700]
        )
        return dir
    }

    static func denyPermissionResult(from params: JSONValue?) -> JSONValue {
        if case .array(let options)? = params?["options"] {
            let reject = options.first {
                let kind = $0["kind"]?.string ?? ""
                return kind == "reject_once" || kind == "reject_always"
            }
            if let optionID = reject?["optionId"]?.string ?? reject?["id"]?.string {
                return [
                    "outcome": [
                        "outcome": "selected",
                        "optionId": .string(optionID),
                    ],
                ]
            }
        }
        return ["outcome": ["outcome": "cancelled"]]
    }

    static func extractText(from content: JSONValue?) -> String? {
        guard let content else { return nil }
        switch content {
        case .string(let s):
            return s
        case .object:
            let type = content["type"]?.string
            if type == nil || type == "text" {
                return content["text"]?.string
            }
            return nil
        case .array(let items):
            let parts = items.compactMap { extractText(from: $0) }
            return parts.isEmpty ? nil : parts.joined()
        default:
            return nil
        }
    }

    static func isAuthError(code: Int, message: String) -> Bool {
        if code == -32000 { return true }
        let lower = message.lowercased()
        let markers = [
            "authentication required", "not authenticated", "not logged in",
            "unauthorized", "login required", "please run", "sign in",
            "credentials", "unauthenticated",
        ]
        return markers.contains { lower.contains($0) }
    }

    private static func parseSessionCapabilities(_ session: JSONValue, initInfo: InitInfo?) -> ACPCapabilities {
        var caps = ACPCapabilities(
            agentName: initInfo?.agentName,
            supportsImages: initInfo?.supportsImages ?? false,
            supportsSessionClose: initInfo?.supportsSessionClose ?? false
        )

        if let parsed = parseConfigOptions(session["configOptions"], into: caps) {
            caps = parsed
        }

        // Fall back to legacy `models.availableModels` if `configOptions` didn't provide a model picker.
        if caps.models.isEmpty, case .array(let available)? = session["models"]?["availableModels"] {
            caps.models = available.compactMap { item in
                guard let id = item["modelId"]?.string, !id.isEmpty else { return nil }
                return ACPSelectOption(id: id, name: item["name"]?.string ?? id)
            }
            caps.currentModelID = session["models"]?["currentModelId"]?.string
        }

        // Look for read-only "ask" mode in `modes.availableModes` if not already found in `configOptions`.
        if caps.readOnlyModeID == nil, case .array(let modes)? = session["modes"]?["availableModes"] {
            if let ask = modes.first(where: { ($0["id"]?.string ?? "").lowercased() == "ask" }),
               let id = ask["id"]?.string {
                caps.readOnlyModeID = id
            }
        }

        return caps
    }

    /// ACP always sends the complete option list, so a selector it omits is no longer available.
    /// Values that came from legacy `models` / `modes` fields are kept.
    static func parseConfigOptions(_ configOptions: JSONValue?, into base: ACPCapabilities) -> ACPCapabilities? {
        guard case .array(let list)? = configOptions else { return nil }
        var caps = base
        caps.canDisableTools = false
        if base.modelConfigID != nil {
            caps.models = []
            caps.modelConfigID = nil
            caps.currentModelID = nil
        }
        if base.thoughtConfigID != nil {
            caps.thoughtLevels = []
            caps.thoughtConfigID = nil
            caps.currentThoughtLevel = nil
        }
        if base.modeConfigID != nil {
            caps.readOnlyModeID = nil
            caps.modeConfigID = nil
        }

        for option in list {
            guard let id = option["id"]?.string else { continue }
            let category = (option["category"]?.string ?? "").lowercased()
            let lowerID = id.lowercased()
            let current = option["currentValue"]?.string
            let choices = flattenOptions(option["options"])

            if id == "tools" {
                caps.canDisableTools = choices.contains { $0.id == "none" }
            } else if category == "model" || lowerID == "model" {
                if !choices.isEmpty {
                    caps.models = choices
                    caps.modelConfigID = id
                    caps.currentModelID = current
                }
            } else if category == "thought_level"
                        || ["thought_level", "reasoning_effort", "effort", "thinking"].contains(lowerID) {
                if !choices.isEmpty {
                    caps.thoughtLevels = choices
                    caps.thoughtConfigID = id
                    caps.currentThoughtLevel = current
                }
            } else if category == "mode" || lowerID == "mode" {
                if let ask = choices.first(where: { $0.id.lowercased() == "ask" }) {
                    caps.readOnlyModeID = ask.id
                    caps.modeConfigID = id
                }
            }
        }
        return caps
    }

    private static func flattenOptions(_ raw: JSONValue?) -> [ACPSelectOption] {
        guard case .array(let items)? = raw else { return [] }
        var out: [ACPSelectOption] = []
        for item in items {
            if case .array(let nested)? = item["options"] {
                out.append(contentsOf: flattenOptions(.array(nested)))
            } else if let value = item["value"]?.string, !value.isEmpty {
                out.append(ACPSelectOption(id: value, name: item["name"]?.string ?? value))
            }
        }
        return out
    }

    /// Maps Kandong's Thinking level (`off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`) onto an
    /// ACP server's advertised `thought_level` values.
    static func resolveThoughtLevel(_ wanted: String, allowed: [String]) -> String {
        guard !wanted.isEmpty, !allowed.isEmpty else { return "" }
        if allowed.contains(wanted) { return wanted }
        if wanted == "off", allowed.contains("none") { return "none" }
        if wanted == "none", allowed.contains("off") { return "off" }

        let ranks: [String: Int] = [
            "off": 0, "none": 0, "minimal": 1, "low": 2,
            "medium": 3, "high": 4, "xhigh": 5, "max": 6,
        ]
        guard let wantedRank = ranks[wanted.lowercased()] else {
            return Reasoning.resolve(wanted, allowed: allowed)
        }
        let ranked = allowed.compactMap { level -> (String, Int)? in
            guard let r = ranks[level.lowercased()] else { return nil }
            return (level, r)
        }.sorted { $0.1 < $1.1 }

        if let best = ranked.last(where: { $0.1 <= wantedRank }) {
            return best.0
        }
        return ranked.first?.0 ?? allowed[0]
    }
}

private extension JSONValue {
    var intValue: Int? {
        guard case .number(let n) = self else { return nil }
        return Int(exactly: n)
    }
}

/// Thread-safe registry of live ACP `Process` instances so `applicationWillTerminate` can terminate
/// children synchronously without spinning a runloop or deadlocking on an actor.
private final class ActiveACPProcesses: @unchecked Sendable {
    static let shared = ActiveACPProcesses()
    private let lock = NSLock()
    private var processes: [ObjectIdentifier: Process] = [:]

    func register(_ process: Process) {
        lock.withLock { processes[ObjectIdentifier(process)] = process }
    }

    func unregister(_ process: Process) {
        lock.withLock { _ = processes.removeValue(forKey: ObjectIdentifier(process)) }
    }

    func terminateAll() {
        let live = lock.withLock { () -> [Process] in
            let all = Array(processes.values)
            processes.removeAll()
            return all
        }
        for process in live where process.isRunning {
            process.terminate()
        }
    }
}
