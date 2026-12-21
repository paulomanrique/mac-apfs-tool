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
    var id: String { common }
    var path: String { trees[0].path }
    var name: String { (path as NSString).lastPathComponent }
    var measured: Bool { trees.first?.totals != nil }
    var totals: Totals { trees.compactMap(\.totals).reduce(Totals(), +) }
    var event: Date? {
        (try? FileManager.default.attributesOfItem(atPath: signal))?[.modificationDate] as? Date
    }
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
        if let n = hashBytes, n.count == 2 { return "\(bytes(n[0])) de \(bytes(n[1]))" }
        if phase == "Summarizing" { return "\(groups) grupos de duplicatas" }
        if phase == "Comparing bytes" { return "\(comparisons) comparações iniciadas" }
        if phase.hasPrefix("Hashing") { return "\(hashes) leituras iniciadas" }
        if candidates > 0 { return "\(checked) de \(candidates) arquivos" }
        return "\(files) arquivos · \(dirs) pastas"
    }
}

struct Outcome {
    let title: String
    let detail: String
    var failedPath: String?
    var failed: Bool { failedPath != nil }
}

// Drain complete lines while the process runs. A read may split a UTF-8 path
// or contain several events and the final repository JSON together.
actor Native {
    private let tool: URL
    init(tool: URL) { self.tool = tool }

    func run(_ arguments: [String],
             progress: (@MainActor @Sendable (ScanProgress) -> Void)? = nil) async throws -> Repo {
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
        try process.run()
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let prefix = Data("mac-apfs-tool-progress ".utf8)
        var buffer = Data()
        var diagnostics = Data()
        var response: Repo?
        while true {
            let chunk = output.fileHandleForReading.availableData
            buffer.append(chunk)
            if chunk.isEmpty && !buffer.isEmpty { buffer.append(10) }
            while let boundary = buffer.firstIndex(of: 10) {
                let line = buffer[..<boundary]
                buffer.removeSubrange(...boundary)
                if line.starts(with: prefix),
                   let event = try? decoder.decode(ScanProgress.self, from: line.dropFirst(prefix.count)) {
                    await progress?(event)
                } else if let value = try? decoder.decode(Repo.self, from: line) {
                    response = value
                } else if diagnostics.count < 4096 {
                    diagnostics.append(line.prefix(4096 - diagnostics.count))
                    diagnostics.append(10)
                }
            }
            if chunk.isEmpty { break }
        }
        process.waitUntilExit()
        guard process.terminationStatus == 0, let repo = response else {
            let message = String(decoding: diagnostics, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            throw Failure(text: message.isEmpty ? "O processo terminou sem relatório (código \(process.terminationStatus))." : message)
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

    func refresh(_ list: [Repo], dedup: Bool = false) async {
        guard busy == nil, !list.isEmpty else { return }
        lastActivity = nil
        if dedup { result = nil }
        deduplicating = dedup
        defer {
            busy = nil
            activeRepo = nil
            progress = nil
            deduplicating = false
        }
        var replacements = 0
        var reviewed = 0
        var failures = 0
        let subject = list.count == 1 ? list[0].name : "\(list.count) repositórios"
        for (index, repo) in list.enumerated() {
            progress = nil
            activeRepo = repo.id
            let position = list.count > 1 ? " · Repositório \(index + 1) de \(list.count)" : ""
            busy = (dedup ? "Deduplicando " : "Analisando ") + repo.name + position
            events[repo.id] = repo.event
            replacement = nil
            do {
                let args = dedup ? ["repo", "dedup", "--offline", repo.path, repo.scope]
                                 : ["repo", "scan", repo.path]
                let response = try await native.run(args) { event in
                    self.progress = event
                    if event.replacing {
                        self.replacement = event
                    }
                }
                guard let i = repos.firstIndex(where: { $0.id == response.id }) else {
                    throw Failure(text: "O repositório mudou. Remova e adicione a pasta novamente.")
                }
                repos[i] = response
                lastScan[repo.id] = Date()
                replacements += response.replaced
                reviewed += replacement?.reviewed ?? response.replaced
                errors[repo.path] = nil
            } catch {
                failures += 1
                errors[repo.path] = error.localizedDescription
                if let i = repos.firstIndex(where: { $0.id == repo.id }) {
                    repos[i].trees = repo.trees.map { Tree(path: $0.path, branch: $0.branch, totals: nil) }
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
