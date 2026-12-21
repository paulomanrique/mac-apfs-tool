import AppKit
import SwiftUI

struct Totals: Decodable {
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
        case .installed: "Instalados"
        case .missing: "Não instalados"
        case .partial: "Incompletos"
        case .conflict: "Hooks existentes preservados"
        case .custom: "core.hooksPath personalizado"
        case .stale: "Reinstalação necessária"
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
        case .covered: "Coberto pelo hook global"
        case .excluded: "Excluído do hook global"
        case .userDisabled: "Desativado na configuração do repositório"
        case .partial: "Cobertura parcial nas worktrees"
        case .off: "Fora do hook global"
        case .stale: "Hook global precisa de reparo"
        case .unknown: "Cobertura desconhecida"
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
    // The exclusion the user can undo with "Incluir". An older CLI only says
    // `excluded` through the coverage.
    var excludedByApp: Bool { excludedReported ?? (global == .excluded) }
    // Whether the effective coverage lets the app register the repository
    // (`hooks track`) when its marker is missing: not when it is excluded,
    // disabled in its own configuration or outside the hook. `excludedByApp` is
    // only for the Incluir/Excluir buttons: a partly excluded repository still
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
    // Dispensar marks these as seen, not whatever is at the path by then.
    var stamps: [String: DirectoryStamp] = [:]
    var id: String { repo }

    // The same offer for the same paths; the stamps only matter to Dispensar.
    static func == (a: WorktreeOffer, b: WorktreeOffer) -> Bool { a.repo == b.repo && a.paths == b.paths }
    var names: String { paths.map { ($0 as NSString).lastPathComponent }.joined(separator: ", ") }
}

// Which directory a path was when the app saw it: the device and the file
// system number. A worktree deleted and created again at the same path is a
// different directory.
struct DirectoryStamp: Equatable {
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

// "1 item não pôde ser analisado" / "N itens não puderam ser analisados".
func omittedPhrase(_ n: Int) -> String {
    n == 1 ? "1 item não pôde ser analisado" : "\(grouped(n)) itens não puderam ser analisados"
}

struct Failure: LocalizedError {
    let text: String
    var errorDescription: String? { text }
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
        if replacing { return "2 de 3 · Criando clones APFS" }
        let prefix = pass == "verify" ? "3 de 3 · Verificação final · " :
            pass == "prepare" ? "1 de 3 · " : ""
        switch phase {
        case "Reading directory", "Reading metadata", "Opening directory":
            return prefix + "Contando arquivos"
        case "Grouping by size": return prefix + "Agrupando por tamanho"
        case "Checking clones": return prefix + "Verificando clones APFS"
        case "Hashing prefixes": return prefix + "Lendo início dos arquivos"
        case "Hashing contents": return prefix + "Calculando hashes"
        case "Comparing bytes": return prefix + "Comparando conteúdo"
        case "Summarizing": return prefix + "Consolidando resultados"
        default: return prefix + "Analisando arquivos"
        }
    }

    var detail: String {
        if replacing {
            let count = replaced == 1 ? "1 clone criado" : "\(replaced) clones criados"
            return "Avaliados \(reviewed)/\(targets) · \(count)"
        }
        if total > 0 {
            let unit = switch phase {
            case "Checking clones": "arquivos"
            case "Comparing bytes": "comparações"
            default: "leituras"
            }
            let text = "\(grouped(done)) de \(grouped(total)) \(unit)"
            if let n = hashBytes, n.count == 2, phase.hasPrefix("Hashing") {
                return "\(text) · \(bytes(n[0])) de \(bytes(n[1]))"
            }
            return text
        }
        if let n = hashBytes, n.count == 2 { return "\(bytes(n[0])) de \(bytes(n[1]))" }
        if phase == "Summarizing" { return "\(grouped(groups)) grupos de duplicatas" }
        if phase == "Comparing bytes" { return "\(grouped(comparisons)) comparações iniciadas" }
        if phase.hasPrefix("Hashing") { return "\(grouped(hashes)) leituras iniciadas" }
        if candidates > 0 { return "\(grouped(checked)) de \(grouped(candidates)) arquivos" }
        return "\(grouped(files)) arquivos · \(grouped(dirs)) pastas"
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
        guard !repo.trees.isEmpty else { throw Failure(text: "Nenhuma worktree disponível.") }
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
        if progress != nil || !environment.isEmpty {
            var variables = ProcessInfo.processInfo.environment
            // An isolated run (tests) must not inherit Git state from the caller:
            // a GIT_DIR or GIT_CONFIG_COUNT could redirect Git or load user hooks.
            if !environment.isEmpty { variables = variables.filter { !$0.key.hasPrefix("GIT_") } }
            variables.merge(environment) { _, new in new }
            if progress != nil { variables["MAC_APFS_TOOL_PROGRESS"] = "1" }
            process.environment = variables
        }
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
            throw Failure(text: message.isEmpty ? "O processo terminou sem relatório (código \(status))." : message)
        }
        return value
    }
}

enum Panel: Identifiable {
    case welcome, settings, confirm([Repo])
    var id: Int {
        switch self { case .welcome: 0; case .settings: 1; case .confirm: 2 }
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
    // Global Git hook. A failed status is an error, never "missing"; a failed
    // action keeps the last known status and reports its error here too.
    @Published var globalHook: GlobalHook?
    @Published var globalError: String?
    @Published var discovered: [Discovery] = []
    // A failed read, drop or clear of the discovery queue (never silent).
    @Published var discoveryError: String?
    @Published private(set) var ignored: [String]
    @Published var offers: [WorktreeOffer] = []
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
    }

    var visible: [Repo] { repos.filter { selected == nil || $0.id == selected } }

    // Import only the saved checkout list once. Never modify earlier preferences.
    func importRepositories(_ previous: [String]?) {
        guard defaults.object(forKey: "repositories") == nil, let previous else { return }
        paths = previous
    }

    func start() async {
        if paths.isEmpty {
            panel = .welcome
            // The first folders are added in the wizard: know the status by then.
            await loadGlobal()
        } else {
            // The status decides whether add() tracks each repository.
            await loadGlobal()
            await add(paths)
            await loadDiscovered()
            await refresh(repos)
        }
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
                  repo.measured, lastScan[repo.id] != nil,
                  selected == nil || selected == repo.id else { return nil }
            return (repo, offer)
        }
    }

    func pick() async {
        let picker = NSOpenPanel()
        picker.canChooseFiles = false
        picker.canChooseDirectories = true
        picker.allowsMultipleSelection = true
        picker.prompt = "Adicionar"
        picker.message = "Selecione uma ou mais pastas raiz de repositórios Git de confiança."
        if picker.runModal() == .OK {
            await add(picker.urls.map(\.path))
        }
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
        var errorDescription: String? { "o repositório da pasta mudou desde que o Git o registrou." }
    }

    // One result per candidate, in order.
    @discardableResult
    func add(_ candidates: [String], expectingCommon: String? = nil) async -> [AddResult] {
        guard busy == nil else { return candidates.map { _ in .busy } }
        defer { busy = nil }
        // Tracking depends on the status: never decide without it.
        if globalHook == nil {
            busy = "Verificando o hook global do Git…"
            await loadGlobal()
        }
        func expected(_ repo: Repo) throws {
            if let expectingCommon, canonicalPath(repo.common) != canonicalPath(expectingCommon) {
                throw CommonChanged()
            }
        }
        var results: [AddResult] = []
        for path in candidates {
            busy = "Localizando worktrees de \((path as NSString).lastPathComponent)…"
            do {
                var repo = try await native.run(["repo", "inspect", path])
                errors[path] = nil
                try expected(repo)
                // A forget of this repository may still be untracking it. What is
                // tracked and added is the answer after it, so that one is checked.
                if let pending = pendingUntrack.removeValue(forKey: canonicalPath(repo.common)) {
                    await pending.value
                    repo = try await native.run(["repo", "inspect", path])
                    try expected(repo)
                }
                // With the global hook in place, a repository without its marker
                // gets one, unless its effective coverage keeps it out.
                if globalHook?.tracks == true, repo.needsMarker {
                    busy = "Registrando \(repo.name) no hook global…"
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
            throw Failure(text: "O repositório mudou. Remova e adicione a pasta novamente.")
        }
        var updated = repo
        updated.adoptCoverage(from: response)
        return updated
    }

    private func apply(_ response: Repo, to repo: Repo) throws {
        guard response.id == repo.id, let i = repos.firstIndex(where: { $0.id == repo.id }) else {
            throw Failure(text: "O repositório mudou. Remova e adicione a pasta novamente.")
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
            if owner { busy = "Registrando \(repo.name) no hook global…" }
            do {
                let updated = try await tracked(repo)
                if let i = repos.firstIndex(where: { $0.id == repo.id }) { repos[i].adoptCoverage(from: updated) }
                errors[repo.path] = nil
            } catch { errors[repo.path] = error.localizedDescription }
        }
    }

    // Forgetting keeps files and hooks. The marker is removed in the background
    // (best effort; the CLI keeps it when local hooks still use it), and the
    // repository is remembered as ignored so discovery does not offer it again.
    @discardableResult
    func forget(_ path: String) -> Task<Void, Never>? {
        var untrack: Task<Void, Never>?
        if let repo = repos.first(where: { $0.path == path }) {
            if selected == repo.id { selected = nil }
            events[repo.id] = nil
            lastScan[repo.id] = nil
            repos.removeAll { $0.id == repo.id }
            offers.removeAll { $0.repo == repo.id }
            knownTrees[repo.id] = nil
            remember(repo.common)
            let native = native
            let task = Task { _ = try? await native.run(["hooks", "untrack", repo.path]) }
            pendingUntrack[canonicalPath(repo.common)] = task
            untrack = task
        }
        paths.removeAll { $0 == path }
        errors[path] = nil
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

    // One request against the discovery queue. Requests run one after the other,
    // in the order they were made, so what the last one read is what the queue
    // holds. Only the newest one publishes, and a failure is reported, never
    // swallowed. After a failed drop or clear the list is read again, keeping
    // the message.
    private func queue(_ arguments: [String], failure: String, reload: Bool = false) async {
        let previous = discoveryTail
        let turn = Task { @MainActor in
            await previous?.value
            await self.request(arguments, failure: failure, reload: reload)
        }
        discoveryTail = turn
        await turn.value
    }

    // The request itself, inside its turn in the queue.
    private func request(_ arguments: [String], failure: String, reload: Bool) async {
        discoveryGeneration += 1
        let generation = discoveryGeneration
        do {
            let list = try await native.request(["hooks", "discovered"] + arguments, as: DiscoveryList.self)
            guard generation == discoveryGeneration else { return }
            discovered = list.items
            discoveryError = nil
        } catch {
            guard generation == discoveryGeneration else { return }
            let message = "\(failure): \(error.localizedDescription)"
            discoveryError = message
            guard reload else { return }
            await request(["list"], failure: "Falha ao ler repositórios encontrados", reload: false)
            if discoveryError == nil { discoveryError = message }
        }
    }

    func loadDiscovered() async {
        await queue(["list"], failure: "Falha ao ler repositórios encontrados")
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
            globalError = "Verifique o estado do hook global antes de alterá-lo."
            return
        }
        hookActivity = nil
        let verb = switch action {
        case .install: "Ativando"
        case .remove: "Removendo"
        case .repair: "Reparando"
        }
        busy = "\(verb) o hook global do Git…"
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
                        busy = "Verificando \(repo.name)…"
                        try apply(try await native.run(["hooks", "status", repo.path]), to: repos[i])
                        guard let j = repos.firstIndex(where: { $0.id == repo.id }), repos[j].needsMarker else { break }
                        busy = "Registrando \(repo.name) no hook global…"
                        let updated = try await tracked(repos[j])
                        if let k = repos.firstIndex(where: { $0.id == repo.id }) { repos[k].adoptCoverage(from: updated) }
                    case .remove, .repair:
                        // Removal leaves the markers. Read the coverage again.
                        busy = "Verificando \(repo.name)…"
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
        case .install: "Hook global ativado"
        case .remove: "Hook global removido"
        case .repair: "Hook global reparado"
        }
        let tail = failures == 0 ? "" : failures == 1 ? " · 1 repositório com falha" : " · \(failures) repositórios com falha"
        hookActivity = done + tail
    }

    func exclude(_ repo: Repo) async { await setExcluded(repo, true) }
    func include(_ repo: Repo) async { await setExcluded(repo, false) }

    private func setExcluded(_ repo: Repo, _ excluded: Bool) async {
        guard busy == nil else { return }
        hookActivity = nil
        busy = (excluded ? "Excluindo " : "Incluindo ") + repo.name + (excluded ? " do" : " no") + " hook global…"
        defer { busy = nil }
        do {
            let response = try await native.run(["hooks", excluded ? "exclude" : "include", repo.path])
            try apply(response, to: repo)
            hookActivity = "\(repo.name) · Hook global · \((response.global ?? .unknown).label)"
            errors[repo.path] = nil
        } catch { errors[repo.path] = error.localizedDescription }
    }

    // MARK: Discovery

    private func remember(_ common: String) {
        guard !ignored.contains(where: { canonicalPath($0) == canonicalPath(common) }) else { return }
        ignored.append(common)
        defaults.set(ignored, forKey: "ignoredDiscoveries")
    }

    func showIgnored() {
        ignored = []
        defaults.removeObject(forKey: "ignoredDiscoveries")
    }

    // Drops exactly this record (common directory and root, as the queue holds
    // them). The app always runs the CLI it ships with, which takes both.
    private func drop(_ item: Discovery) async {
        await queue(["drop", item.common, item.root],
                    failure: "Falha ao remover \((item.root as NSString).lastPathComponent) dos encontrados", reload: true)
    }

    // The record is spent when the folder was added, or is no longer the
    // repository the hook saw or is gone: then nothing is tracked and the user
    // is told. Any other failure (the folder exists, it just could not be
    // inspected) keeps the record and shows the error.
    func adopt(_ item: Discovery) async {
        guard busy == nil else { return }
        let result = await add([item.root], expectingCommon: item.common).first ?? .busy
        let name = (item.root as NSString).lastPathComponent
        func spent(_ reason: String) async {
            errors[item.root] = nil
            await drop(item)
            // After the drop, so a failed drop keeps its own message in front.
            if discoveryError == nil {
                discoveryError = "\(name) não foi adicionado e saiu da lista: \(reason)"
            }
        }
        switch result {
        case .busy: return
        case .added: await drop(item)
        case .mismatch: await spent(CommonChanged().errorDescription ?? "")
        case .failed(_, folderGone: true): await spent("a pasta não está disponível.")
        case .failed(let message, folderGone: false):
            errors[item.root] = nil
            discoveryError = "\(name) não foi adicionado: \(message)"
        }
    }

    func ignore(_ item: Discovery) async {
        remember(item.common)
        await drop(item)
    }

    func clearDiscovered() async {
        await queue(["clear"], failure: "Falha ao limpar os repositórios encontrados", reload: true)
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
    // is gone.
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
        if consolidated {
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
    // when a consolidation of the repository has run, or on Dispensar.
    func acceptOffer(_ offer: WorktreeOffer) {
        guard busy == nil, let repo = repos.first(where: { $0.id == offer.repo }) else { return }
        panel = .confirm([repo])
    }

    enum HookAction: String { case install, remove, status }

    func changeHooks(_ repo: Repo, _ action: HookAction) async {
        guard busy == nil else { return }
        hookActivity = nil
        let verb = switch action {
        case .install: "Instalando"
        case .remove: "Removendo"
        case .status: "Verificando"
        }
        busy = "\(verb) hooks de \(repo.name)…"
        defer { busy = nil }
        do {
            let response = try await native.run(["hooks", action.rawValue, repo.path])
            guard response.id == repo.id, let i = repos.firstIndex(where: { $0.id == repo.id }) else {
                throw Failure(text: "O repositório mudou. Remova e adicione a pasta novamente.")
            }
            repos[i].adoptCoverage(from: response)
            hookActivity = "\(repo.name) · Hooks · \(response.hooks.label)"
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
        }
        var cancelledRepo: Repo?
        var replacements = 0
        var reviewed = 0
        var failures = 0
        let subject = list.count == 1 ? list[0].name : "\(list.count) repositórios"
        // A user cancel (token) and a cancelled Swift Task end a scan batch the
        // same way. A consolidation batch has no token and always runs to the end.
        func stopped() -> Bool { token?.isCancelled == true || (token != nil && Task.isCancelled) }
        for (index, repo) in list.enumerated() {
            if stopped() { cancelledRepo = repo; break }
            progress = nil
            activeRepo = repo.id
            let position = list.count > 1 ? " · Repositório \(index + 1) de \(list.count)" : ""
            busy = (dedup ? "Deduplicando " : "Analisando ") + repo.name + position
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
                    throw Failure(text: "O repositório mudou. Remova e adicione a pasta novamente.")
                }
                // Offline consolidation does not report the global coverage.
                var updated = response
                updated.inheritCoverage(from: repos[i])
                repos[i] = updated
                // A consolidation that ran settles the repository's offer.
                reconcileWorktrees(response, consolidated: dedup)
                lastScan[repo.id] = Date()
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
                    let title = progress?.pass == "verify" ? "Falha na verificação final" : "Deduplicação interrompida"
                    let confirmed = replacements + (replacement?.replaced ?? 0)
                    let summary = confirmed == 1 ? "1 substituição confirmada" : "\(confirmed) substituições confirmadas"
                    result = Outcome(title: "\(title) · \(repo.name)",
                                     detail: "\(summary). \(error.localizedDescription)",
                                     failedPath: repo.path)
                    return
                }
            }
        }
        if let cancelledRepo {
            for (id, marker) in markers where repos.contains(where: { $0.id == id }) {
                events[id] = marker
            }
            let time = Date().formatted(date: .omitted, time: .standard)
            lastActivity = "Análise cancelada · \(cancelledRepo.name) · \(time)"
            lastActivityCancelled = true
            return
        }
        if dedup {
            let seconds = Int(Date().timeIntervalSince(started))
            let duration = seconds < 1 ? "menos de 1 s" : "\(seconds) s"
            let summary = replacements == 0 ? "Nenhum arquivo substituído" :
                (replacements == 1 ? "1 arquivo substituído" : "\(replacements) arquivos substituídos")
            let skipped = reviewed - replacements
            let unchanged = skipped == 1 ? "1 ignorado" : "\(skipped) ignorados"
            result = Outcome(title: "Deduplicação concluída · \(subject)",
                             detail: "\(summary) · \(unchanged) · Tempo total de \(duration)")
            return
        }
        let time = Date().formatted(date: .omitted, time: .standard)
        lastActivity = failures == 0 ? "Análise concluída · \(subject) · \(time)" :
            "Falha na análise de \(failures) de \(list.count) · \(time)"
    }

    func checkEvents() async {
        guard busy == nil, panel == nil else { return }
        let changed = repos.filter { $0.event != events[$0.id] }
        if !changed.isEmpty { await refresh(changed) }
    }
}
