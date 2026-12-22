import Foundation

/// A Backend that drives a user-installed coding agent CLI over the Agent Client Protocol (ACP).
public struct ACPBackend: AIBackend {
    public let configID: String
    public let name: String
    public let settings: ACPSettings
    public let readingMode: ReadingMode
    private let pool: ACPProcessPool
    private let searchDirectories: [String]?
    private let deadlineOverride: Duration?

    public init(
        config: BackendConfig,
        pool: ACPProcessPool = .shared,
        searchDirectories: [String]? = nil,
        deadlineOverride: Duration? = nil
    ) {
        self.configID = config.id
        self.name = config.name
        self.settings = config.acp ?? ACPSettings(preset: .other)
        self.readingMode = config.readingMode
        self.pool = pool
        self.searchDirectories = searchDirectories
        self.deadlineOverride = deadlineOverride
    }

    public var label: String {
        settings.model.isEmpty ? name : "\(name) · \(settings.model)"
    }

    /// Resolves the CLI executable on disk without spawning it.
    public func resolvedExecutable() -> URL? {
        ACPDiscovery.locateExecutable(for: settings, searchDirectories: searchDirectories)
    }

    /// Probes the ACP server for login readiness, models, thinking options, and image capability.
    public func capabilities(refresh: Bool = false) async throws -> ACPCapabilities {
        let spec = try launchSpec()
        let process = await pool.process(for: configID, spec: spec)
        return try await process.probe(preset: settings.preset, refresh: refresh)
    }

    public func supportsImages() async -> Bool {
        switch settings.vision {
        case .yes: return true
        case .no: return false
        case .auto:
            guard let spec = try? launchSpec() else { return false }
            let process = await pool.process(for: configID, spec: spec)
            return (try? await process.capabilities(preset: settings.preset).supportsImages) ?? false
        }
    }

    public func answeringModel(for task: AITask) async -> AnsweringModel? {
        guard let spec = try? launchSpec() else { return nil }
        var model = settings.model
        if model.isEmpty {
            // The agent's own default, which may have been changed outside Kandong since the last session.
            guard let current = try? await capabilities(refresh: true).currentModelID, !current.isEmpty else { return nil }
            model = current
        }
        return AnsweringModel("acp", spec.executable.path, spec.arguments.joined(separator: " "), model, settings.reasoning[task],
                              found: settings.model.isEmpty ? model : nil)
    }

    public func status() async -> BackendStatus {
        await status(refresh: false)
    }

    public func status(refresh: Bool) async -> BackendStatus {
        guard let spec = try? launchSpec() else {
            return notInstalledStatus()
        }
        let process = await pool.process(for: configID, spec: spec)
        do {
            let caps = try await process.probe(preset: settings.preset, refresh: refresh)
            let chosenModelName: String? = {
                if !settings.model.isEmpty {
                    return caps.models.first(where: { $0.id == settings.model })?.name ?? settings.model
                }
                if let current = caps.currentModelID {
                    return caps.models.first(where: { $0.id == current })?.name ?? current
                }
                return caps.agentName
            }()
            return .ready(chosenModelName ?? "")
        } catch let error as ACPError {
            return status(for: error)
        } catch {
            return .unavailable(error.localizedDescription)
        }
    }

    public func respond(to request: AIRequest) -> AsyncThrowingStream<String, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    let spec = try launchSpec()
                    let process = await pool.process(for: configID, spec: spec)
                    let contentBlocks = Self.promptBlocks(for: request)
                    let thoughtLevel = settings.reasoning[request.task]
                    let deadline = deadlineOverride ?? .seconds(OpenAICompatibleBackend.deadline(for: request))

                    let state = StreamState(source: request.user, onThinking: request.onThinking)
                    let backendLabel = label

                    let stopReason: String = try await withThrowingTaskGroup(of: String.self) { group in
                        group.addTask {
                            try await process.runPrompt(
                                preset: settings.preset,
                                model: settings.model,
                                thoughtLevel: thoughtLevel,
                                contentBlocks: contentBlocks
                            ) { event in
                                switch event {
                                case .text(let delta):
                                    if state.append(delta) {
                                        continuation.yield(delta)
                                    }
                                case .answering(let model):
                                    state.model = model
                                case .thought:
                                    state.markThinking()
                                }
                            }
                        }
                        group.addTask {
                            try await Task.sleep(for: deadline)
                            let seconds = max(1, Int(deadline.components.seconds))
                            throw BackendError.timedOut(name: backendLabel, seconds: seconds)
                        }
                        group.addTask {
                            while !Task.isCancelled {
                                if state.isRepeating {
                                    throw BackendError.repeating(name: backendLabel)
                                }
                                try await Task.sleep(for: .milliseconds(250))
                            }
                            throw CancellationError()
                        }

                        defer { group.cancelAll() }
                        return try await group.next()!
                    }

                    if state.isRepeating {
                        throw BackendError.repeating(name: backendLabel)
                    }

                    if stopReason == "refusal" {
                        throw BackendError.refused(name: backendLabel)
                    }
                    if stopReason == "max_tokens", request.schema != nil {
                        let text = Prompts.visibleText(state.accumulated)
                        if text.firstIndex(of: "{") == nil || text.lastIndex(of: "}") == nil {
                            throw BackendError.cutOff(name: backendLabel)
                        }
                    }

                    // The agent's default isn't forced on it (not every agent takes a model by name), so
                    // one that changed since it was looked up answers, but not for reuse.
                    if stopReason != "end_turn" || (request.model != nil && state.model != request.model) { request.onIncomplete?() }
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: mapError(error))
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    // MARK: Prompt framing & helpers

    /// Uniform prompt framing across all ACP servers (base ACP has no standard `system` field).
    static func promptBlocks(for request: AIRequest) -> [JSONValue] {
        var text = """
        Follow the instructions below strictly as a single self-contained response.
        Do not call any tools, read or write files, search the web, or run commands.
        Reply with only the requested output and no extra commentary.

        Instructions:
        \(request.system)

        \(request.user)
        """
        if request.schema != nil {
            text += "\n\nRespond with a single valid JSON object only."
        }

        var blocks: [JSONValue] = [["type": "text", "text": .string(text)]]
        if let image = request.image {
            blocks.append([
                "type": "image",
                "mimeType": "image/png",
                "data": .string(image.base64EncodedString()),
            ])
        }
        return blocks
    }

    private func launchSpec() throws -> ACPLaunchSpec {
        guard let executable = resolvedExecutable() else {
            throw ACPError.notInstalled(preset: settings.preset, command: settings.command)
        }
        return ACPLaunchSpec(
            executable: executable,
            arguments: settings.effectiveArguments,
            preferredAuthMethodID: settings.preset.preferredAuthMethodID
        )
    }

    private func notInstalledStatus() -> BackendStatus {
        let preset = settings.preset
        if preset == .other {
            let trimmed = settings.command.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty {
                return .needsSetup("Enter the command for your ACP agent.")
            }
            return .needsSetup("Couldn't find executable \"\(trimmed)\".")
        }
        let fix = preset.installURL.map { FixAction.openURL($0, label: "Install \(preset.displayName)") }
        return .needsSetup("\(preset.displayName) CLI isn't installed.", fix: fix)
    }

    private func status(for error: ACPError) -> BackendStatus {
        switch error {
        case .notInstalled:
            return notInstalledStatus()
        case .notAuthenticated(let preset, let detail):
            if let loginCommand = preset.loginCommand {
                return .needsSetup(
                    "Sign in to \(preset.displayName) in Terminal (`\(loginCommand)`).",
                    fix: .copyCommand(loginCommand, label: "Copy login command")
                )
            }
            return .needsSetup(detail?.isEmpty == false ? detail! : "Sign in to this ACP agent.")
        case .handshakeTimedOut:
            if let loginCommand = settings.preset.loginCommand {
                return .needsSetup(
                    "\(settings.preset.displayName) didn't respond. If you haven't signed in yet, run `\(loginCommand)` in Terminal.",
                    fix: .copyCommand(loginCommand, label: "Copy login command")
                )
            }
            return .unavailable(error.localizedDescription)
        case .rpc(_, let message):
            return .unavailable(message)
        case .processExited(let detail):
            return .unavailable(detail)
        }
    }

    private func mapError(_ error: Error) -> Error {
        if let backendError = error as? BackendError { return backendError }
        if error is CancellationError { return error }
        return BackendError.failed(error.localizedDescription)
    }
}

/// Thread-safe accumulator for streaming text, thinking notifications, and repetition detection.
private final class StreamState: @unchecked Sendable {
    private let lock = NSLock()
    private let source: String
    private let detector = RepetitionDetector()
    private let onThinking: (@Sendable () async -> Void)?
    private var notifiedThinking = false
    private var buffer = ""
    private var repeating = false
    private var answering: String?

    init(source: String, onThinking: (@Sendable () async -> Void)?) {
        self.source = source
        self.onThinking = onThinking
    }

    var accumulated: String {
        lock.withLock { buffer }
    }

    /// The model of the session that answers.
    var model: String? {
        get { lock.withLock { answering } }
        set { lock.withLock { answering = newValue } }
    }

    var isRepeating: Bool {
        lock.withLock { repeating }
    }

    func append(_ delta: String) -> Bool {
        lock.withLock {
            if repeating { return false }
            buffer += delta
            if buffer.count >= detector.minimumSpan,
               detector.isRepeating(Prompts.visibleText(buffer), source: source) {
                repeating = true
                return false
            }
            return true
        }
    }

    func markThinking() {
        let shouldFire = lock.withLock { () -> Bool in
            guard !notifiedThinking else { return false }
            notifiedThinking = true
            return true
        }
        guard shouldFire, let onThinking else { return }
        Task { await onThinking() }
    }
}
