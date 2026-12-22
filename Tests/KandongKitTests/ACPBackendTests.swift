import Foundation
import Testing
@testable import KandongKit

// Avoid competing for process launches and pipe readers during wall-clock assertions.
@Suite("ACP Backend", .serialized)
struct ACPBackendTests {
    private static var fakeServerScript: URL {
        Bundle.module.url(forResource: "fake_acp", withExtension: "py", subdirectory: "Fixtures")!
    }

    private func makeLogURL() -> URL {
        FileManager.default.temporaryDirectory
            .appendingPathComponent("kandong-acp-test-\(UUID().uuidString).jsonl")
    }

    private func readLog(_ url: URL) -> [[String: Any]] {
        guard let text = try? String(contentsOf: url, encoding: .utf8) else { return [] }
        return text.split(separator: "\n").compactMap { line in
            (try? JSONSerialization.jsonObject(with: Data(line.utf8))) as? [String: Any]
        }
    }

    private func makeFakeBackend(
        id: String = "acp-test",
        preset: ACPPreset = .other,
        mode: String = "normal",
        model: String = "",
        vision: VisionSupport = .auto,
        reasoning: ReasoningSettings = ACPPreset.defaultReasoning,
        pool: ACPProcessPool = ACPProcessPool(),
        logURL: URL? = nil,
        deadlineOverride: Duration? = nil
    ) -> ACPBackend {
        var args = [Self.fakeServerScript.path, "--mode", mode]
        if let logURL { args += ["--log", logURL.path] }
        let config = BackendConfig(
            id: id,
            name: preset == .other ? "Fake ACP" : preset.displayName,
            type: .acp,
            acp: ACPSettings(
                preset: preset,
                command: "/usr/bin/python3",
                arguments: args,
                model: model,
                vision: vision,
                reasoning: reasoning
            )
        )
        return ACPBackend(config: config, pool: pool, deadlineOverride: deadlineOverride)
    }

    // MARK: Settings, Presets & Discovery

    @Test func presetsAndCodableRoundTrip() throws {
        var settings = AppSettings()
        var antigravity = BackendConfig.acp(.antigravity, id: "agy-1")
        antigravity.acp?.model = "gemini-4-neon"
        antigravity.acp?.vision = .no
        antigravity.acp?.reasoning = ReasoningSettings(translate: "low", explain: "high")

        var custom = BackendConfig.acp(.other, id: "custom-acp", name: "Claude ACP",
                                       command: "/opt/bin/claude-agent-acp", arguments: ["--stdio", "--foo bar"])
        custom.acp?.vision = .yes

        settings.backends.append(contentsOf: [antigravity, custom])
        settings.defaultBackendID = antigravity.id
        // ACP Backends can never be the Local backend (⇧), even Other ACP agent.
        settings.localBackendID = custom.id

        #expect(!antigravity.isOnDevice)
        #expect(!custom.isOnDevice)
        #expect(antigravity.defaultReadingMode == .free)
        #expect(custom.defaultReadingMode == .free)
        #expect(!settings.localCandidates.contains(where: { $0.type == .acp }))

        let normalized = settings.normalized()
        #expect(normalized.localBackendID == BackendConfig.appleIntelligence.id)
        #expect(normalized.defaultBackendID == antigravity.id)

        let data = try JSONEncoder().encode(normalized)
        let decoded = try JSONDecoder().decode(AppSettings.self, from: data)
        let decodedAgy = try #require(decoded.backend(id: "agy-1"))
        #expect(decodedAgy.type == .acp)
        #expect(decodedAgy.acp?.preset == .antigravity)
        #expect(decodedAgy.acp?.model == "gemini-4-neon")
        #expect(decodedAgy.acp?.vision == .no)
        #expect(decodedAgy.acp?.reasoning == ReasoningSettings(translate: "low", explain: "high"))
        let args = try #require(decodedAgy.acp?.effectiveArguments)
        #expect(args.first == "--settings")
        #expect(args.suffix(2) == ["acp", "--include-default-customizations=false"])
        let policy = try JSONDecoder().decode([String: [String: [String]]].self, from: Data(args[1].utf8))
        #expect(policy["permissions"]?["deny"] == [
            "read_file(*)", "write_file(*)", "command(*)", "read_url(*)", "execute_url(*)", "mcp(*)",
        ])

        let decodedCustom = try #require(decoded.backend(id: "custom-acp"))
        #expect(decodedCustom.acp?.command == "/opt/bin/claude-agent-acp")
        #expect(decodedCustom.acp?.effectiveArguments == ["--stdio", "--foo bar"])
    }

    @Test func argumentParsingAndFormattingRoundTrip() {
        let parsed = ACPSettings.parseArguments(#"acp --stdio --flag "hello world" 'single arg' escaped\ space"#)
        #expect(parsed == ["acp", "--stdio", "--flag", "hello world", "single arg", "escaped space"])
        let formatted = ACPSettings.formatArguments(parsed)
        #expect(ACPSettings.parseArguments(formatted) == parsed)
    }

    @Test func discoveryFindsExecutablesInSearchDirectories() throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("kandong-discovery-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        func writeBin(_ name: String, executable: Bool = true) throws -> URL {
            let url = dir.appendingPathComponent(name)
            try "#!/bin/sh\nexit 0\n".write(to: url, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.posixPermissions: executable ? 0o755 : 0o644], ofItemAtPath: url.path)
            return url
        }

        let agy = try writeBin("agy")
        let cursor = try writeBin("cursor-agent")
        _ = try writeBin("grok", executable: false)

        let installed = ACPDiscovery.installedPresets(searchDirectories: [dir.path])
        #expect(installed[.antigravity] == agy)
        #expect(installed[.cursor] == cursor)
        #expect(installed[.grokBuild] == nil)

        // Explicit command override wins over preset fallback.
        let overrideSettings = ACPSettings(preset: .antigravity, command: cursor.path)
        #expect(ACPDiscovery.locateExecutable(for: overrideSettings, searchDirectories: [dir.path]) == cursor)
    }

    @Test func thoughtLevelResolutionHandlesOffNoneAndClamping() {
        #expect(ACPProcess.resolveThoughtLevel("off", allowed: ["none", "low", "high"]) == "none")
        #expect(ACPProcess.resolveThoughtLevel("off", allowed: ["low", "medium", "high"]) == "low")
        #expect(ACPProcess.resolveThoughtLevel("xhigh", allowed: ["low", "medium", "high"]) == "high")
        #expect(ACPProcess.resolveThoughtLevel("medium", allowed: ["low", "medium", "high"]) == "medium")
        #expect(ACPProcess.resolveThoughtLevel("", allowed: ["low", "high"]) == "")
    }

    // MARK: Protocol & Lifecycle against fake_acp.py

    @Test func statusCapabilitiesAndWarmSessionIsolation() async throws {
        let pool = ACPProcessPool(idleTimeout: .seconds(60))
        let logURL = makeLogURL()
        defer { try? FileManager.default.removeItem(at: logURL) }

        let backend = makeFakeBackend(
            model: "pro-model",
            reasoning: ReasoningSettings(translate: "off", explain: "high"),
            pool: pool,
            logURL: logURL
        )
        defer { Task { await pool.stopAll() } }

        let status = await backend.status()
        #expect(status == .ready("Pro Model"))
        #expect(await backend.supportsImages() == true)

        let thoughtFlag = FlagBox()
        var request = AIRequest(system: "Translate to English.", user: "你好", schema: Prompts.learnSchema, task: .translate)
        request.onThinking = { await thoughtFlag.set() }

        let reply1 = try await backend.complete(request)
        #expect(try Prompts.parseLearn(reply1).translation == "Hello world")
        #expect(await thoughtFlag.value == true)

        let reply2 = try await backend.complete(AIRequest(system: "Explain.", user: "你好", task: .explain))
        #expect(reply2.contains("Hello world"))

        // Brief pause so deferred `session/close` notifications flush to the log.
        try await Task.sleep(for: .milliseconds(100))

        let events = readLog(logURL)
        // Warm process: started only once across status + 2 Lookups!
        let starts = events.filter { ($0["event"] as? String) == "started" }
        #expect(starts.count == 1)
        let childPath = try #require(starts.first?["cwd"] as? String)
        let childDirectory = try FileManager.default.attributesOfItem(atPath: childPath)

        // Initialize advertised zero fs/terminal capabilities and enabled parameterizedModelPicker.
        let initEvent = try #require(events.first { ($0["method"] as? String) == "initialize" })
        let clientCaps = (initEvent["params"] as? [String: Any])?["clientCapabilities"] as? [String: Any]
        #expect(clientCaps?["fs"] == nil)
        #expect(clientCaps?["terminal"] == nil)
        let meta = clientCaps?["_meta"] as? [String: Any]
        #expect(meta?["parameterizedModelPicker"] as? Bool == true)

        // Every session/new used the isolated scratch directory and empty mcpServers.
        let newSessions = events.filter { ($0["method"] as? String) == "session/new" }
        #expect(newSessions.count == 3) // 1 probe + 2 prompts
        for event in newSessions {
            let params = event["params"] as? [String: Any]
            let cwd = params?["cwd"] as? String ?? ""
            let directory = try FileManager.default.attributesOfItem(atPath: cwd)
            #expect(directory[.systemFileNumber] as? NSNumber == childDirectory[.systemFileNumber] as? NSNumber)
            #expect((params?["mcpServers"] as? [Any])?.isEmpty == true)
        }

        // Read-only "ask" mode, model, and thought_level ("off" -> "none" for translate, "high" for explain) were applied.
        let configCalls = events.filter { ($0["method"] as? String) == "session/set_config_option" }
        let pairs = configCalls.compactMap { event -> (String, String)? in
            guard let p = event["params"] as? [String: Any],
                  let id = p["configId"] as? String, let v = p["value"] as? String else { return nil }
            return (id, v)
        }
        #expect(pairs.filter { $0 == ("tools", "none") }.count == 2)
        #expect(pairs.contains { $0 == ("mode", "ask") })
        #expect(pairs.contains { $0 == ("model", "pro-model") })
        #expect(pairs.contains { $0 == ("thought_level", "none") })
        #expect(pairs.contains { $0 == ("thought_level", "high") })

        // Sessions were closed cleanly after each turn.
        let closes = events.filter { ($0["method"] as? String) == "session/close" }
        #expect(closes.count == 3)
    }

    @Test func deniesPermissionAndRejectsServerToolRequests() async throws {
        let pool = ACPProcessPool(idleTimeout: .seconds(60))
        defer { Task { await pool.stopAll() } }

        // 1. Permission request must be denied with `reject_once`.
        let permLog = makeLogURL()
        defer { try? FileManager.default.removeItem(at: permLog) }
        let permBackend = makeFakeBackend(id: "perm", mode: "deny-permission", pool: pool, logURL: permLog)
        let permReply = try await permBackend.complete(AIRequest(system: "Translate", user: "测试"))
        #expect(permReply.contains("Hello world"))

        let permEvents = readLog(permLog)
        let permResponse = try #require(permEvents.first { ($0["event"] as? String) == "permission_reply" })
        let outcome = ((permResponse["reply"] as? [String: Any])?["result"] as? [String: Any])?["outcome"] as? [String: Any]
        #expect(outcome?["outcome"] as? String == "selected")
        #expect(outcome?["optionId"] as? String == "deny")

        // 2. Direct server-initiated tool/fs request must get JSON-RPC -32601 error.
        let toolLog = makeLogURL()
        defer { try? FileManager.default.removeItem(at: toolLog) }
        let toolBackend = makeFakeBackend(id: "tool", mode: "tool-call", pool: pool, logURL: toolLog)
        let toolReply = try await toolBackend.complete(AIRequest(system: "Translate", user: "测试"))
        #expect(toolReply.contains("Hello world"))

        let toolEvents = readLog(toolLog)
        let toolResponse = try #require(toolEvents.first { ($0["event"] as? String) == "tool_reply" })
        let errorObj = (toolResponse["reply"] as? [String: Any])?["error"] as? [String: Any]
        #expect(errorObj?["code"] as? Int == -32601)
    }

    @Test func sendsImageBlockAndRespectsVisionSupport() async throws {
        let pool = ACPProcessPool(idleTimeout: .seconds(60))
        defer { Task { await pool.stopAll() } }

        let logURL = makeLogURL()
        defer { try? FileManager.default.removeItem(at: logURL) }

        let visionBackend = makeFakeBackend(id: "img", mode: "normal", vision: .auto, pool: pool, logURL: logURL)
        #expect(await visionBackend.supportsImages() == true)

        let pngBytes = Data([0x89, 0x50, 0x4E, 0x47])
        let reply = try await visionBackend.complete(AIRequest(system: "Transcribe", user: "Read image", image: pngBytes))
        #expect(try Prompts.parseLearn(reply).translation == "Image text")

        let events = readLog(logURL)
        let promptEvent = try #require(events.first { ($0["method"] as? String) == "session/prompt" })
        let blocks = try #require((promptEvent["params"] as? [String: Any])?["prompt"] as? [[String: Any]])
        let imageBlock = try #require(blocks.first { ($0["type"] as? String) == "image" })
        #expect(imageBlock["mimeType"] as? String == "image/png")
        #expect(imageBlock["data"] as? String == pngBytes.base64EncodedString())

        // Server advertising `image: false` yields supportsImages == false in .auto, true in .yes, false in .no.
        let noImgAuto = makeFakeBackend(id: "noimg-auto", mode: "no-image", vision: .auto, pool: pool)
        let noImgYes = makeFakeBackend(id: "noimg-yes", mode: "no-image", vision: .yes, pool: pool)
        let imgNo = makeFakeBackend(id: "img-no", mode: "normal", vision: .no, pool: pool)
        #expect(await noImgAuto.supportsImages() == false)
        #expect(await noImgYes.supportsImages() == true)
        #expect(await imgNo.supportsImages() == false)
    }

    @Test func authRequiredAuthRetryAndHangingAuthTimeout() async throws {
        let pool = ACPProcessPool(idleTimeout: .seconds(60), handshakeTimeout: .seconds(5), authTimeout: .milliseconds(300))
        defer { Task { await pool.stopAll() } }

        let wrapperDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("kandong-acp-wrap-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: wrapperDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: wrapperDir) }

        func makeWrapper(name: String, mode: String) throws -> URL {
            let url = wrapperDir.appendingPathComponent(name)
            let script = """
            #!/bin/sh
            exec /usr/bin/python3 "\(Self.fakeServerScript.path)" --mode "\(mode)"
            """
            try script.write(to: url, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
            return url
        }

        // 1. Unauthenticated Antigravity -> needsSetup with copyable `agy login`.
        let agyWrapper = try makeWrapper(name: "agy-unauth", mode: "auth-required")
        let agyStatus = await ACPBackend(config: .acp(.antigravity, id: "agy-unauth", command: agyWrapper.path), pool: pool).status()
        #expect(agyStatus.fix == .copyCommand("agy login", label: "Copy login command"))

        // 2. Unauthenticated Other ACP agent -> needsSetup without preset login command.
        let unauthOther = makeFakeBackend(id: "other-unauth", preset: .other, mode: "auth-required", pool: pool)
        let unauthStatus = await unauthOther.status()
        if case .needsSetup(let msg, let fix) = unauthStatus {
            #expect(msg.lowercased().contains("auth") || msg.lowercased().contains("login"))
            #expect(fix == nil)
        } else {
            Issue.record("Expected needsSetup, got \(unauthStatus)")
        }

        // 3. Cursor-style `cursor_login` succeeds when `authenticate` returns OK.
        let okWrapper = try makeWrapper(name: "cursor-ok", mode: "auth-succeed")
        let okConfig = BackendConfig.acp(.cursor, id: "cursor-ok", command: okWrapper.path)
        let okBackend = ACPBackend(config: okConfig, pool: pool)
        let okStatus = await okBackend.status()
        #expect(okStatus == .ready("Fast Model"))

        // 4. Hanging `cursor_login` times out quickly and surfaces `agent login` fix action.
        let hangWrapper = try makeWrapper(name: "cursor-hang", mode: "auth-hang")
        let hangConfig = BackendConfig.acp(.cursor, id: "cursor-hang", command: hangWrapper.path)
        let hangBackend = ACPBackend(config: hangConfig, pool: pool)
        let hangStatus = await hangBackend.status()
        #expect(hangStatus.fix == .copyCommand("agent login", label: "Copy login command"))
    }

    @Test func cursorPresetTrustsItsScratchWorkspace() async throws {
        let pool = ACPProcessPool(idleTimeout: .seconds(60), handshakeTimeout: .seconds(5))
        defer { Task { await pool.stopAll() } }

        let wrapperDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("kandong-acp-wrap-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: wrapperDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: wrapperDir) }

        // Forwards the preset's launch arguments, so the fake sees exactly what Cursor's CLI would.
        let wrapper = wrapperDir.appendingPathComponent("agent")
        try """
        #!/bin/sh
        exec /usr/bin/python3 "\(Self.fakeServerScript.path)" --mode cursor-trust "$@"
        """.write(to: wrapper, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: wrapper.path)

        #expect(ACPPreset.cursor.defaultArguments == ["--trust", "acp"])
        let cursor = ACPBackend(config: .acp(.cursor, id: "cursor-trust", command: wrapper.path), pool: pool)
        #expect(await cursor.status() == .ready("Fast Model"))

        // Control: the same server launched as before (`acp` alone) refuses the scratch workspace.
        let untrusted = ACPBackend(
            config: .acp(.other, id: "cursor-untrusted", command: wrapper.path, arguments: ["acp"]),
            pool: pool
        )
        let status = await untrusted.status()
        #expect("\(status)".contains("Workspace Trust Required"), "\(status)")
    }

    @Test func writingToAServerThatStoppedReadingDoesNotRaiseSIGPIPE() async {
        let pool = ACPProcessPool(idleTimeout: .seconds(60), handshakeTimeout: .seconds(1))
        defer { Task { await pool.stopAll() } }
        // The fake closes stdin after `session/new`; without F_SETNOSIGPIPE the client's next
        // write (the best-effort Ask-mode request) kills the whole test process.
        let backend = makeFakeBackend(id: "close-stdin", mode: "close-stdin", pool: pool)
        _ = await backend.status()
    }

    @Test func missingExecutableSurfacesInstallAction() async {
        let config = BackendConfig.acp(.grokBuild, id: "missing-grok")
        let backend = ACPBackend(config: config, searchDirectories: [])
        let status = await backend.status()
        #expect(status == .needsSetup("Grok Build CLI isn't installed.", fix: .openURL(ACPPreset.grokBuild.installURL!, label: "Install Grok Build")))
    }

    @Test func deadlineTimeoutRepetitionRefusalAndCutOff() async throws {
        let pool = ACPProcessPool(idleTimeout: .seconds(60))
        defer { Task { await pool.stopAll() } }

        let slow = makeFakeBackend(id: "slow", mode: "slow", pool: pool, deadlineOverride: .milliseconds(350))
        try #require(await slow.status().isReady)
        let started = ContinuousClock.now
        await #expect(throws: BackendError.timedOut(name: "Fake ACP", seconds: 1)) {
            _ = try await slow.complete(AIRequest(system: "Translate", user: "你好"))
        }

        #expect(started.duration(to: .now) < .seconds(2))

        let rep = makeFakeBackend(id: "rep", mode: "repeat", pool: pool, deadlineOverride: .seconds(5))
        try #require(await rep.status().isReady)
        let repeating = ContinuousClock.now
        await #expect(throws: BackendError.repeating(name: "Fake ACP")) {
            _ = try await rep.complete(AIRequest(system: "Translate", user: "你好"))
        }

        #expect(repeating.duration(to: .now) < .seconds(2))

        // Refusal
        let ref = makeFakeBackend(id: "ref", mode: "refusal", pool: pool)
        await #expect(throws: BackendError.refused(name: "Fake ACP")) {
            _ = try await ref.complete(AIRequest(system: "Translate", user: "你好"))
        }

        // Cut off mid-JSON
        let cut = makeFakeBackend(id: "cut", mode: "max-tokens", pool: pool)
        await #expect(throws: BackendError.cutOff(name: "Fake ACP")) {
            _ = try await cut.complete(AIRequest(system: "Translate", user: "你好", schema: Prompts.learnSchema))
        }
    }

    /// Restriction requests and the prompt sent on the session that received `session/prompt`, in order.
    private func promptSessionSteps(_ events: [[String: Any]]) throws -> [String] {
        let prompt = try #require(events.first { $0["method"] as? String == "session/prompt" })
        let sessionID = try #require((prompt["params"] as? [String: Any])?["sessionId"] as? String)
        return events.compactMap { event in
            guard let method = event["method"] as? String,
                  let params = event["params"] as? [String: Any],
                  params["sessionId"] as? String == sessionID else { return nil }
            switch method {
            case "session/set_config_option":
                guard let id = params["configId"] as? String, ["mode", "tools"].contains(id),
                      let value = params["value"] as? String else { return nil }
                return "\(id)=\(value)"
            case "session/set_mode": return "set_mode=\(params["modeId"] as? String ?? "")"
            case "session/prompt": return "prompt"
            default: return nil
            }
        }
    }

    @Test(arguments: [
        ("no-tools-setting", ["mode=ask", "prompt"]),
        ("reject-ask", ["mode=ask", "tools=none", "prompt"]),
        ("reject-legacy", ["set_mode=ask", "tools=none", "prompt"]),
        ("ignore-tools", ["mode=ask", "tools=none", "prompt"]),
    ])
    func allowsAgentsWithoutToolsSelectorAndAppliesRestrictionsBestEffort(mode: String, steps: [String]) async throws {
        let pool = ACPProcessPool(handshakeTimeout: .seconds(1))
        let log = makeLogURL()
        defer { try? FileManager.default.removeItem(at: log) }
        let backend = makeFakeBackend(mode: mode, pool: pool, logURL: log)
        #expect(await backend.status().isReady)
        let reply = try await backend.complete(AIRequest(system: "Translate", user: "你好"))
        #expect(reply.contains("Hello world"))
        // Ask is always attempted; tools=none is attempted whenever offered, even after Ask is rejected.
        #expect(try promptSessionSteps(readLog(log)) == steps)
        await pool.stopAll()
    }

    @Test func requestsToolsOffWhenAskResponseFirstOffersIt() async throws {
        let pool = ACPProcessPool(handshakeTimeout: .seconds(1))
        let log = makeLogURL()
        defer { try? FileManager.default.removeItem(at: log) }
        let backend = makeFakeBackend(mode: "tools-after-ask", pool: pool, logURL: log)
        #expect(await backend.status().isReady)
        let reply = try await backend.complete(AIRequest(system: "Translate", user: "你好"))
        #expect(reply.contains("Hello world"))
        #expect(try promptSessionSteps(readLog(log)) == ["mode=ask", "tools=none", "prompt"])
        await pool.stopAll()
    }

    @Test func cancelledPromptIgnoresLateResultAndKeepsNextRequestAlive() async throws {
        let log = makeLogURL()
        let pool = ACPProcessPool()
        defer { try? FileManager.default.removeItem(at: log) }
        let backend = makeFakeBackend(mode: "late", pool: pool, logURL: log)
        let spec = ACPLaunchSpec(executable: try #require(backend.resolvedExecutable()), arguments: backend.settings.arguments)
        let process = await pool.process(for: backend.configID, spec: spec)
        let turn = Task {
            try await process.runPrompt(preset: .other, model: "", thoughtLevel: "", contentBlocks: []) { _ in }
        }
        for _ in 0..<100 {
            if readLog(log).contains(where: { $0["method"] as? String == "session/prompt" }) { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        turn.cancel()
        await #expect(throws: CancellationError.self) { try await turn.value }
        let result = try await backend.complete(AIRequest(system: "Translate", user: "再见"))
        #expect(result.contains("Hello world"))
        #expect(readLog(log).filter { $0["method"] as? String == "session/cancel" }.count == 1)
        await pool.stopAll()
    }

    @Test func coldStartDeadlineCancelsLocally() async {
        let pool = ACPProcessPool()
        let backend = makeFakeBackend(mode: "stall-start", pool: pool, deadlineOverride: .milliseconds(350))
        let start = ContinuousClock.now
        await #expect(throws: BackendError.timedOut(name: "Fake ACP", seconds: 1)) {
            _ = try await backend.complete(AIRequest(system: "Translate", user: "你好"))
        }
        #expect(start.duration(to: .now) < .seconds(2))
        await pool.stopAll()
    }

    @Test func aReplyCutShortIsMarkedIncomplete() async throws {
        let pool = ACPProcessPool()
        for (mode, expected) in [("max-tokens", true), ("ok", false)] {
            let marked = Marked()
            var request = AIRequest(system: "Explain", user: "你好", task: .explain)
            request.onIncomplete = { marked.set() }
            _ = try await makeFakeBackend(id: mode, mode: mode, pool: pool).complete(request)
            #expect(marked.isSet == expected, "\(mode)")
        }
        await pool.stopAll()
    }

    @Test func theAgentsOwnModelTellsAnswersApart() async throws {
        let pool = ACPProcessPool()
        let backend = makeFakeBackend(mode: "ok", pool: pool)
        #expect(backend.settings.model.isEmpty)
        let model = try await backend.capabilities().currentModelID
        let identity = await backend.answeringModel(for: .translate)
        #expect(model != nil)
        #expect(identity?.found == model)
        // One that's no longer the default still answers, but not for reuse.
        for (expected, isMarked) in [(model, false), ("another", true)] {
            let marked = Marked()
            var request = AIRequest(system: "Translate", user: "你好")
            request.model = expected
            request.onIncomplete = { marked.set() }
            #expect(try await backend.complete(request).contains("Hello world"))
            #expect(marked.isSet == isMarked)
        }
        await pool.stopAll()
    }

    @Test func explicitRefreshReprobesWhileOrdinaryCallsUseCache() async throws {
        let pool = ACPProcessPool()
        defer { Task { await pool.stopAll() } }
        let backend = makeFakeBackend(mode: "changing", pool: pool)
        #expect(await backend.status() == .ready("Model 1"))
        #expect(try await backend.capabilities().models.first?.name == "Model 1")
        #expect(await backend.status(refresh: true) == .ready("Model 2"))
        #expect(try await backend.capabilities().models.first?.name == "Model 2")
        #expect(try await backend.capabilities(refresh: true).models.first?.name == "Model 3")
        let expired = makeFakeBackend(id: "expired", mode: "expired", pool: pool)
        #expect(await expired.status().isReady)
        #expect(!(await expired.status(refresh: true)).isReady)
        #expect(!(await expired.status()).isReady)
    }

    @Test func delayedExitCannotStopReplacementAndScratchIsPrivate() async throws {
        let pool = ACPProcessPool(idleTimeout: .milliseconds(250))
        let log = makeLogURL()
        defer { try? FileManager.default.removeItem(at: log) }
        let backend = makeFakeBackend(mode: "restart", pool: pool, logURL: log)
        #expect(await backend.status().isReady)
        let first = try #require(readLog(log).first?["cwd"] as? String)
        let manager = FileManager.default
        let attributes = try manager.attributesOfItem(atPath: first)
        #expect(attributes[.posixPermissions] as? Int == 0o700)
        #expect(try manager.contentsOfDirectory(atPath: first).isEmpty)
        try await Task.sleep(for: .milliseconds(500))
        let result = try await backend.complete(AIRequest(system: "Translate", user: "你好"))
        #expect(result.contains("Hello world"))
        let paths = readLog(log).compactMap { $0["cwd"] as? String }
        #expect(Set(paths).count == 2)
        #expect(!manager.fileExists(atPath: first))
        #expect(throws: (any Error).self) { try ACPProcess.scratchDirectory(in: log) }
        await pool.stopAll()
    }

    @Test func idleTimeoutShutsDownSubprocessAndLegacyModelsFallbackWorks() async throws {
        let pool = ACPProcessPool(idleTimeout: .milliseconds(250))
        let logURL = makeLogURL()
        defer {
            Task { await pool.stopAll() }
            try? FileManager.default.removeItem(at: logURL)
        }

        let backend = makeFakeBackend(id: "legacy", mode: "legacy-models", model: "legacy-b", pool: pool, logURL: logURL)
        let caps = try await backend.capabilities()
        #expect(caps.models.map(\.id) == ["legacy-a", "legacy-b"])
        #expect(caps.currentModelID == "legacy-a")
        #expect(caps.readOnlyModeID == "ask")

        _ = try await backend.complete(AIRequest(system: "Translate", user: "你好"))

        // Wait past idle timeout so the warm process terminates, then run again and verify a fresh spawn.
        try await Task.sleep(for: .milliseconds(500))
        _ = try await backend.complete(AIRequest(system: "Translate", user: "再见"))

        let events = readLog(logURL)
        let starts = events.filter { ($0["event"] as? String) == "started" }
        #expect(starts.count == 2)
        #expect(events.contains { ($0["method"] as? String) == "session/set_model" })
        #expect(events.contains { ($0["method"] as? String) == "session/set_mode" })
    }
}

private actor FlagBox {
    var value = false
    func set() { value = true }
}

/// Live end-to-end verification against locally installed ACP CLIs (`agy`, `agent`, `grok`).
/// Run with: `KANDONG_LIVE_ACP=1 swift test --filter LiveACPTests`
@Suite(.enabled(if: ProcessInfo.processInfo.environment["KANDONG_LIVE_ACP"] == "1"), .serialized)
struct LiveACPTests {
    @Test func discoversInstalledCLIsAndRunsRealAntigravityLookup() async throws {
        let installed = ACPDiscovery.installedPresets()
        print("LiveACP discovered:", installed.map { "\($0.key.displayName)=\($0.value.path)" }.sorted().joined(separator: ", "))

        let pool = ACPProcessPool(idleTimeout: .seconds(15))
        defer { Task { await pool.stopAll() } }

        if installed[.antigravity] != nil {
            let config = BackendConfig.acp(.antigravity, id: "live-agy")
            let backend = ACPBackend(config: config, pool: pool)
            let status = await backend.status()
            print("LiveACP Antigravity status:", status)
            #expect(status.isReady)

            let caps = try await backend.capabilities()
            print("LiveACP Antigravity models:", caps.models.map(\.id), "thoughtLevels:", caps.thoughtLevels.map(\.id), "images:", caps.supportsImages)
            #expect(!caps.models.isEmpty)
            #expect(await backend.supportsImages() == caps.supportsImages)

            let reply = try await backend.complete(AIRequest(
                system: #"You help an English-speaking learner read Chinese text. Reply with one JSON object and nothing else: {"translation": string, "readingCorrections": []}"#,
                user: "Text:\n为每个 Backend 按需启动一个预热的子进程",
                schema: Prompts.learnSchema,
                task: .translate
            ))
            print("LiveACP Antigravity reply:", reply)
            let parsed = try Prompts.parseLearn(reply)
            #expect(!parsed.translation.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }

        if installed[.cursor] != nil {
            let config = BackendConfig.acp(.cursor, id: "live-cursor")
            let backend = ACPBackend(config: config, pool: pool)
            let status = await backend.status()
            print("LiveACP Cursor status:", status)
            // Either ready (if logged in) or cleanly needsSetup with `agent login` (never hangs).
            switch status {
            case .ready:
                break
            case .needsSetup(_, let fix):
                #expect(fix == .copyCommand("agent login", label: "Copy login command"))
            case .unavailable(let message):
                Issue.record("Unexpected Cursor unavailable status: \(message)")
            }
        }
    }
}

private final class Marked: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    func set() { lock.withLock { value = true } }
    var isSet: Bool { lock.withLock { value } }
}
