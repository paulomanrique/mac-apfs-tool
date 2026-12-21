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
    var id: String { common }
    var path: String { trees[0].path }
    var name: String { (path as NSString).lastPathComponent }
    var measured: Bool { trees.first?.totals != nil }
    var totals: Totals { trees.compactMap(\.totals).reduce(Totals(), +) }
    var event: Date? {
        (try? FileManager.default.attributesOfItem(atPath: signal))?[.modificationDate] as? Date
    }

    enum CodingKeys: String, CodingKey {
        case common, signal, scope, hooks, trees, missing, replaced, omitted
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
    }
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
    init(tool: URL) { self.tool = tool }

    // Only a run given a token can be interrupted: cancelling the token or the
    // calling Task terminates the child, and `run` then throws ScanCancelled
    // (never Failure). Callers pass a token only for read-only scans. Without
    // one (consolidation, hooks) the child always runs to completion and its
    // real outcome is reported. Either way `run` returns only after the child
    // has exited and the reader has finished.
    func run(_ arguments: [String], cancel: CancelToken? = nil,
             progress: (@MainActor @Sendable (ScanProgress) -> Void)? = nil) async throws -> Repo {
        guard let token = cancel else {
            // An unstructured Task does not inherit the caller's cancellation,
            // which would otherwise end the output stream early and lose the
            // child's report.
            return try await Task { try await self.execute(arguments, token: nil, progress: progress) }.value
        }
        if token.isCancelled || Task.isCancelled { throw ScanCancelled() }
        return try await withTaskCancellationHandler {
            try await execute(arguments, token: token, progress: progress)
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

    private func execute(_ arguments: [String], token: CancelToken?,
                         progress: (@MainActor @Sendable (ScanProgress) -> Void)?) async throws -> Repo {
        let process = Process()
        process.executableURL = tool
        process.arguments = arguments
        let output = Pipe()
        process.standardOutput = output
        process.standardError = output
        process.standardInput = FileHandle.nullDevice
        if progress != nil {
            var environment = ProcessInfo.processInfo.environment
            environment["MAC_APFS_TOOL_PROGRESS"] = "1"
            process.environment = environment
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
        var response: Repo?
        var status: Int32 = -1
        for await item in lines {
            switch item {
            case .exit(let code): status = code
            case .line(let line):
                if line.starts(with: prefix),
                   let event = try? decoder.decode(ScanProgress.self, from: line.dropFirst(prefix.count)) {
                    await progress?(event)
                } else if let value = try? decoder.decode(Repo.self, from: line) {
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
        guard status == 0, let repo = response else {
            let message = String(decoding: diagnostics, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            throw Failure(text: message.isEmpty ? "O processo terminou sem relatório (código \(status))." : message)
        }
        guard !repo.trees.isEmpty else { throw Failure(text: "Nenhuma worktree disponível.") }
        return repo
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
    private let native: Native
    private let defaults: UserDefaults
    private var paths: [String] {
        get { defaults.stringArray(forKey: "repositories") ?? [] }
        set { defaults.set(newValue, forKey: "repositories") }
    }

    init(native: Native, defaults: UserDefaults = .standard) {
        self.native = native
        self.defaults = defaults
    }

    var visible: [Repo] { repos.filter { selected == nil || $0.id == selected } }

    // Import only the saved checkout list once. Never modify earlier preferences.
    func importRepositories(_ previous: [String]?) {
        guard defaults.object(forKey: "repositories") == nil, let previous else { return }
        paths = previous
    }

    func start() async {
        if paths.isEmpty { panel = .welcome }
        else { await add(paths); await refresh(repos) }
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

    func add(_ candidates: [String]) async {
        guard busy == nil else { return }
        defer { busy = nil }
        for path in candidates {
            busy = "Localizando worktrees de \((path as NSString).lastPathComponent)…"
            do {
                let repo = try await native.run(["repo", "inspect", path])
                errors[path] = nil
                if !repos.contains(where: { $0.id == repo.id }) { repos.append(repo) }
                if path != repo.path { paths.removeAll { $0 == path } }
                if !paths.contains(repo.path) { paths.append(repo.path) }
            } catch { errors[path] = error.localizedDescription }
        }
        selected = nil
    }

    func forget(_ path: String) {
        if let repo = repos.first(where: { $0.path == path }) {
            if selected == repo.id { selected = nil }
            events[repo.id] = nil
            lastScan[repo.id] = nil
            repos.removeAll { $0.id == repo.id }
        }
        paths.removeAll { $0 == path }
        errors[path] = nil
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
            repos[i].hooks = response.hooks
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
                repos[i] = response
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
