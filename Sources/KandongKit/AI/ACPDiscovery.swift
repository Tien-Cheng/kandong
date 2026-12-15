import Foundation

/// Locates ACP-capable CLI executables across macOS GUI and shell search paths without spawning them.
public enum ACPDiscovery {
    /// Cached `PATH` suitable for GUI-launched macOS apps (whose inherited `PATH` omits Homebrew and user bins).
    public static let searchPath: String = buildSearchPath()

    /// Ordered search directories derived from `searchPath`.
    public static var searchDirectories: [String] {
        searchPath.split(separator: ":").map(String.init).filter { !$0.isEmpty }
    }

    /// Scans common macOS CLI locations for each discoverable preset, returning only binaries present on disk.
    public static func installedPresets(searchDirectories: [String]? = nil) -> [ACPPreset: URL] {
        let dirs = searchDirectories ?? Self.searchDirectories
        var found: [ACPPreset: URL] = [:]
        for preset in ACPPreset.discoverable {
            if let url = locateExecutable(configuredCommand: "", fallbackNames: preset.executableNames, searchDirectories: dirs) {
                found[preset] = url
            }
        }
        return found
    }

    /// Resolves the executable URL for an ACP Backend configuration.
    public static func locateExecutable(for settings: ACPSettings, searchDirectories: [String]? = nil) -> URL? {
        locateExecutable(
            configuredCommand: settings.command,
            fallbackNames: settings.preset.executableNames,
            searchDirectories: searchDirectories ?? Self.searchDirectories
        )
    }

    /// Resolves a configured command/path first, then falls back to searching `fallbackNames` in `searchDirectories`.
    public static func locateExecutable(
        configuredCommand: String,
        fallbackNames: [String],
        searchDirectories: [String]
    ) -> URL? {
        let fm = FileManager.default
        let trimmed = configuredCommand.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            let expanded = (trimmed as NSString).expandingTildeInPath
            if expanded.contains("/") {
                return isRunnableFile(expanded, fileManager: fm) ? URL(fileURLWithPath: expanded) : nil
            }
            for dir in searchDirectories {
                let candidate = (dir as NSString).appendingPathComponent(expanded)
                if isRunnableFile(candidate, fileManager: fm) {
                    return URL(fileURLWithPath: candidate)
                }
            }
            return nil
        }

        for name in fallbackNames {
            for dir in searchDirectories {
                let candidate = (dir as NSString).appendingPathComponent(name)
                if isRunnableFile(candidate, fileManager: fm) {
                    return URL(fileURLWithPath: candidate)
                }
            }
        }
        return nil
    }

    private static func isRunnableFile(_ path: String, fileManager: FileManager) -> Bool {
        var isDirectory: ObjCBool = false
        guard fileManager.fileExists(atPath: path, isDirectory: &isDirectory), !isDirectory.boolValue else {
            return false
        }
        return fileManager.isExecutableFile(atPath: path)
    }

    private static func buildSearchPath() -> String {
        let home = NSHomeDirectory()
        var entries: [String] = []
        if let loginPath = readLoginShellPath() {
            entries.append(contentsOf: loginPath.split(separator: ":").map(String.init))
        }
        if let envPath = ProcessInfo.processInfo.environment["PATH"] {
            entries.append(contentsOf: envPath.split(separator: ":").map(String.init))
        }
        let defaults = [
            "\(home)/.local/bin",
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "\(home)/.npm-global/bin",
            "\(home)/.volta/bin",
            "\(home)/.bun/bin",
            "\(home)/.cargo/bin",
            "/usr/bin",
            "/bin",
            "/usr/sbin",
            "/sbin",
        ]
        entries.append(contentsOf: defaults)

        var seen = Set<String>()
        var deduped: [String] = []
        for raw in entries {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty, seen.insert(trimmed).inserted else { continue }
            deduped.append(trimmed)
        }
        return deduped.joined(separator: ":")
    }

    /// Reads the user's login-shell `PATH` once with a short guard so a slow profile never stalls the app.
    private static func readLoginShellPath() -> String? {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/zsh")
        process.arguments = ["-lc", #"printf %s "$PATH""#]
        let output = Pipe()
        process.standardOutput = output
        process.standardError = Pipe()
        process.standardInput = FileHandle.nullDevice

        let done = DispatchSemaphore(value: 0)
        process.terminationHandler = { _ in done.signal() }
        do {
            try process.run()
        } catch {
            return nil
        }
        if done.wait(timeout: .now() + 1.5) == .timedOut {
            process.terminate()
            return nil
        }
        guard process.terminationStatus == 0 else { return nil }
        let data = output.fileHandleForReading.readDataToEndOfFile()
        return String(data: data, encoding: .utf8)
    }
}
