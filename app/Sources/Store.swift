import AppKit
import SwiftUI

struct Totals: Codable, Sendable {
    var size: Int64 = 0
    var shared: Int64 = 0
    var potential: Int64 = 0
    var files: Int = 0

    static func + (a: Self, b: Self) -> Self {
        Self(size: a.size + b.size, shared: a.shared + b.shared,
             potential: a.potential + b.potential, files: a.files + b.files)
    }
}

struct Tree: Decodable, Identifiable {
    let path: String
    let branch: String
    let totals: Totals?
    var id: String { path }
}

enum Hooks: String, Decodable {
    case installed, missing, partial, conflict, custom, stale
    var label: String {
        switch self {
        case .installed: String(localized: "Installed")
        case .missing: String(localized: "Not installed")
        case .partial: String(localized: "Incomplete")
        case .conflict: String(localized: "Existing hooks kept")
        case .custom: String(localized: "Custom core.hooksPath")
        case .stale: String(localized: "Reinstall needed")
        }
    }

    // The whole sentence, so each language words it its own way.
    var localLabel: String {
        switch self {
        case .installed: String(localized: "Local hooks: installed")
        case .missing: String(localized: "Local hooks: not installed")
        case .partial: String(localized: "Local hooks: incomplete")
        case .conflict: String(localized: "Local hooks: existing hooks kept")
        case .custom: String(localized: "Local hooks: custom core.hooksPath")
        case .stale: String(localized: "Local hooks: reinstall needed")
        }
    }
}

// How the global Git hook covers a repository. An unrecognised value from a
// newer CLI decodes as `.unknown`.
enum Coverage: String, Decodable {
    case covered, excluded, userDisabled = "user-disabled", partial, off, stale, unknown

    init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: value) ?? .unknown
    }

    var label: String {
        switch self {
        case .covered: String(localized: "Covered by the global hook")
        case .excluded: String(localized: "Excluded from the global hook")
        case .userDisabled: String(localized: "Disabled in the repository configuration")
        case .partial: String(localized: "Partial coverage in worktrees")
        case .off: String(localized: "Outside the global hook")
        case .stale: String(localized: "Global hook needs repair")
        case .unknown: String(localized: "Unknown coverage")
        }
    }
}

struct Repo: Decodable, Identifiable {
    let common: String
    let signal: String
    let scope: String
    var hooks: Hooks
    var trees: [Tree]
    let missing: [String]
    let replaced: Int
    // Files or directories the read-only scan could not analyse. Older CLI
    // versions do not report it.
    var omitted: Int = 0
    // Global hook coverage. Absent from older CLI versions and from dedup output.
    var global: Coverage?
    // `excluded_by_app` as the CLI reported it: the app-owned exclusion is
    // registered, whatever the coverage says. Nil from a CLI that predates it.
    private(set) var excludedReported: Bool?
    var id: String { common }
    // The exclusion the user can undo with "Include". An older CLI only says
    // `excluded` through the coverage.
    var excludedByApp: Bool { excludedReported ?? (global == .excluded) }
    // Whether the effective coverage lets the app register the repository
    // (`hooks track`) when its marker is missing: not when it is excluded,
    // disabled in its own configuration or outside the hook. `excludedByApp` is
    // only for the Include/Exclude buttons: a partly excluded repository still
    // has worktrees the hook covers, and those need the marker.
    var needsMarker: Bool {
        if let global {
            switch global {
            case .covered, .partial, .stale, .unknown: break
            case .excluded, .userDisabled, .off: return false
            }
        }
        return !FileManager.default.fileExists(atPath: signal)
    }
    var path: String { trees[0].path }
    var name: String { (path as NSString).lastPathComponent }
    var measured: Bool { trees.first?.totals != nil }
    var totals: Totals { trees.compactMap(\.totals).reduce(Totals(), +) }
    var event: Date? {
        (try? FileManager.default.attributesOfItem(atPath: signal))?[.modificationDate] as? Date
    }

    enum CodingKeys: String, CodingKey {
        case common, signal, scope, hooks, trees, missing, replaced, omitted, global
        case excludedReported = "excludedByApp"
    }

    // A scan or consolidation answer without coverage keeps what was known.
    mutating func inheritCoverage(from known: Repo) {
        global = global ?? known.global
        excludedReported = excludedReported ?? known.excludedReported
    }

    // The coverage fields of a newer answer about the same repository. A
    // consolidation or scan answer that carries none keeps what is known.
    mutating func adoptCoverage(from response: Repo) {
        hooks = response.hooks
        if response.global != nil || response.excludedReported != nil {
            global = response.global ?? global
            excludedReported = response.excludedReported
        }
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        common = try c.decode(String.self, forKey: .common)
        signal = try c.decode(String.self, forKey: .signal)
        scope = try c.decode(String.self, forKey: .scope)
        hooks = try c.decode(Hooks.self, forKey: .hooks)
        trees = try c.decode([Tree].self, forKey: .trees)
        missing = try c.decode([String].self, forKey: .missing)
        replaced = try c.decode(Int.self, forKey: .replaced)
        omitted = try c.decodeIfPresent(Int.self, forKey: .omitted) ?? 0
        global = try c.decodeIfPresent(Coverage.self, forKey: .global)
        excludedReported = try c.decodeIfPresent(Bool.self, forKey: .excludedReported)
    }
}

// Output of `hooks global status|install|remove|repair`.
struct GlobalHook: Decodable, Equatable, Sendable {
    enum State: String, Decodable, Sendable {
        case unsupported, missing, installed, stale, disabled, conflict, other

        init(from decoder: Decoder) throws {
            let value = try decoder.singleValueContainer().decode(String.self)
            self = Self(rawValue: value) ?? .other
        }
    }

    var state: State
    // The hook's name (`mac-apfs-tool-<id>`); null until the id exists.
    var name: String?
    var reasons: [String] = []
    var destination: String = ""
    var destinationTarget: String?
    var fragment: String = ""
    var gitPath: String?
    var gitVersion: String?
    var executable: String = ""

    // Commands that need the hook installed may track repositories.
    var tracks: Bool { [.installed, .stale, .disabled].contains(state) }

    enum CodingKeys: String, CodingKey {
        case state, name, reasons, destination, destinationTarget, fragment, gitPath, gitVersion, executable
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        state = try c.decode(State.self, forKey: .state)
        name = try c.decodeIfPresent(String.self, forKey: .name)
        reasons = try c.decodeIfPresent([String].self, forKey: .reasons) ?? []
        destination = try c.decodeIfPresent(String.self, forKey: .destination) ?? ""
        destinationTarget = try c.decodeIfPresent(String.self, forKey: .destinationTarget)
        fragment = try c.decodeIfPresent(String.self, forKey: .fragment) ?? ""
        gitPath = try c.decodeIfPresent(String.self, forKey: .gitPath)
        gitVersion = try c.decodeIfPresent(String.self, forKey: .gitVersion)
        executable = try c.decodeIfPresent(String.self, forKey: .executable) ?? ""
    }
}

// A repository the global hook saw that the app does not track yet.
struct Discovery: Identifiable, Equatable, Sendable {
    let root: String
    let common: String
    var id: String { common }
}

// Output of `hooks discovered list|clear|drop`. Records whose paths are not
// UTF-8 (only `*_b64` fields) cannot be shown and are skipped.
// `repo find`: one root per repository under a folder. Worktrees are folded into
// their repository, which `repo inspect` later expands wherever they live.
struct FoundRepositories: Decodable, Sendable {
    struct Entry: Decodable, Sendable {
        let root: String
        let common: String
    }
    let repositories: [Entry]
    // Folders or Git entries that could not be read: repositories may be missing.
    let skipped: Int
}

// `copies find`: groups of folders that look like copies of one project and are
// not Git checkouts. The first root of a group is its reference.
struct FoundCopies: Decodable, Sendable {
    struct Group: Decodable, Sendable { let roots: [String] }
    let groups: [Group]
    let skipped: Int
}

struct CopyTree: Codable, Identifiable, Sendable {
    let path: String
    let totals: Totals
    var id: String { path }
    // Every dependency folder has the same name: say whose it is.
    var name: String {
        let last = (path as NSString).lastPathComponent
        guard last == "node_modules" || last == "vendor" else { return last }
        return ((path as NSString).deletingLastPathComponent as NSString).lastPathComponent + "/" + last
    }
}

// `copies scan` and `copies dedup`: one group with its measurements.
struct CopyGroup: Codable, Identifiable, Sendable {
    let scope: String
    let trees: [CopyTree]
    let replaced: Int
    let omitted: Int
    var roots: [String] { trees.map(\.path) }
    var id: String { roots.joined(separator: "\n") }
    var name: String { trees.first?.name ?? "" }
    var totals: Totals { trees.map(\.totals).reduce(Totals(), +) }
    // node_modules or vendor folders, not copies of a project.
    var dependencies: Bool { ["node_modules", "vendor"].contains((roots.first.map { $0 as NSString })?.lastPathComponent ?? "") }
}

// The numbers of the last analysis, kept so the next launch can show them
// without measuring anything.
struct KeptAnalysis: Codable {
    struct Measured: Codable {
        var date: Date
        var omitted: Int
        // What was measured, as the CLI names it: the repository, its
        // worktrees and the directory each of them was.
        var scope: String
        var trees: [String: Totals]
    }
    // By common directory.
    var repos: [String: Measured] = [:]
    var copies: [CopyGroup] = []
    // The directory each root of a copy was when it was measured.
    var roots: [String: DirectoryStamp] = [:]
    var copyErrors: [String: String] = [:]
    var copiesChecked: Date?
    var copiesSearched: [String] = []
}

// One chosen folder on the Overview, with what it holds. `folder` is nil for
// repositories that are in none of them.
struct FolderGroup: Identifiable {
    let folder: String?
    var repos: [Repo] = []
    var copies: [CopyGroup] = []
    // Keys of the copy errors that belong here.
    var errors: [String] = []
    var totals = Totals()
    // Some of it has numbers.
    var measured = false
    var id: String { folder ?? "" }
}

struct DiscoveryList: Decodable, Sendable {
    let items: [Discovery]

    private struct Record: Decodable {
        let root: String?
        let common: String?
    }

    enum CodingKeys: String, CodingKey { case discovered }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        items = try c.decode([Record].self, forKey: .discovered).compactMap {
            guard let root = $0.root, let common = $0.common, !root.isEmpty, !common.isEmpty else { return nil }
            return Discovery(root: root, common: common)
        }
    }
}

// New worktrees of a repository that could share files with the others.
struct WorktreeOffer: Identifiable, Equatable {
    let repo: String
    var paths: [String]
    // The directories the offer described, by path, when they could be read.
    // Dismiss marks these as seen, not whatever is at the path by then.
    var stamps: [String: DirectoryStamp] = [:]
    var id: String { repo }

    // The same offer for the same paths; the stamps only matter to Dismiss.
    static func == (a: WorktreeOffer, b: WorktreeOffer) -> Bool { a.repo == b.repo && a.paths == b.paths }
    var names: String { paths.map { ($0 as NSString).lastPathComponent }.joined(separator: ", ") }
}

// Which directory a path was when the app saw it: the device and the file
// system number. A worktree deleted and created again at the same path is a
// different directory.
struct DirectoryStamp: Equatable, Codable {
    let device: UInt64
    let node: UInt64

    init(device: UInt64, node: UInt64) {
        self.device = device
        self.node = node
    }

    // Nil when the path cannot be read (a fixture, or a worktree that vanished).
    init?(path: String) {
        guard let attributes = try? FileManager.default.attributesOfItem(atPath: path),
              let node = (attributes[.systemFileNumber] as? NSNumber)?.uint64Value,
              let device = (attributes[.systemNumber] as? NSNumber)?.uint64Value else { return nil }
        self.init(device: device, node: node)
    }
}

// A worktree path the app has seen, and the directory it was then. An unknown
// stamp comes from preferences written before stamps existed: the path alone
// counts, and the stamp is filled in on the next save.
struct KnownTree: Equatable {
    let path: String
    var stamp: DirectoryStamp?

    // The same directory, as far as can be told: a missing stamp on either side
    // cannot contradict the other.
    func matches(_ now: DirectoryStamp?) -> Bool {
        stamp == nil || now == nil || stamp == now
    }

    // Preferences hold either the old plain path or a dictionary.
    init?(stored: Any) {
        if let path = stored as? String {
            self.init(path: path, stamp: nil)
        } else if let fields = stored as? [String: String], let path = fields["path"] {
            let stamp = fields["device"].flatMap(UInt64.init).flatMap { device in
                fields["node"].flatMap(UInt64.init).map { DirectoryStamp(device: device, node: $0) }
            }
            self.init(path: path, stamp: stamp)
        } else { return nil }
    }

    init(path: String, stamp: DirectoryStamp?) {
        self.path = path
        self.stamp = stamp
    }

    var stored: [String: String] {
        guard let stamp else { return ["path": path] }
        return ["path": path, "device": String(stamp.device), "node": String(stamp.node)]
    }
}

// Path identity for comparing what the CLI, Git and the app each reported.
// realpath keeps /private/var intact; a path that does not exist is only normalised.
func canonicalPath(_ path: String) -> String {
    var buffer = [CChar](repeating: 0, count: Int(PATH_MAX) + 1)
    if realpath(path, &buffer) != nil { return String(cString: buffer) }
    return URL(fileURLWithPath: path).standardizedFileURL.path
}

extension JSONDecoder {
    static var tool: JSONDecoder {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }
}

// "1 item could not be analyzed" / "N items could not be analyzed".
func omittedPhrase(_ n: Int) -> String {
    plural("%lld items could not be analyzed", n, grouped(n))
}

struct Failure: LocalizedError {
    let text: String
    var errorDescription: String? { text }

    // An answer about a repository that is no longer the one the app holds.
    static var changed: Failure {
        Failure(text: String(localized: "The repository changed. Remove the folder from the list and add it again."))
    }
}

struct ScanProgress: Decodable, Sendable {
    let pass, phase, path: String
    let files, dirs, checked, candidates, comparisons, hashes, groups: Int
    let targets, reviewed, replaced: Int
    let hashBytes: [Int64]?
    // Progress of the current phase. total == 0 means no known total (inventory,
    // grouping, summarizing, or a CLI that predates these fields).
    var done = 0
    var total = 0

    enum CodingKeys: String, CodingKey {
        case pass, phase, path, files, dirs, checked, candidates, comparisons, hashes, groups
        case targets, reviewed, replaced, hashBytes, done, total
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        pass = try c.decode(String.self, forKey: .pass)
        phase = try c.decode(String.self, forKey: .phase)
        path = try c.decode(String.self, forKey: .path)
        files = try c.decode(Int.self, forKey: .files)
        dirs = try c.decode(Int.self, forKey: .dirs)
        checked = try c.decode(Int.self, forKey: .checked)
        candidates = try c.decode(Int.self, forKey: .candidates)
        comparisons = try c.decode(Int.self, forKey: .comparisons)
        hashes = try c.decode(Int.self, forKey: .hashes)
        groups = try c.decode(Int.self, forKey: .groups)
        targets = try c.decode(Int.self, forKey: .targets)
        reviewed = try c.decode(Int.self, forKey: .reviewed)
        replaced = try c.decode(Int.self, forKey: .replaced)
        hashBytes = try c.decodeIfPresent([Int64].self, forKey: .hashBytes)
        done = try c.decodeIfPresent(Int.self, forKey: .done) ?? 0
        total = try c.decodeIfPresent(Int.self, forKey: .total) ?? 0
    }

    // Determinate bar: the phase total when known; otherwise, while replacing,
    // the reviewed/targets pair an older CLI reports.
    var fraction: Double? {
        if total > 0 { return min(1, Double(done) / Double(total)) }
        if replacing && targets > 0 { return min(1, Double(reviewed) / Double(targets)) }
        return nil
    }

    var replacing: Bool { phase == "Replacing" }
    var stage: String {
        if replacing { return String(localized: "2 of 3 · Creating APFS clones") }
        let name = switch phase {
        case "Reading directory", "Reading metadata", "Opening directory":
            String(localized: "Counting files")
        case "Grouping by size": String(localized: "Grouping by size")
        case "Checking clones": String(localized: "Checking APFS clones")
        case "Hashing prefixes": String(localized: "Reading the start of files")
        case "Hashing contents": String(localized: "Calculating hashes")
        case "Comparing bytes": String(localized: "Comparing contents")
        case "Summarizing": String(localized: "Summarizing results")
        default: String(localized: "Analyzing files")
        }
        return switch pass {
        case "verify": String(localized: "3 of 3 · Final check · \(name)")
        case "prepare": String(localized: "1 of 3 · \(name)")
        default: name
        }
    }

    var detail: String {
        if replacing {
            return plural("Reviewed %1$lld/%2$lld · %3$lld clones created", reviewed, targets, replaced)
        }
        if total > 0 {
            let text = switch phase {
            case "Checking clones": String(localized: "\(grouped(done)) of \(grouped(total)) files")
            case "Comparing bytes": String(localized: "\(grouped(done)) of \(grouped(total)) comparisons")
            default: String(localized: "\(grouped(done)) of \(grouped(total)) reads")
            }
            if let n = hashBytes, n.count == 2, phase.hasPrefix("Hashing") {
                return String(localized: "\(text) · \(bytes(n[0])) of \(bytes(n[1]))")
            }
            return text
        }
        if let n = hashBytes, n.count == 2 { return String(localized: "\(bytes(n[0])) of \(bytes(n[1]))") }
        if phase == "Summarizing" { return String(localized: "\(grouped(groups)) duplicate groups") }
        if phase == "Comparing bytes" { return String(localized: "\(grouped(comparisons)) comparisons started") }
        if phase.hasPrefix("Hashing") { return String(localized: "\(grouped(hashes)) reads started") }
        if candidates > 0 { return String(localized: "\(grouped(checked)) of \(grouped(candidates)) files") }
        return String(localized: "\(grouped(files)) files · \(grouped(dirs)) folders")
    }
}

struct Outcome {
    let title: String
    let detail: String
    var failedPath: String?
    var failed: Bool { failedPath != nil }
}

// Cancels one read-only scan. The token is explicit and per batch: it is
// checked before each launch and before each result is published, and it
// signals the running child (SIGTERM; a scan writes nothing).
final class CancelToken: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var process: Process?

    var isCancelled: Bool { lock.withLock { cancelled } }

    func cancel() {
        lock.withLock {
            cancelled = true
            if process?.isRunning == true { process?.terminate() }
        }
    }

    fileprivate func attach(_ running: Process) {
        lock.withLock {
            process = running
            if cancelled { running.terminate() }
        }
    }

    fileprivate func detach() { lock.withLock { process = nil } }
}

struct ScanCancelled: Error {}

private enum Output {
    case line(Data)
    case exit(Int32)
}

// The reader owns a dedicated thread, so no Swift-concurrency thread blocks
// in a pipe read. It yields complete lines (a read can split a line or a UTF-8
// sequence, or carry several lines) and, last, the exit status once the pipe
// is closed and the child has exited. It reads with POSIX read(2), which
// returns whatever is available, so progress lines are delivered live instead
// of in 64 KiB bursts. `finished` is signalled when the thread is done.
private struct Reader: @unchecked Sendable {
    let handle: FileHandle
    let process: Process
    let exited: DispatchSemaphore
    let finished: DispatchSemaphore
    let continuation: AsyncStream<Output>.Continuation

    func start() {
        Thread.detachNewThread {
            let descriptor = handle.fileDescriptor
            var chunk = [UInt8](repeating: 0, count: 1 << 16)
            var buffer = Data()
            while true {
                let count = chunk.withUnsafeMutableBytes { read(descriptor, $0.baseAddress, $0.count) }
                if count < 0 {
                    if errno == EINTR { continue }
                    break
                }
                if count == 0 { break }
                buffer.append(contentsOf: chunk[..<count])
                var start = buffer.startIndex
                while let newline = buffer[start...].firstIndex(of: 10) {
                    continuation.yield(.line(Data(buffer[start..<newline])))
                    start = newline + 1
                }
                buffer.removeSubrange(..<start)
            }
            if !buffer.isEmpty { continuation.yield(.line(buffer)) }
            exited.wait()
            continuation.yield(.exit(process.terminationStatus))
            continuation.finish()
            finished.signal()
        }
    }
}

actor Native {
    private let tool: URL
    // Extra variables for the child. Only tests set it, to keep every call that
    // touches Git configuration or the app data directory away from the real ones.
    private let environment: [String: String]
    init(tool: URL, environment: [String: String] = [:]) {
        self.tool = tool
        self.environment = environment
    }

    // Only a run given a token can be interrupted: cancelling the token or the
    // calling Task terminates the child, and `run` then throws ScanCancelled
    // (never Failure). Callers pass a token only for read-only scans. Without
    // one (consolidation, hooks) the child always runs to completion and its
    // real outcome is reported. Either way `run` returns only after the child
    // has exited and the reader has finished.
    func run(_ arguments: [String], cancel: CancelToken? = nil,
             progress: (@MainActor @Sendable (ScanProgress) -> Void)? = nil) async throws -> Repo {
        let repo = try await request(arguments, as: Repo.self, cancel: cancel, progress: progress)
        guard !repo.trees.isEmpty else { throw Failure(text: String(localized: "No worktrees available.")) }
        return repo
    }

    // The same child handling for commands whose JSON is not a repository
    // (global hook status, discovery queue).
    func request<T: Decodable & Sendable>(_ arguments: [String], as type: T.Type = T.self,
                                          cancel: CancelToken? = nil,
                                          progress: (@MainActor @Sendable (ScanProgress) -> Void)? = nil) async throws -> T {
        guard let token = cancel else {
            // An unstructured Task does not inherit the caller's cancellation,
            // which would otherwise end the output stream early and lose the
            // child's report.
            return try await Task { try await self.execute(arguments, as: type, token: nil, progress: progress) }.value
        }
        if token.isCancelled || Task.isCancelled { throw ScanCancelled() }
        return try await withTaskCancellationHandler {
            try await execute(arguments, as: type, token: token, progress: progress)
        } onCancel: {
            token.cancel()
        }
    }

    private static func join(_ semaphore: DispatchSemaphore) async {
        await withCheckedContinuation { continuation in
            DispatchQueue.global().async {
                semaphore.wait()
                continuation.resume()
            }
        }
    }

    private func execute<T: Decodable & Sendable>(_ arguments: [String], as type: T.Type, token: CancelToken?,
                         progress: (@MainActor @Sendable (ScanProgress) -> Void)?) async throws -> T {
        let process = Process()
        process.executableURL = tool
        process.arguments = arguments
        let output = Pipe()
        process.standardOutput = output
        process.standardError = output
        process.standardInput = FileHandle.nullDevice
        var variables = ProcessInfo.processInfo.environment
        // An isolated run (tests) must not inherit Git state from the caller:
        // a GIT_DIR or GIT_CONFIG_COUNT could redirect Git or load user hooks.
        if !environment.isEmpty { variables = variables.filter { !$0.key.hasPrefix("GIT_") } }
        // The CLI answers in the language the app shows. A test may override it.
        variables["MAC_APFS_TOOL_LANG"] = Bundle.main.preferredLocalizations.first ?? "en"
        variables.merge(environment) { _, new in new }
        if progress != nil { variables["MAC_APFS_TOOL_PROGRESS"] = "1" }
        process.environment = variables
        let exited = DispatchSemaphore(value: 0)
        process.terminationHandler = { _ in exited.signal() }
        let (lines, continuation) = AsyncStream.makeStream(of: Output.self)
        let finished = DispatchSemaphore(value: 0)
        do { try process.run() } catch {
            // A cancel that raced the launch wins over the launch error.
            if let token, token.isCancelled || Task.isCancelled { throw ScanCancelled() }
            throw error
        }
        token?.attach(process)
        Reader(handle: output.fileHandleForReading, process: process, exited: exited,
               finished: finished, continuation: continuation).start()
        defer { token?.detach() }

        let decoder = JSONDecoder.tool
        let prefix = Data("mac-apfs-tool-progress ".utf8)
        var diagnostics = Data()   // last 4 KiB of other output; the CLI prints its error last
        var response: T?
        var status: Int32 = -1
        for await item in lines {
            switch item {
            case .exit(let code): status = code
            case .line(let line):
                if line.starts(with: prefix),
                   let event = try? decoder.decode(ScanProgress.self, from: line.dropFirst(prefix.count)) {
                    await progress?(event)
                } else if let value = try? decoder.decode(T.self, from: line) {
                    response = value
                } else {
                    diagnostics.append(line)
                    diagnostics.append(10)
                    if diagnostics.count > 4096 {
                        diagnostics = Data(diagnostics.suffix(4096).drop(while: { $0 & 0xC0 == 0x80 }))
                    }
                }
            }
        }
        // Task cancellation ends `for await` early, while the child may still be
        // running. Wait for the reader to see the pipe close and the exit.
        await Self.join(finished)
        if let token, token.isCancelled || Task.isCancelled { throw ScanCancelled() }
        guard status == 0, let value = response else {
            let message = String(decoding: diagnostics, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            throw Failure(text: message.isEmpty
                          ? String(localized: "The process ended without a report (code \(Int(status))).")
                          : message)
        }
        return value
    }
}

enum Panel: Identifiable {
    case welcome, settings, confirm([Repo]), confirmCopies(CopyGroup)
    var id: Int {
        switch self { case .welcome: 0; case .settings: 1; case .confirm: 2; case .confirmCopies: 3 }
    }
}

@MainActor
final class Store: ObservableObject {
    @Published var repos: [Repo] = []
    @Published var selected: String?
    @Published var started = Date()
    @Published var busy: String? {
        didSet { if busy != nil && oldValue == nil { started = Date() } }
    }
    @Published var errors: [String: String] = [:]
    @Published var panel: Panel?
    @Published var result: Outcome?
    @Published var progress: ScanProgress?
    @Published var activeRepo: String?
    private var replacement: ScanProgress?
    @Published var lastActivity: String?
    // The last batch was cancelled by the user (own styling, not a success).
    @Published var lastActivityCancelled = false
    // A read-only refresh is running and can be cancelled.
    @Published var canCancel = false
    @Published var cancelling = false
    private var batch: CancelToken?
    @Published var hookActivity: String?
    @Published var deduplicating = false
    @Published var lastScan: [String: Date] = [:]
    private var events: [String: Date] = [:]
    // When this launch began: a hook signal older than it starts nothing.
    private var launched = Date()
    // The directory each root of a measured copy was, to tell one replaced since.
    private var copyRoots: [String: DirectoryStamp] = [:]
    // Repositories whose files the app itself exchanged after measuring them:
    // their numbers are not kept, and `touched` are those to measure again now.
    private var stale: Set<String> = []
    private var touched: Set<String> = []
    // Global Git hook. A failed status is an error, never "missing"; a failed
    // action keeps the last known status and reports its error here too.
    @Published var globalHook: GlobalHook?
    @Published var globalError: String?
    @Published var discovered: [Discovery] = []
    // A failed read, drop or clear of the discovery queue (never silent).
    @Published var discoveryError: String?
    @Published private(set) var ignored: [String]
    @Published var offers: [WorktreeOffer] = []
    // The folders the user chose, the only place the app looks in. What each one
    // holds (repositories, copies, dependencies) is for the search to find.
    @Published private(set) var folders: [String]
    // What the last search found in each folder; none before it ends.
    @Published var findings: [String: Findings] = [:]
    // Something was found that has not been measured yet. Nothing measures it
    // until the user asks.
    private(set) var needsAnalysis = false
    // Copies outside Git: the groups the last complete search measured, and what
    // it could not read, by path.
    @Published var copies: [CopyGroup] = []
    @Published var copyErrors: [String: String] = [:]
    @Published var copiesChecked: Date?
    // The folders the last completed search covered; one added later was not.
    @Published private(set) var copiesSearched: Set<String> = []
    // The group being deduplicated.
    @Published var activeCopies: String?
    // Share dependency folders without asking, once they are quiet, while the
    // app is open. Off until the user turns it on.
    @Published private(set) var autoShare: Bool
    // The state (`changed`) each dependency folder had after it was last shared.
    private var settled: [String: Int] {
        get { defaults.dictionary(forKey: "settledDependencies") as? [String: Int] ?? [:] }
        set { defaults.set(newValue, forKey: "settledDependencies") }
    }
    private var watch: FolderWatch?
    // Tests replace it to make the watch fail.
    var makeWatch = FolderWatch.init
    // When to look at the dependency folders again. An event pushes it back, but
    // never past the periodic look: one busy folder must not hold up the others.
    private(set) var nextLook = Date.distantFuture
    // Watches in a row that stopped answering.
    private var stalls = 0
    private var periodicLook = Date.distantFuture
    private var folderEvents = DependencyPlan.Events()
    // The running automatic look, which turning the switch off stops.
    private var automatic: CancelToken?
    private var quitting = false
    // Tests that render fixed state turn this off so the Setup panel does not
    // replace it with what the CLI reports.
    var autoloadSetup = true
    private var globalGeneration = 0
    // Only the newest discovery request may publish: an older list must not
    // bring back rows a later clear or drop removed.
    private var discoveryGeneration = 0
    // Forget untracks in the background. A re-add of the same repository waits
    // for it, so the marker is not removed after the new track. By common directory.
    private var pendingUntrack: [String: Task<Void, Never>] = [:]
    private let native: Native
    private let defaults: UserDefaults
    private var paths: [String] {
        get { defaults.stringArray(forKey: "repositories") ?? [] }
        set { defaults.set(newValue, forKey: "repositories") }
    }
    // Every operation on the discovery queue (list, drop, clear) waits for the
    // one before it, so a list cannot read before a clear commits and then
    // publish over it.
    private var discoveryTail: Task<Void, Never>?
    // Worktrees already seen for each repository (by common directory), by path.
    // Entries are plain paths (older preferences) or path + directory stamp.
    private var knownTrees: [String: [String: KnownTree]] {
        get {
            let stored = defaults.dictionary(forKey: "knownWorktrees") ?? [:]
            return stored.mapValues { value in
                let trees = (value as? [Any] ?? []).compactMap(KnownTree.init(stored:))
                return Dictionary(trees.map { ($0.path, $0) }, uniquingKeysWith: { first, _ in first })
            }
        }
        set {
            defaults.set(newValue.mapValues { $0.values.map(\.stored).sorted { $0["path"]! < $1["path"]! } },
                         forKey: "knownWorktrees")
        }
    }

    init(native: Native, defaults: UserDefaults = .standard) {
        self.native = native
        self.defaults = defaults
        ignored = defaults.stringArray(forKey: "ignoredDiscoveries") ?? []
        folders = defaults.stringArray(forKey: "folders") ?? []
        autoShare = defaults.bool(forKey: "autoShareDependencies")
        migrateFolders()
        startWatching()
    }

    var visible: [Repo] { repos.filter { selected == nil || $0.id == selected } }

    // Import only the saved checkout list once. Never modify earlier preferences.
    func importRepositories(_ previous: [String]?) {
        guard defaults.object(forKey: "repositories") == nil, let previous else { return }
        paths = previous
        if folders.isEmpty {
            defaults.removeObject(forKey: "folders")
            migrateFolders()
            startWatching()
        }
    }

    // Earlier versions kept repositories and folders of copies apart. Both are
    // folders to look in now. The folders bring back what was forgotten inside
    // them, which was the only way to clear that list.
    private func migrateFolders() {
        guard defaults.object(forKey: "folders") == nil else { return }
        let chosen = defaults.stringArray(forKey: "copyFolders") ?? []
        // One inside a chosen folder is found there, unless the search skips it.
        let known = chosen + paths.filter { path in
            !chosen.contains(path) && !chosen.contains { Self.inside(path, $0) && Self.reached(path, from: $0) }
        }
        guard !known.isEmpty else { return }
        chosen.forEach(stopIgnoring)
        saveFolders(known)
        // Automatic sharing was accepted for the folders of copies only.
        if known.count > chosen.count { setAutoShare(false) }
        defaults.removeObject(forKey: "copyFolders")
    }

    private func saveFolders(_ list: [String]) {
        folders = list
        defaults.set(list, forKey: "folders")
    }

    private func stopIgnoring(inside folder: String) {
        let kept = ignored.filter { !Self.inside(canonicalPath($0), folder) }
        guard kept != ignored else { return }
        ignored = kept
        defaults.set(kept, forKey: "ignoredDiscoveries")
    }

    // Whether `repo find` can get from the folder to a path inside it: not
    // through hidden folders or node_modules, and only so deep.
    private static func reached(_ path: String, from folder: String) -> Bool {
        let steps = path.dropFirst(folder.count).split(separator: "/")
        return steps.count <= 8 && !steps.contains { $0.hasPrefix(".") || $0 == "node_modules" }
    }

    // Certainly gone; one that can't be reached is not.
    private static func missing(_ path: String) -> Bool {
        var info = stat()
        return lstat(path, &info) != 0 && (errno == ENOENT || errno == ENOTDIR)
    }

    private static func inside(_ path: String, _ folder: String) -> Bool {
        path == folder || path.hasPrefix(folder == "/" ? "/" : folder + "/")
    }

    func start() async {
        launched = Date()
        if folders.isEmpty {
            panel = .welcome
            // The first folders are added in the wizard: know the status by then.
            await loadGlobal()
        } else {
            // The status decides whether add() tracks each repository.
            await loadGlobal()
            // Known repositories show at once, with the numbers of the last
            // analysis. Nothing is searched or measured: that waits for the
            // user. One deleted since then leaves with the next search.
            await add(paths.filter { !Self.missing($0) })
            restoreAnalysis()
            await loadDiscovered()
        }
    }

    // Looks in every folder again and measures all of it. Only the user starts it.
    func scan() async {
        // Repositories added one by one need no folder to be measured.
        if !folders.isEmpty { guard await search(folders) else { return } }
        await analyze(repos)
    }

    // MARK: The last analysis, between launches

    private static let keptKey = "lastAnalysis"

    // Saves what is measured now. Called whenever the numbers change.
    private func keepAnalysis() {
        var kept = KeptAnalysis()
        for repo in repos {
            guard let date = lastScan[repo.id], !stale.contains(repo.id) else { continue }
            var trees: [String: Totals] = [:]
            for tree in repo.trees { if let totals = tree.totals { trees[tree.path] = totals } }
            kept.repos[repo.id] = .init(date: date, omitted: repo.omitted, scope: repo.scope, trees: trees)
        }
        kept.copies = copies
        kept.roots = copyRoots.filter { root in copies.contains { $0.roots.contains(root.key) } }
        kept.copyErrors = copyErrors
        kept.copiesChecked = copiesChecked
        kept.copiesSearched = copiesSearched.sorted()
        if let data = try? JSONEncoder().encode(kept) { defaults.set(data, forKey: Self.keptKey) }
    }

    // Puts the kept numbers on the repositories and copies that are still what
    // was measured. A repository whose worktrees were added, removed or
    // replaced since then waits for the next analysis, and so does a copy with a
    // folder that is another directory now.
    private func restoreAnalysis() {
        guard let data = defaults.data(forKey: Self.keptKey),
              let kept = try? JSONDecoder().decode(KeptAnalysis.self, from: data) else { return }
        for i in repos.indices {
            let repo = repos[i]
            guard lastScan[repo.id] == nil, let old = kept.repos[repo.id], old.scope == repo.scope,
                  repo.trees.first.map({ old.trees[$0.path] != nil }) == true else { continue }
            repos[i].trees = repo.trees.map {
                Tree(path: $0.path, branch: $0.branch, totals: $0.totals ?? old.trees[$0.path])
            }
            repos[i].omitted = old.omitted
            lastScan[repo.id] = old.date
            // What Git did while the app was closed starts no measurement. A
            // signal that arrived during this launch stays pending.
            events[repo.id] = repo.event.flatMap { $0 <= launched ? $0 : nil }
        }
        guard copies.isEmpty, copiesChecked == nil else { return }
        func chosen(_ path: String) -> Bool { folders.contains { Self.inside(path, $0) } }
        copies = kept.copies.filter { group in
            !group.roots.isEmpty
                && group.roots.allSatisfy { root in kept.roots[root].map { $0 == DirectoryStamp(path: root) } == true }
                && folders.contains { folder in group.roots.allSatisfy { Self.inside($0, folder) } }
        }
        copyRoots = kept.roots.filter { root in copies.contains { $0.roots.contains(root.key) } }
        copyErrors = kept.copyErrors.filter { chosen($0.key) }
        copiesChecked = kept.copiesChecked
        // With a group left out, what the folders hold is no longer known.
        copiesSearched = copies.count == kept.copies.count ? Set(kept.copiesSearched).intersection(folders) : []
    }

    private func stamp(_ group: CopyGroup) {
        for root in group.roots { copyRoots[root] = DirectoryStamp(path: root) }
    }

    // The app is about to exchange files in these folders: the repositories
    // with a worktree there no longer have the numbers on screen.
    private func touching(_ roots: some Sequence<String>) {
        for repo in repos where lastScan[repo.id] != nil
            && repo.trees.contains(where: { tree in roots.contains { Self.overlap(tree.path, $0) } }) {
            stale.insert(repo.id)
            touched.insert(repo.id)
        }
    }

    // Measures again the repositories the exchange that just ended changed.
    // While something else runs or a panel is open they wait for the next tick.
    private func refreshTouched() async {
        guard busy == nil, panel == nil, !quitting, !touched.isEmpty else { return }
        let list = repos.filter { touched.contains($0.id) }
        touched = []
        guard !list.isEmpty else { return }
        let note = lastActivity
        await refresh(list)
        // What was shared stays on screen, unless the analysis has news.
        if let note, !lastActivityCancelled, list.allSatisfy({ errors[$0.path] == nil }) { lastActivity = note }
    }

    // When the numbers on screen were measured: the oldest of them.
    var analyzedSince: Date? {
        (repos.compactMap { lastScan[$0.id] } + [copiesChecked].compactMap { $0 }).min()
    }

    // MARK: Overview

    // Everything shown, under the innermost chosen folder that holds it. A
    // repository counts with all its worktrees, wherever they are. Bytes count
    // once: a copy inside a worktree, or inside a copy of another group, adds no
    // size, and only what it could share outside that owner adds to the rest.
    var overview: [FolderGroup] {
        var groups = folders.map { FolderGroup(folder: $0) }
        var outside = FolderGroup(folder: nil)
        func home(_ paths: [String]) -> Int? {
            groups.indices.filter { i in paths.allSatisfy { Self.inside($0, folders[i]) } }
                .max { folders[$0].utf8.count < folders[$1].utf8.count }
        }
        for repo in repos {
            let found = groups.indices.first { i in
                findings[folders[i]]?.repositories.contains { $0.common == repo.common } == true
            }
            let linked = repo.trees.compactMap { home([$0.path]) }.max { folders[$0].utf8.count < folders[$1].utf8.count }
            let index = home([repo.path]) ?? linked ?? found
            let measured = lastScan[repo.id] != nil
            func place(_ group: inout FolderGroup) {
                group.repos.append(repo)
                if measured {
                    group.totals = group.totals + repo.totals
                    group.measured = true
                }
            }
            if let index { place(&groups[index]) } else { place(&outside) }
        }
        // Only a repository with numbers has counted what is inside it.
        let trees = repos.filter { lastScan[$0.id] != nil }.flatMap { repo in repo.trees.map { (path: $0.path, owner: repo.id) } }
        for group in copies {
            guard let index = home(group.roots) ?? group.roots.first.flatMap({ home([$0]) }) else { continue }
            groups[index].copies.append(group)
            groups[index].measured = true
            var owners: Set<String> = []
            for copy in group.trees {
                let owner = trees.first { Self.inside(copy.path, $0.path) }?.owner
                    ?? copies.first { other in
                        other.id != group.id && other.trees.contains { Self.inside(copy.path, $0.path) }
                    }?.id
                var part = copy.totals
                if let owner {
                    part.size = 0
                    part.files = 0
                    // The owner's own analysis compares what is inside it: what
                    // this copy shares with the ones before it is new only for
                    // the first copy of each owner.
                    if !owners.insert(owner).inserted {
                        part.shared = 0
                        part.potential = 0
                    }
                }
                groups[index].totals = groups[index].totals + part
            }
        }
        for key in copyErrors.keys.sorted() {
            if let index = home([key]) { groups[index].errors.append(key) }
        }
        return groups + (outside.repos.isEmpty ? [] : [outside])
    }

    // Measures the repositories (those never measured, unless told which), then
    // the copies. Canceling one skips the next.
    func analyze(_ list: [Repo]? = nil) async {
        guard busy == nil else { return }
        needsAnalysis = false
        lastActivity = nil
        lastActivityCancelled = false
        await refresh(list ?? repos.filter { lastScan[$0.id] == nil })
        guard !lastActivityCancelled else { return }
        await measureCopies()
    }

    // The guide closes and its analysis starts in one step, so nothing
    // automatic gets in between.
    func finishGuide() async {
        panel = nil
        await analyzeFound()
    }

    // The last step of the guide: looks in the folders whose search did not
    // end, then measures what was found.
    func analyzeFound() async {
        let unsearched = folders.filter { findings[$0] == nil }
        if !unsearched.isEmpty { guard await search(unsearched) else { return } }
        await analyze()
    }

    // Discoveries the app has not dealt with: neither a tracked repository nor
    // one the user chose to ignore.
    var visibleDiscoveries: [Discovery] {
        Self.filter(discovered, repos: repos, ignored: ignored)
    }

    static func filter(_ list: [Discovery], repos: [Repo], ignored: [String]) -> [Discovery] {
        let hidden = Set((repos.map(\.common) + ignored).map(canonicalPath))
        return list.filter { !hidden.contains(canonicalPath($0.common)) }
    }

    // An offer is shown only while the repository's latest refresh succeeded
    // with measurements; a failed scan hides it until the next good one.
    var visibleOffers: [(repo: Repo, offer: WorktreeOffer)] {
        offers.compactMap { offer in
            guard let repo = repos.first(where: { $0.id == offer.repo }),
                  repo.global != .covered, repo.measured, lastScan[repo.id] != nil,
                  selected == nil || selected == repo.id else { return nil }
            return (repo, offer)
        }
    }

    func pick() async {
        let picker = NSOpenPanel()
        picker.canChooseFiles = false
        picker.canChooseDirectories = true
        picker.allowsMultipleSelection = true
        picker.prompt = String(localized: "Add")
        picker.message = String(localized: "Choose as many folders as you like. mac-apfs-tool finds the repositories and copies inside them.")
        if picker.runModal() == .OK {
            await addFolders(picker.urls.map(\.path))
        }
    }

    // Remembers the folders and looks in them right away. Choosing a folder also
    // brings back the repositories ignored inside it.
    func addFolders(_ chosen: [String]) async {
        guard busy == nil else { return }
        var list: [String] = []
        for folder in chosen.map(canonicalPath) where !list.contains(folder) { list.append(folder) }
        let new = list.filter { !folders.contains($0) }
        if !new.isEmpty {
            saveFolders(folders + new)
            startWatching()
        }
        await search(list, restoring: true)
    }

    // Everything that came only from this folder leaves with it. Nothing on disk
    // changes, and nothing is ignored: adding the folder again brings it back.
    func removeFolder(_ folder: String) {
        guard busy == nil, folders.contains(folder) else { return }
        let found = Set(findings[folder]?.repositories.map(\.common) ?? [])
        saveFolders(folders.filter { $0 != folder })
        findings[folder] = nil
        startWatching()
        let others = Set(findings.values.flatMap { $0.repositories.map(\.common) })
        func kept(_ path: String) -> Bool { folders.contains { Self.inside(path, $0) } }
        // Before a search nothing says where each repository was found: any
        // worktree inside a folder ties the repository to it.
        for repo in repos where found.contains(repo.common) || repo.trees.contains(where: { Self.inside($0.path, folder) }) {
            if !others.contains(repo.common) && !repo.trees.contains(where: { kept($0.path) }) { release(repo.path) }
        }
        // Repositories that could not be read are only known by their path.
        for path in paths where !repos.contains(where: { $0.path == path }) && Self.inside(path, folder) && !kept(path) {
            release(path)
        }
        if folders.isEmpty { (paths + repos.map(\.path)).forEach { release($0) } }
        // A group only partly inside another folder is another group there.
        let gone = copies.filter { group in !folders.contains { f in group.roots.allSatisfy { Self.inside($0, f) } } }
        copies.removeAll { group in gone.contains { $0.id == group.id } }
        copyErrors = copyErrors.filter { kept($0.key) }
        if gone.contains(where: { $0.roots.contains(where: kept) }) { needsAnalysis = true }
        if folders.isEmpty { copiesChecked = nil }
        keepAnalysis()
    }

    // What one folder holds. `repo find` lists one root per repository (a lone
    // repository or worktree lists itself); the copies are groups by name only.
    struct Findings {
        var repositories: [(root: String, common: String)] = []
        var copies: [[String]] = []
        var dependencies: [[String]] = []
        // Items that could not be read may hide some.
        var skipped = false
        var error: String?
        var empty: Bool { repositories.isEmpty && copies.isEmpty && dependencies.isEmpty }
    }

    // Finds what the folders hold, without measuring it, and adds the
    // repositories with all their worktrees, including those outside the folder.
    // Read-only and cancellable (a folder on a stalled volume would otherwise
    // keep the app busy); a canceled search changes nothing. Returns whether it
    // ran to the end. `restoring` also brings back ignored repositories, for
    // worktrees whose repository is outside the folder.
    @discardableResult
    func search(_ list: [String], restoring: Bool = false) async -> Bool {
        guard busy == nil, !list.isEmpty else { return false }
        let token = CancelToken()
        batch = token
        canCancel = true
        cancelling = false
        lastActivity = nil
        lastActivityCancelled = false
        var results: [String: Findings] = [:]
        for folder in list {
            busy = String(localized: "Looking in \((folder as NSString).lastPathComponent)…")
            var found = Findings()
            do {
                let repositories = try await native.request(["repo", "find", folder], as: FoundRepositories.self, cancel: token)
                found.repositories = repositories.repositories.map { ($0.root, $0.common) }
                found.skipped = repositories.skipped > 0
                // Copies are looked for around repositories, not in a folder
                // that is one.
                let copies = try await native.request(["copies", "find", folder], as: FoundCopies.self, cancel: token)
                found.copies = copies.groups.map(\.roots)
                let installed = try await native.request(["copies", "deps", folder], as: FoundDependencies.self, cancel: token)
                found.dependencies = installed.groups.map { $0.roots.map(\.path) }
                found.skipped = found.skipped || copies.skipped > 0 || installed.skipped > 0
            } catch is ScanCancelled {
                break
            } catch { found.error = error.localizedDescription }
            // A cancel that lands after the child finished still wins.
            if token.isCancelled || Task.isCancelled { break }
            // What a folder read only in part held before still belongs to it.
            if found.error != nil || found.skipped {
                let failed = found.error != nil, seen = Set(found.repositories.map(\.common))
                found.repositories += (findings[folder]?.repositories ?? []).filter {
                    !seen.contains($0.common) && (failed || !Self.missing($0.root) && !Self.missing($0.common))
                }
            }
            results[folder] = found
        }
        batch = nil
        canCancel = false
        cancelling = false
        busy = nil
        if token.isCancelled || Task.isCancelled {
            lastActivity = String(localized: "Search canceled · \(Date().formatted(date: .omitted, time: .standard))")
            lastActivityCancelled = true
            return false
        }
        findings.merge(results) { $1 }
        needsAnalysis = true
        // Measured before this search: "nothing found" is no longer known.
        copiesSearched.subtract(results.keys)
        if restoring {
            results.keys.forEach(stopIgnoring)
            let found = Set(results.values.flatMap { $0.repositories.map(\.common) })
            let kept = ignored.filter { !found.contains(canonicalPath($0)) }
            if kept != ignored {
                ignored = kept
                defaults.set(kept, forKey: "ignoredDiscoveries")
            }
        }
        var new: [(root: String, common: String)] = []
        let hidden = Set(ignored.map(canonicalPath))
        for entry in results.values.flatMap(\.repositories)
        where !hidden.contains(entry.common) && !repos.contains(where: { $0.common == entry.common })
            && !new.contains(where: { Array($0.root.utf8) == Array(entry.root.utf8) }) {
            new.append(entry)
        }
        new.sort { $0.root < $1.root }
        // Each root must still belong to the repository the walk saw. Both paths
        // come canonical from the CLI, so they are compared as given: resolving
        // them again could follow a link to another repository.
        if !new.isEmpty {
            await adding(new.map(\.root), expected: { _, root in
                new.first { Array($0.root.utf8) == Array(root.utf8) }.map { (common: $0.common, exact: true) }
            })
        }
        // Repositories deleted from a folder that could be read leave the list.
        for path in Set(paths + repos.map(\.path)) {
            let common = repos.first { $0.path == path }?.common
            let gone = Self.missing(path) || (common.map(Self.missing)
                ?? (Self.missing(path + "/.git") && Self.missing(path + "/HEAD")))
            if gone, results.contains(where: { $0.value.error == nil && Self.inside(path, $0.key) }) { release(path) }
        }
        // A folder that is just a repository or worktree of one found in a folder
        // around it adds nothing. One read only in part may just remember it.
        let redundant = folders.filter { folder in
            guard let own = findings[folder]?.repositories, own.count == 1, own[0].root == folder else { return false }
            return folders.contains { other in
                other != folder && Self.inside(folder, other)
                    && findings[other]?.error == nil && findings[other]?.skipped == false
                    && findings[other]?.repositories.contains { $0.common == own[0].common } == true
            }
        }
        if !redundant.isEmpty {
            saveFolders(folders.filter { !redundant.contains($0) })
            redundant.forEach { findings[$0] = nil }
            startWatching()
        }
        // With every folder read in full, a repository in none of them came from
        // a folder removed before it was searched.
        if folders.allSatisfy({ findings[$0].map { $0.error == nil && !$0.skipped } == true }) {
            let found = Set(findings.values.flatMap { $0.repositories.map(\.common) })
            for repo in repos where !found.contains(repo.common) && !folders.contains(where: { Self.inside(repo.path, $0) }) {
                release(repo.path)
            }
        }
        // What the search no longer vouches for is not kept either.
        keepAnalysis()
        return true
    }

    // The repositories found in a folder: those the app shows and those ignored.
    func repositories(in folder: String) -> (shown: Int, ignored: Int) {
        let hidden = Set(ignored.map(canonicalPath))
        let found = findings[folder]?.repositories ?? []
        let out = found.filter { hidden.contains($0.common) }.count
        return (found.count - out, out)
    }

    // `expectingCommon` is for a repository found by the global hook: the folder
    // must still belong to the repository that was recorded, or nothing is added
    // (and nothing is tracked).
    enum AddResult: Equatable {
        case added
        // The folder belongs to another repository than the one expected.
        case mismatch
        // The folder could not be inspected. `folderGone`: it no longer exists.
        case failed(String, folderGone: Bool)
        case busy
    }

    private struct CommonChanged: LocalizedError {
        var errorDescription: String? { String(localized: "The repository in the folder changed since Git registered it.") }
    }

    // One result per candidate, in order.
    @discardableResult
    func add(_ candidates: [String], expectingCommon: String? = nil) async -> [AddResult] {
        guard busy == nil else { return candidates.map { _ in .busy } }
        return await adding(candidates, expected: { _, _ in expectingCommon.map { (common: $0, exact: false) } })
    }

    // `expected(repo, candidate)` names the common directory the candidate must
    // still have, if any, and whether to compare it exactly as given (paths the CLI
    // already canonicalized) or after resolving both. The caller has checked that nothing else is running;
    // the store stays busy until the last candidate is done.
    @discardableResult
    private func adding(_ candidates: [String],
                        expected want: (Repo, String) -> (common: String, exact: Bool)?) async -> [AddResult] {
        defer { busy = nil }
        // Tracking depends on the status: never decide without it.
        if globalHook == nil {
            busy = String(localized: "Checking the global Git hook…")
            await loadGlobal()
        }
        func expected(_ repo: Repo, _ path: String) throws {
            guard let want = want(repo, path) else { return }
            // Bytes, not String ==: Swift equates composed and decomposed
            // spellings that a file system may keep as different names.
            let same = want.exact ? Array(repo.common.utf8) == Array(want.common.utf8)
                : canonicalPath(repo.common) == canonicalPath(want.common)
            if !same { throw CommonChanged() }
        }
        var results: [AddResult] = []
        for path in candidates {
            busy = String(localized: "Finding worktrees for \((path as NSString).lastPathComponent)…")
            do {
                var repo = try await native.run(["repo", "inspect", path])
                errors[path] = nil
                try expected(repo, path)
                // A forget of this repository may still be untracking it. What is
                // tracked and added is the answer after it, so that one is checked.
                if let pending = pendingUntrack.removeValue(forKey: canonicalPath(repo.common)) {
                    await pending.value
                    repo = try await native.run(["repo", "inspect", path])
                    try expected(repo, path)
                }
                // With the global hook in place, a repository without its marker
                // gets one, unless its effective coverage keeps it out.
                if globalHook?.tracks == true, repo.needsMarker {
                    busy = String(localized: "Registering \(repo.name) with the global hook…")
                    do { repo = try await tracked(repo) }
                    catch { errors[repo.path] = error.localizedDescription }
                }
                if let i = repos.firstIndex(where: { $0.id == repo.id }) {
                    repos[i].adoptCoverage(from: repo)
                } else { repos.append(repo) }
                reconcileWorktrees(repo)
                if path != repo.path { paths.removeAll { $0 == path } }
                if !paths.contains(repo.path) { paths.append(repo.path) }
                results.append(.added)
            } catch {
                errors[path] = error.localizedDescription
                results.append(error is CommonChanged
                               ? .mismatch
                               : .failed(error.localizedDescription, folderGone: !FileManager.default.fileExists(atPath: path)))
            }
        }
        selected = nil
        return results
    }

    // `hooks track` answers with the repository, now with its coverage.
    private func tracked(_ repo: Repo) async throws -> Repo {
        let response = try await native.run(["hooks", "track", repo.path])
        guard response.id == repo.id else {
            throw Failure.changed
        }
        var updated = repo
        updated.adoptCoverage(from: response)
        return updated
    }

    private func apply(_ response: Repo, to repo: Repo) throws {
        guard response.id == repo.id, let i = repos.firstIndex(where: { $0.id == repo.id }) else {
            throw Failure.changed
        }
        repos[i].adoptCoverage(from: response)
    }

    // Whenever the status says the hook tracks, a repository the app holds but
    // that has no marker is registered (it may have been added before the status
    // was known, or while another window installed the hook). Excluded and
    // user-disabled repositories are left alone (by effective coverage, not by
    // the app's exclusion: a partly excluded repository still needs its marker).
    private func reconcileTracking() async {
        guard globalHook?.tracks == true else { return }
        let pending = repos.filter(\.needsMarker)
        guard !pending.isEmpty else { return }
        let owner = busy == nil
        defer { if owner { busy = nil } }
        for repo in pending {
            guard globalHook?.tracks == true else { return }
            if owner { busy = String(localized: "Registering \(repo.name) with the global hook…") }
            do {
                let updated = try await tracked(repo)
                if let i = repos.firstIndex(where: { $0.id == repo.id }) { repos[i].adoptCoverage(from: updated) }
                errors[repo.path] = nil
            } catch { errors[repo.path] = error.localizedDescription }
        }
    }

    // Ignoring one repository keeps its files and hooks, and keeps it out of the
    // next searches until its folder is added again.
    @discardableResult
    func forget(_ path: String) -> Task<Void, Never>? {
        let found = findings.values.lazy.flatMap(\.repositories).first { $0.root == path }?.common
        if let common = repos.first(where: { $0.path == path })?.common ?? found { remember(common) }
        return release(path)
    }

    // Stops following a repository. The marker is removed in the background
    // (best effort; the CLI keeps it when local hooks still use it).
    @discardableResult
    private func release(_ path: String) -> Task<Void, Never>? {
        var untrack: Task<Void, Never>?
        if let repo = repos.first(where: { $0.path == path }) {
            if selected == repo.id { selected = nil }
            events[repo.id] = nil
            lastScan[repo.id] = nil
            stale.remove(repo.id)
            touched.remove(repo.id)
            repos.removeAll { $0.id == repo.id }
            offers.removeAll { $0.repo == repo.id }
            knownTrees[repo.id] = nil
            let native = native
            let task = Task { _ = try? await native.run(["hooks", "untrack", repo.path]) }
            pendingUntrack[canonicalPath(repo.common)] = task
            untrack = task
        }
        paths.removeAll { $0 == path }
        errors[path] = nil
        if untrack != nil { keepAnalysis() }
        return untrack
    }

    // MARK: Global Git hook

    // The status of the global hook. Several callers may overlap (launch, panel
    // appearing, an action finishing): only the newest answer is applied.
    func loadGlobal() async {
        globalGeneration += 1
        let generation = globalGeneration
        do {
            let status = try await native.request(["hooks", "global", "status"], as: GlobalHook.self)
            guard generation == globalGeneration else { return }
            globalHook = status
            globalError = nil
        } catch {
            guard generation == globalGeneration else { return }
            globalHook = nil
            globalError = error.localizedDescription
            return
        }
        await reconcileTracking()
    }

    // What a failed request against the discovery queue reports, worded whole.
    private enum DiscoveryFailure {
        case read, drop(String), clear

        func message(_ error: String) -> String {
            switch self {
            case .read: String(localized: "Couldn't read the repositories found: \(error)")
            case .drop(let name): String(localized: "Couldn't remove \(name) from the repositories found: \(error)")
            case .clear: String(localized: "Couldn't clear the list of repositories found: \(error)")
            }
        }
    }

    // One request against the discovery queue. Requests run one after the other,
    // in the order they were made, so what the last one read is what the queue
    // holds. Only the newest one publishes, and a failure is reported, never
    // swallowed. After a failed drop or clear the list is read again, keeping
    // the message.
    private func queue(_ arguments: [String], failure: DiscoveryFailure, reload: Bool = false) async {
        let previous = discoveryTail
        let turn = Task { @MainActor in
            await previous?.value
            await self.request(arguments, failure: failure, reload: reload)
        }
        discoveryTail = turn
        await turn.value
    }

    // The request itself, inside its turn in the queue.
    private func request(_ arguments: [String], failure: DiscoveryFailure, reload: Bool) async {
        discoveryGeneration += 1
        let generation = discoveryGeneration
        do {
            let list = try await native.request(["hooks", "discovered"] + arguments, as: DiscoveryList.self)
            guard generation == discoveryGeneration else { return }
            discovered = list.items
            discoveryError = nil
        } catch {
            guard generation == discoveryGeneration else { return }
            let message = failure.message(error.localizedDescription)
            discoveryError = message
            guard reload else { return }
            await request(["list"], failure: .read, reload: false)
            if discoveryError == nil { discoveryError = message }
        }
    }

    func loadDiscovered() async {
        await queue(["list"], failure: .read)
    }

    // Status and discovery, as the Setup panel shows them.
    func loadSetup() async {
        guard busy == nil else { return }
        await loadGlobal()
        await loadDiscovered()
    }

    enum GlobalAction: String { case install, remove, repair }

    func installGlobal() async { await changeGlobal(.install) }
    func removeGlobal() async { await changeGlobal(.remove) }
    func repairGlobal() async { await changeGlobal(.repair) }

    private func changeGlobal(_ action: GlobalAction) async {
        guard busy == nil else { return }
        guard let status = globalHook else {
            globalError = String(localized: "Check the global hook status before changing it.")
            return
        }
        hookActivity = nil
        busy = switch action {
        case .install: String(localized: "Turning on the global Git hook…")
        case .remove: String(localized: "Removing the global Git hook…")
        case .repair: String(localized: "Repairing the global Git hook…")
        }
        defer { busy = nil }
        globalGeneration += 1   // an older status must not replace this result
        var failures = 0
        var failure: String?
        var notes: [String] = []
        do {
            // The CLI refuses when the destination or its resolved target changed
            // since this status. The target is always pinned (a regular file is
            // its own target).
            let arguments = action == .repair ? ["hooks", "global", "repair"]
                : ["hooks", "global", action.rawValue, "--destination", status.destination,
                   "--target", status.destinationTarget ?? status.destination]
            let response = try await native.request(arguments, as: GlobalHook.self)
            globalHook = response
            globalError = nil
            // What the action itself reported (say, a hook file kept because it
            // is not the app's, which Git may still read through another
            // include). The status read afterwards does not repeat it.
            notes = response.reasons
            for repo in repos {
                guard let i = repos.firstIndex(where: { $0.id == repo.id }) else { continue }
                do {
                    switch action {
                    case .install:
                        // The coverage held now predates the hook (off, or stale
                        // after a removal): read it again, then track by it, so a
                        // partly excluded repository is registered too.
                        busy = String(localized: "Checking \(repo.name)…")
                        try apply(try await native.run(["hooks", "status", repo.path]), to: repos[i])
                        guard let j = repos.firstIndex(where: { $0.id == repo.id }), repos[j].needsMarker else { break }
                        busy = String(localized: "Registering \(repo.name) with the global hook…")
                        let updated = try await tracked(repos[j])
                        if let k = repos.firstIndex(where: { $0.id == repo.id }) { repos[k].adoptCoverage(from: updated) }
                    case .remove, .repair:
                        // Removal leaves the markers. Read the coverage again.
                        busy = String(localized: "Checking \(repo.name)…")
                        try apply(try await native.run(["hooks", "status", repo.path]), to: repo)
                    }
                    errors[repo.path] = nil
                } catch {
                    failures += 1
                    errors[repo.path] = error.localizedDescription
                }
            }
        } catch {
            failure = error.localizedDescription
        }
        await loadGlobal()
        await loadDiscovered()
        if let failure {
            globalError = failure
            return
        }
        // A status that could not be read afterwards keeps its error, and the
        // action is not announced: nothing confirms what it left.
        guard let after = globalHook else { return }
        let shown = after.state == .conflict ? after.reasons : []
        let unshown = notes.filter { !shown.contains($0) }
        if !unshown.isEmpty { globalError = unshown.joined(separator: " ") }
        // A conflict left behind is not a success: the card lists its reasons.
        guard after.state != .conflict else { return }
        let done = switch action {
        case .install: String(localized: "Global hook turned on")
        case .remove: String(localized: "Global hook removed")
        case .repair: String(localized: "Global hook repaired")
        }
        hookActivity = failures == 0 ? done : plural("%2$@ · %1$lld repositories failed", failures, done)
    }

    func exclude(_ repo: Repo) async { await setExcluded(repo, true) }
    func include(_ repo: Repo) async { await setExcluded(repo, false) }

    private func setExcluded(_ repo: Repo, _ excluded: Bool) async {
        guard busy == nil else { return }
        hookActivity = nil
        busy = excluded ? String(localized: "Excluding \(repo.name) from the global hook…")
                        : String(localized: "Including \(repo.name) in the global hook…")
        defer { busy = nil }
        do {
            let response = try await native.run(["hooks", excluded ? "exclude" : "include", repo.path])
            try apply(response, to: repo)
            hookActivity = String(localized: "\(repo.name) · Global hook · \((response.global ?? .unknown).label)")
            errors[repo.path] = nil
        } catch { errors[repo.path] = error.localizedDescription }
    }

    // MARK: Discovery

    private func remember(_ common: String) {
        guard !ignored.contains(where: { canonicalPath($0) == canonicalPath(common) }) else { return }
        ignored.append(common)
        defaults.set(ignored, forKey: "ignoredDiscoveries")
    }

    // Looks again, so the ones inside the folders come back.
    func showIgnored() async {
        guard busy == nil else { return }
        ignored = []
        defaults.removeObject(forKey: "ignoredDiscoveries")
        await search(folders)
    }

    // Drops exactly this record (common directory and root, as the queue holds
    // them). The app always runs the CLI it ships with, which takes both.
    private func drop(_ item: Discovery) async {
        await queue(["drop", item.common, item.root],
                    failure: .drop((item.root as NSString).lastPathComponent), reload: true)
    }

    // The record is spent when the folder was added, or is no longer the
    // repository the hook saw or is gone: then nothing is tracked and the user
    // is told. Any other failure (the folder exists, it just could not be
    // inspected) keeps the record and shows the error.
    func adopt(_ item: Discovery) async {
        guard busy == nil else { return }
        let result = await add([item.root], expectingCommon: item.common).first ?? .busy
        let name = (item.root as NSString).lastPathComponent
        func spent(_ message: String) async {
            errors[item.root] = nil
            await drop(item)
            // After the drop, so a failed drop keeps its own message in front.
            if discoveryError == nil { discoveryError = message }
        }
        switch result {
        case .busy: return
        case .added:
            // Found by Git outside every folder: its own folder joins the list.
            let root = canonicalPath(item.root)
            if !folders.contains(where: { Self.inside(root, $0) }) {
                saveFolders(folders + [root])
                startWatching()
            }
            needsAnalysis = true
            await drop(item)
        case .mismatch:
            await spent(String(localized: "\(name) was not added and left the list: the repository in the folder changed since Git registered it."))
        case .failed(_, folderGone: true):
            await spent(String(localized: "\(name) was not added and left the list: the folder is not available."))
        case .failed(let message, folderGone: false):
            errors[item.root] = nil
            discoveryError = String(localized: "\(name) was not added: \(message)")
        }
    }

    func ignore(_ item: Discovery) async {
        remember(item.common)
        await drop(item)
    }

    func clearDiscovered() async {
        await queue(["clear"], failure: .clear, reload: true)
    }

    // MARK: New worktrees

    // Compares a repository's worktrees with the ones seen before. The first
    // sight only records them. A later, measured result with new worktrees and
    // duplicate bytes becomes an offer; the new paths stay unseen until the
    // offer is dismissed or consolidation leaves nothing to share.
    //
    // Known trees follow the current inventory: a path that vanished drops out,
    // so a worktree recreated there is new again, and so is one whose path is
    // known but whose directory is another one now (deleted and created again
    // between two looks). Preferences from before directories were stamped keep
    // their paths as known, and get the stamps on the next save. After a
    // consolidation that ran, every current tree counts as seen and the offer
    // is gone. A repository the global hook covers never gets an offer.
    func reconcileWorktrees(_ repo: Repo, consolidated: Bool = false) {
        var current: [String: KnownTree] = [:]
        for tree in repo.trees where current[tree.path] == nil {
            current[tree.path] = KnownTree(path: tree.path, stamp: DirectoryStamp(path: tree.path))
        }
        guard let stored = knownTrees[repo.id] else {
            knownTrees[repo.id] = current
            return
        }
        var known: [String: KnownTree] = [:]
        for (path, now) in current {
            guard let old = stored[path], old.matches(now.stamp) else { continue }
            known[path] = KnownTree(path: path, stamp: now.stamp ?? old.stamp)
        }
        defer { if known != stored { knownTrees[repo.id] = known } }
        // The global hook shares a new worktree's files before Git returns, so
        // whatever is still duplicated there is not worth an interruption.
        if consolidated || repo.global == .covered {
            known = current
            offers.removeAll { $0.repo == repo.id }
            return
        }
        guard repo.measured else { return }
        let fresh = Set(current.keys).subtracting(known.keys)
        if fresh.isEmpty {
            offers.removeAll { $0.repo == repo.id }
        } else if repo.totals.potential > 0 {
            let stamps = current.filter { fresh.contains($0.key) }.compactMapValues(\.stamp)
            let offer = WorktreeOffer(repo: repo.id, paths: fresh.sorted(), stamps: stamps)
            if let i = offers.firstIndex(where: { $0.repo == repo.id }) { offers[i] = offer } else { offers.append(offer) }
        } else {
            for path in fresh { known[path] = current[path] }
            offers.removeAll { $0.repo == repo.id }
        }
    }

    // Marks the directories the offer described as seen. One replaced while the
    // offer was on screen keeps its old stamp, so the next look offers it again.
    func dismissOffer(_ offer: WorktreeOffer) {
        var known = knownTrees[offer.repo] ?? [:]
        for path in offer.paths { known[path] = KnownTree(path: path, stamp: offer.stamps[path] ?? DirectoryStamp(path: path)) }
        knownTrees[offer.repo] = known
        offers.removeAll { $0.repo == offer.repo }
    }

    // Opens the usual consolidation confirmation. Nothing changes until the
    // user confirms there, and cancelling it keeps the offer: it goes away only
    // when a consolidation of the repository has run, or on Dismiss.
    func acceptOffer(_ offer: WorktreeOffer) {
        guard busy == nil, let repo = repos.first(where: { $0.id == offer.repo }),
              repo.global != .covered else { return }
        panel = .confirm([repo])
    }

    // MARK: Dependency folders

    // Turning it off stops a look at once; an exchange already running ends its
    // group and nothing else starts.
    func setAutoShare(_ on: Bool) {
        autoShare = on
        defaults.set(on, forKey: "autoShareDependencies")
        if !on { automatic?.cancel() }
        startWatching()
    }

    // Quitting stops a scan at once and waits for a running consolidation.
    // Returns whether there is one to wait for.
    func beginQuitting() -> Bool {
        quitting = true
        batch?.cancel()
        return deduplicating
    }

    func finishBeforeQuitting() async {
        while deduplicating { try? await Task.sleep(for: .milliseconds(100)) }
    }

    // Also looks once soon: folders may have changed while the app was closed.
    // Not right away, because an edit in progress shows only in the events.
    private func startWatching(stalled: Bool = false) {
        if !stalled { stalls = 0 }
        watch?.stop()
        watch = nil
        folderEvents = DependencyPlan.Events(since: Int(Date().timeIntervalSince1970), dirty: folderEvents.dirty)
        nextLook = .distantFuture
        periodicLook = .distantFuture
        guard autoShare, !folders.isEmpty else { return }
        watch = makeWatch(folders) { [weak self] in self?.dependenciesChanged($0) }
        periodicLook = Date().addingTimeInterval(1800)
        nextLook = Date().addingTimeInterval(TimeInterval(DependencyPlan.quiet))
    }

    // An empty set: something changed, but the system could not tell where.
    func dependenciesChanged(_ roots: Set<String>, at now: Date = Date()) {
        guard autoShare else { return }
        folderEvents.record(roots, known: settled.keys, at: Int(now.timeIntervalSince1970))
        nextLook = min(periodicLook, now.addingTimeInterval(TimeInterval(DependencyPlan.quiet)))
    }

    // Shares what changed with a copy already shared, never the whole group
    // again. Folders still changing are looked at again once they can be quiet;
    // a failure is shown and waits for the next event or the periodic look.
    func shareDependencies(now: Date = Date()) async {
        await shareQuietDependencies(now: now)
        await refreshTouched()
    }

    private func shareQuietDependencies(now: Date) async {
        guard autoShare, !quitting, busy == nil, panel == nil, now >= nextLook else { return }
        // Without the events nothing tells whether a folder is quiet. Try to
        // watch again, which also starts the five minutes again.
        guard watch != nil else { return startWatching() }
        // Events coalesce and can be missed: look again now and then regardless.
        periodicLook = now.addingTimeInterval(1800)
        nextLook = periodicLook
        let token = CancelToken()
        batch = token
        automatic = token
        canCancel = true
        cancelling = false
        busy = String(localized: "Checking dependency folders…")
        defer {
            busy = nil
            progress = nil
            batch = nil
            automatic = nil
            canCancel = false
            cancelling = false
            deduplicating = false
        }
        var freed: Int64 = 0
        var retry = false
        var written: Set<String> = []
        search: for folder in folders {
            // The folder as the user chose it: one replaced by a link would lead
            // somewhere else.
            guard canonicalPath(folder) == folder else { continue }
            do {
                let found = try await native.request(["copies", "deps", folder], as: FoundDependencies.self, cancel: token)
                let moment = Int(now.timeIntervalSince1970)
                retry = retry || DependencyPlan.waiting(found.groups, settled: settled, events: folderEvents, now: moment)
                for group in found.groups {
                    guard let roots = DependencyPlan.roots(group, settled: settled, events: folderEvents, now: moment),
                          roots.allSatisfy({ $0.hasPrefix(folder + "/") }) else { continue }
                    let name = CopyTree(path: roots[1], totals: Totals()).name
                    busy = String(localized: "Sharing \(name)")
                    let before = folderEvents
                    do {
                        let scan = try await native.request(["copies", "scan"] + roots, as: CopyGroup.self, cancel: token) {
                            self.progress = $0
                        }
                        // Someone started changing them during the analysis. Without
                        // the answer of the watch nothing says they are quiet.
                        var known = true
                        if scan.totals.potential > 0 {
                            known = await watch?.catchUp() ?? false
                            if known { stalls = 0 }
                        }
                        if token.isCancelled || Task.isCancelled { throw ScanCancelled() }
                        if watch?.stalled == true {
                            // The system stopped answering this watch, so the
                            // look ends here. Another watch starts the quiet
                            // time again; after three in a row the looks stop
                            // until the folders or the switch change.
                            stalls += 1
                            if stalls < 3 { startWatching(stalled: true) } else {
                                watch?.stop()
                                watch = nil
                                nextLook = .distantFuture
                                periodicLook = .distantFuture
                            }
                            retry = false
                            break search
                        }
                        if !known || !roots.allSatisfy({ folderEvents.unchanged($0, since: before) }) {
                            retry = true
                            continue
                        }
                        if scan.totals.potential > 0 {
                            // From here on files are exchanged: never cancellable.
                            if token.isCancelled || Task.isCancelled || !autoShare || quitting { throw ScanCancelled() }
                            canCancel = false
                            deduplicating = true
                            defer {
                                canCancel = true
                                deduplicating = false
                            }
                            written.formUnion(roots)
                            touching(roots)
                            let done = try await native.request(["copies", "dedup", "--offline", scan.scope] + roots,
                                                                as: CopyGroup.self) { self.progress = $0 }
                            freed += max(0, scan.totals.potential - done.totals.potential)
                        }
                        copyErrors[roots[1]] = nil
                    } catch let error where !(error is ScanCancelled) {
                        copyErrors[roots[1]] = error.localizedDescription
                        continue
                    }
                    // Sharing itself touches the folders. Remember the state it
                    // left right away, unless something newer is already there.
                    let finished = Int(Date().timeIntervalSince1970)
                    let after = try await native.request(["copies", "deps", folder], as: FoundDependencies.self, cancel: token)
                    var states = settled
                    for root in after.groups.flatMap(\.roots) where roots.contains(root.path) {
                        guard root.changed <= finished else {
                            retry = true
                            continue
                        }
                        states[root.path] = root.changed
                        // The events of the exchange itself cost one more look,
                        // which then finds nothing to share. They can't be told
                        // from an edit.
                        if folderEvents.unchanged(root.path, since: before) { folderEvents.dirty.remove(root.path) }
                    }
                    settled = states
                }
            } catch {
                if error is ScanCancelled || token.isCancelled { break search }
                copyErrors[folder] = error.localizedDescription
            }
        }
        if retry && autoShare {
            nextLook = min(nextLook, now.addingTimeInterval(TimeInterval(DependencyPlan.quiet)))
        }
        if freed > 0 {
            lastActivityCancelled = false
            lastActivity = String(localized: "Dependencies shared automatically · \(bytes(freed)) · \(Date().formatted(date: .omitted, time: .standard))")
        }
        // The numbers on screen no longer describe the folders just shared.
        for group in copies where group.roots.contains(where: { a in written.contains { Self.overlap(a, $0) } }) {
            busy = String(localized: "Checking dependency folders…")
            let fresh = try? await native.request(["copies", "scan"] + group.roots, as: CopyGroup.self, cancel: token) {
                self.progress = $0
            }
            guard let i = copies.firstIndex(where: { $0.id == group.id }) else { continue }
            if let fresh {
                copies[i] = fresh
                stamp(fresh)
            } else { copies.remove(at: i) }
        }
        if !written.isEmpty { keepAnalysis() }
    }

    // MARK: Copies outside Git

    // Measures the groups the search found by name. Read-only and cancellable; a
    // canceled one keeps the previous results.
    private func measureCopies() async {
        guard busy == nil, !findings.isEmpty else { return }
        let token = CancelToken()
        batch = token
        canCancel = true
        cancelling = false
        defer {
            busy = nil
            progress = nil
            batch = nil
            canCancel = false
            cancelling = false
        }
        func stopped() -> Bool { token.isCancelled || Task.isCancelled }
        func cancelled() {
            lastActivity = String(localized: "Search for copies canceled · \(Date().formatted(date: .omitted, time: .standard))")
            lastActivityCancelled = true
        }
        var failures: [String: String] = [:]
        var found: [[String]] = [], dependencies: [[String]] = []
        for folder in folders {
            guard let finding = findings[folder] else { continue }
            if let error = finding.error {
                failures[folder] = error
            } else if finding.skipped {
                failures[folder] = String(localized: "Some items in this folder couldn't be read, so something may be missing.")
            }
            found += finding.copies
            dependencies += finding.dependencies
        }
        // Copies of a project are measured with their dependencies: only one of
        // them stands for the group when others outside it have the same ones.
        var groups = Self.distinct(found)
        let projects = groups
        groups += Self.distinct(dependencies.map { roots in
            var counted: Set<Int> = []
            return roots.filter { root in
                guard let i = projects.firstIndex(where: { $0.contains { Self.overlap($0, root) } }) else { return true }
                return counted.insert(i).inserted
            }
        }.filter { $0.count > 1 })
        var measured: [CopyGroup] = []
        // Kept with the results: a canceled analysis changes neither.
        var stamps: [String: DirectoryStamp] = [:]
        for (index, roots) in groups.enumerated() {
            if stopped() { return cancelled() }
            progress = nil
            let name = (roots[0] as NSString).lastPathComponent
            busy = String(localized: "Comparing copies of \(name) · \(index + 1) of \(groups.count)")
            do {
                let group = try await native.request(["copies", "scan"] + roots, as: CopyGroup.self, cancel: token) {
                    self.progress = $0
                }
                if stopped() { return cancelled() }
                // Folders with the same names but no equal files are not copies.
                // A partial analysis can't tell, so it stays visible.
                if group.totals.potential > 0 || group.totals.shared > 0 || group.omitted > 0 {
                    measured.append(group)
                    for root in group.roots { stamps[root] = DirectoryStamp(path: root) }
                }
            } catch {
                if error is ScanCancelled || stopped() { return cancelled() }
                failures[roots[0]] = error.localizedDescription
            }
        }
        // With no group to measure nothing above looked.
        if stopped() { return cancelled() }
        copies = measured.sorted { $0.totals.potential > $1.totals.potential }
        copyRoots = stamps
        copyErrors = failures
        copiesChecked = Date()
        copiesSearched = Set(folders.filter { findings[$0] != nil })
        keepAnalysis()
    }

    // Chosen folders may overlap, and the inner one sees only part of a group:
    // the largest wins, whatever the order they were chosen in.
    private static func distinct(_ found: [[String]]) -> [[String]] {
        var groups: [[String]] = []
        for (_, roots) in found.enumerated().sorted(by: {
            ($1.element.count, $0.offset) < ($0.element.count, $1.offset)
        }) where !groups.joined().contains(where: { seen in roots.contains { overlap($0, seen) } }) {
            groups.append(roots)
        }
        return groups
    }

    private static func overlap(_ a: String, _ b: String) -> Bool {
        a == b || a.hasPrefix(b + "/") || b.hasPrefix(a + "/")
    }

    var searchedEveryFolder: Bool { copiesChecked != nil && copiesSearched.isSuperset(of: folders) }

    // The offline consolidation of one group, after its confirmation. Never
    // cancellable. The scope pins the folders the user saw.
    func deduplicateCopies(_ group: CopyGroup) async {
        guard busy == nil else { return }
        await exchange(group)
        await refreshTouched()
    }

    private func exchange(_ group: CopyGroup) async {
        touching(group.roots)
        lastActivity = nil
        lastActivityCancelled = false
        result = nil
        activeCopies = group.id
        deduplicating = true
        replacement = nil
        busy = String(localized: "Deduplicating \(group.name)")
        defer {
            busy = nil
            activeCopies = nil
            progress = nil
            deduplicating = false
            keepAnalysis()
        }
        do {
            let response = try await native.request(["copies", "dedup", "--offline", group.scope] + group.roots,
                                                    as: CopyGroup.self) { event in
                self.progress = event
                if event.replacing { self.replacement = event }
            }
            if let i = copies.firstIndex(where: { $0.id == group.id }) { copies[i] = response }
            stamp(response)
            copyErrors[group.roots[0]] = nil
            result = completed(group.name, replaced: response.replaced,
                               reviewed: replacement?.reviewed ?? response.replaced)
        } catch {
            result = interrupted(group.name, path: group.roots[0], replaced: replacement?.replaced ?? 0, error: error)
            // The measurements no longer describe the folders: look again.
            copies.removeAll { $0.id == group.id }
            copyErrors[group.roots[0]] = String(localized: "Deduplication stopped. Look again to measure these folders.")
        }
    }

    private func completed(_ subject: String, replaced: Int, reviewed: Int) -> Outcome {
        let seconds = Int(Date().timeIntervalSince(started))
        let duration = seconds < 1 ? String(localized: "less than 1 s") : String(localized: "\(seconds) s")
        let summary = plural("%lld files replaced", replaced)
        let unchanged = plural("%lld skipped", reviewed - replaced)
        return Outcome(title: String(localized: "Deduplication complete · \(subject)"),
                       detail: String(localized: "\(summary) · \(unchanged) · Total time: \(duration)"))
    }

    private func interrupted(_ name: String, path: String, replaced: Int, error: Error) -> Outcome {
        let title = progress?.pass == "verify"
            ? String(localized: "Final check failed · \(name)")
            : String(localized: "Deduplication interrupted · \(name)")
        return Outcome(title: title,
                       detail: plural("%1$lld replacements confirmed. %2$@", replaced, error.localizedDescription),
                       failedPath: path)
    }

    enum HookAction: String { case install, remove, status }

    func changeHooks(_ repo: Repo, _ action: HookAction) async {
        guard busy == nil else { return }
        hookActivity = nil
        busy = switch action {
        case .install: String(localized: "Installing hooks for \(repo.name)…")
        case .remove: String(localized: "Removing hooks from \(repo.name)…")
        case .status: String(localized: "Checking hooks for \(repo.name)…")
        }
        defer { busy = nil }
        do {
            let response = try await native.run(["hooks", action.rawValue, repo.path])
            guard response.id == repo.id, let i = repos.firstIndex(where: { $0.id == repo.id }) else {
                throw Failure.changed
            }
            repos[i].adoptCoverage(from: response)
            hookActivity = String(localized: "\(repo.name) · Hooks · \(response.hooks.label)")
            errors[repo.path] = nil
        } catch { errors[repo.path] = error.localizedDescription }
    }

    // Cancel the running read-only refresh. The batch stays busy until the
    // child has exited and its output is drained; the pending repositories are
    // not launched. Consolidation is never cancellable.
    func cancelRefresh() {
        guard canCancel, !cancelling, let token = batch else { return }
        cancelling = true
        token.cancel()
    }

    func refresh(_ list: [Repo], dedup: Bool = false) async {
        guard busy == nil, !list.isEmpty else { return }
        lastActivity = nil
        lastActivityCancelled = false
        if dedup { result = nil }
        deduplicating = dedup
        let token: CancelToken? = dedup ? nil : CancelToken()
        // Hook markers as seen when the batch started; restored on cancel so
        // checkEvents does not restart the cancelled repositories.
        let markers = list.map { ($0.id, $0.event) }
        batch = token
        canCancel = token != nil
        cancelling = false
        defer {
            busy = nil
            activeRepo = nil
            progress = nil
            deduplicating = false
            batch = nil
            canCancel = false
            cancelling = false
            keepAnalysis()
        }
        var cancelledRepo: Repo?
        var replacements = 0
        var reviewed = 0
        var failures = 0
        let subject = list.count == 1 ? list[0].name : String(localized: "\(list.count) repositories")
        // A user cancel (token) and a cancelled Swift Task end a scan batch the
        // same way. A consolidation batch has no token and always runs to the end.
        func stopped() -> Bool { token?.isCancelled == true || (token != nil && Task.isCancelled) }
        for (index, repo) in list.enumerated() {
            if stopped() { cancelledRepo = repo; break }
            progress = nil
            activeRepo = repo.id
            let (n, total) = (index + 1, list.count)
            busy = switch (dedup, total > 1) {
            case (true, true): String(localized: "Deduplicating \(repo.name) · Repository \(n) of \(total)")
            case (true, false): String(localized: "Deduplicating \(repo.name)")
            case (false, true): String(localized: "Analyzing \(repo.name) · Repository \(n) of \(total)")
            case (false, false): String(localized: "Analyzing \(repo.name)")
            }
            events[repo.id] = repo.event
            replacement = nil
            do {
                let args = dedup ? ["repo", "dedup", "--offline", repo.path, repo.scope]
                                 : ["repo", "scan", repo.path]
                let response = try await native.run(args, cancel: token) { event in
                    self.progress = event
                    if event.replacing {
                        self.replacement = event
                    }
                }
                // A result that finished after the cancel request is discarded.
                if stopped() { cancelledRepo = repo; break }
                guard let i = repos.firstIndex(where: { $0.id == response.id }) else {
                    throw Failure.changed
                }
                // Offline consolidation does not report the global coverage.
                var updated = response
                updated.inheritCoverage(from: repos[i])
                repos[i] = updated
                // A consolidation that ran settles the repository's offer.
                reconcileWorktrees(response, consolidated: dedup)
                lastScan[repo.id] = Date()
                stale.remove(repo.id)
                replacements += response.replaced
                reviewed += replacement?.reviewed ?? response.replaced
                errors[repo.path] = nil
            } catch {
                // Cancellation is not a failure: no error, previous results kept.
                if error is ScanCancelled || stopped() { cancelledRepo = repo; break }
                failures += 1
                errors[repo.path] = error.localizedDescription
                if let i = repos.firstIndex(where: { $0.id == repo.id }) {
                    repos[i].trees = repo.trees.map { Tree(path: $0.path, branch: $0.branch, totals: nil) }
                    repos[i].omitted = 0
                }
                lastScan[repo.id] = nil
                if dedup {
                    result = interrupted(repo.name, path: repo.path,
                                         replaced: replacements + (replacement?.replaced ?? 0), error: error)
                    return
                }
            }
        }
        if let cancelledRepo {
            for (id, marker) in markers where repos.contains(where: { $0.id == id }) {
                events[id] = marker
            }
            let time = Date().formatted(date: .omitted, time: .standard)
            lastActivity = String(localized: "Analysis canceled · \(cancelledRepo.name) · \(time)")
            lastActivityCancelled = true
            return
        }
        if dedup {
            result = completed(subject, replaced: replacements, reviewed: reviewed)
            return
        }
        let time = Date().formatted(date: .omitted, time: .standard)
        lastActivity = failures == 0
            ? String(localized: "Analysis complete · \(subject) · \(time)")
            : String(localized: "Analysis failed for \(failures) of \(list.count) · \(time)")
    }

    // A hook's signal refreshes a repository whose numbers are on screen.
    // Whatever was never measured waits for the user to ask.
    func checkEvents() async {
        guard busy == nil, panel == nil else { return }
        let changed = repos.filter { lastScan[$0.id] != nil && $0.event != events[$0.id] }
        if !changed.isEmpty { await refresh(changed) }
    }
}
