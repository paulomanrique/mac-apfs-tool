import SwiftUI

extension Coverage {
    var symbol: String {
        switch self {
        case .covered: "checkmark.circle"
        case .excluded: "minus.circle"
        case .userDisabled: "exclamationmark.triangle"
        case .partial: "circle.lefthalf.filled"
        case .off: "circle.dashed"
        case .stale: "wrench.and.screwdriver"
        case .unknown: "questionmark.circle"
        }
    }

    var tint: Color {
        switch self {
        case .covered: .aqua
        case .excluded, .unknown: .muted
        case .userDisabled, .partial, .off, .stale: .amber
        }
    }
}

extension Repo {
    enum CoverageButton { case include, exclude }

    // "Incluir" whenever the app's own exclusion is registered, whatever the
    // coverage says (a partial one for example); "Excluir do hook global" only
    // for a repository that is not excluded and is covered, fully or partly.
    var coverageButton: CoverageButton? {
        if excludedByApp { return .include }
        switch global ?? .unknown {
        case .covered, .partial: return .exclude
        default: return nil
        }
    }
}

// The opt-in global hook: state, what installing writes, and its actions.
struct GlobalHookCard: View {
    @ObservedObject var store: Store
    let wizard: Bool

    private var stateText: (text: String, tint: Color) {
        guard let hook = store.globalHook else {
            return store.globalError == nil ? ("Verificando…", .muted) : ("Não foi possível verificar", .amber)
        }
        switch hook.state {
        case .installed: return ("Ativo em todos os repositórios", .aqua)
        case .missing: return ("Desativado", .muted)
        case .stale: return ("Reparo necessário", .amber)
        case .disabled: return ("Desativado na sua configuração do Git", .amber)
        case .conflict: return ("Configuração existente preservada", .amber)
        case .unsupported: return ("Indisponível nesta versão do Git", .amber)
        case .other: return ("Estado desconhecido", .amber)
        }
    }

    // The explanation under the state. A disabled hook names the key from the
    // status (`hook.<name>.enabled`); without a name the sentence leaves it out.
    static func description(_ hook: GlobalHook?) -> String? {
        if hook?.state == .disabled {
            if let name = hook?.name, !name.isEmpty {
                return "O hook está instalado, mas hook.\(name).enabled=false na sua configuração do Git o mantém desativado."
            }
            return "O hook está instalado, mas uma configuração do Git com enabled=false o mantém desativado."
        }
        return switch hook?.state {
        case .missing:
            "Um único hook avisa o mac-apfs-tool sobre checkouts, merges e novas worktrees em qualquer repositório, inclusive as criadas por outras ferramentas. Ele só sinaliza; nunca altera seus arquivos. Repositórios ainda não adicionados ficam listados apenas neste Mac."
        case .installed:
            "O Git avisa o mac-apfs-tool sobre checkouts, merges e novas worktrees em qualquer repositório. Ele só sinaliza; nunca altera seus arquivos."
        case .stale:
            "O arquivo do hook não corresponde a este app ou foi removido. Repare para restaurá-lo."
        case .unsupported:
            "Requer Git com hooks nomeados (2.54 ou mais recente). Use os hooks por repositório abaixo."
        default: nil
        }
    }

    private func line(_ prefix: String, _ path: String) -> some View {
        HStack(spacing: 4) {
            if !prefix.isEmpty { Text(prefix).fixedSize() }
            Text(path).lineLimit(1).truncationMode(.middle).help(path)
        }.font(.system(size: 11, design: .monospaced)).foregroundStyle(Color.muted)
    }

    var body: some View {
        let state = stateText
        let hook = store.globalHook
        VStack(alignment: .leading, spacing: 9) {
            HStack(spacing: 8) {
                Image(systemName: "point.3.connected.trianglepath.dotted").foregroundStyle(Color.lilac)
                Text("Hook global do Git").font(.headline)
                Spacer(minLength: 8)
                Text(state.text).font(.callout).foregroundStyle(state.tint)
                    .lineLimit(1).minimumScaleFactor(0.85)
            }
            if let text = Self.description(hook) {
                Text(text).font(.callout).foregroundStyle(Color.muted).fixedSize(horizontal: false, vertical: true)
            }
            if let hook, hook.state == .unsupported, let version = hook.gitVersion {
                Text(version).font(.caption).foregroundStyle(Color.muted)
            }
            if let hook, hook.state == .conflict {
                VStack(alignment: .leading, spacing: 3) {
                    ForEach(Array(hook.reasons.enumerated()), id: \.offset) { _, reason in
                        Text("• " + reason).lineLimit(3).textSelection(.enabled)
                    }
                }.font(.caption).foregroundStyle(Color.amber).fixedSize(horizontal: false, vertical: true)
            }
            if let hook, hook.state != .unsupported, hook.state != .other, !hook.destination.isEmpty {
                VStack(alignment: .leading, spacing: 2) {
                    line("Grava uma linha include.path em", hook.destination)
                    // The status always names the resolved file; show it only when
                    // it differs (a symlink).
                    if let target = hook.destinationTarget, target != hook.destination { line("→", target) }
                }
            }
            if let error = store.globalError {
                Text(error).font(.caption).foregroundStyle(Color.amber).lineLimit(4)
                    .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 8) {
                switch hook?.state {
                case .missing:
                    Button("Ativar para todos os repositórios") { Task { await store.installGlobal() } }
                        .buttonStyle(ActionStyle(primary: wizard))
                case .installed, .disabled, .conflict:
                    Button("Remover") { Task { await store.removeGlobal() } }.buttonStyle(ActionStyle())
                case .stale:
                    Button("Reparar") { Task { await store.repairGlobal() } }.buttonStyle(ActionStyle(primary: true))
                    Button("Remover") { Task { await store.removeGlobal() } }.buttonStyle(ActionStyle())
                default: EmptyView()
                }
                Spacer(minLength: 0)
                Button { Task { await store.loadSetup() } } label: { Image(systemName: "arrow.clockwise") }
                    .buttonStyle(.plain).help("Verificar")
            }
        }.padding(14).background(Color.white.opacity(0.055), in: .rect(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).stroke(hook?.state == .installed ? Color.aqua.opacity(0.25) : .clear))
    }
}

// Repositories the global hook saw that the app does not track.
struct DiscoveredSection: View {
    @ObservedObject var store: Store
    private let limit = 20

    var body: some View {
        let items = store.visibleDiscoveries
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Encontrados pelo Git").font(.headline)
                Spacer()
                Button("Limpar") { Task { await store.clearDiscovered() } }.buttonStyle(ActionStyle())
                    .help("Limpar a lista. Os repositórios voltam quando o Git os usar de novo.")
            }.padding(.top, 6)
            ForEach(items.prefix(limit)) { item in
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Image(systemName: "folder.badge.questionmark").foregroundStyle(Color.lilac)
                        Text((item.root as NSString).lastPathComponent).font(.headline)
                            .lineLimit(1).truncationMode(.middle)
                        Spacer()
                        Button("Adicionar") { Task { await store.adopt(item) } }.buttonStyle(ActionStyle())
                        Button("Ignorar") { Task { await store.ignore(item) } }.buttonStyle(ActionStyle())
                    }
                    Text(item.root).lineLimit(1).truncationMode(.middle).foregroundStyle(Color.muted).help(item.root)
                }.padding(14).background(Color.white.opacity(0.055), in: .rect(cornerRadius: 12))
            }
            if items.count > limit {
                Text("e mais \(items.count - limit)").font(.caption).foregroundStyle(Color.muted)
            }
        }
    }
}

struct Setup: View {
    @ObservedObject var store: Store
    let wizard: Bool
    @LocalState private var second: Bool
    // Height of the scrolling list. Only tests pass it, to render all of it.
    private let listHeight: CGFloat?

    init(store: Store, wizard: Bool, second: Bool = false, listHeight: CGFloat? = nil) {
        self.store = store
        self.wizard = wizard
        self.listHeight = listHeight
        _second = LocalState(initialValue: second)
    }

    private var folders: Bool { wizard && !second }
    private func finish() {
        store.panel = nil
        Task { await store.refresh(store.repos) }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 17) {
            HStack {
                Sprout().frame(width: 40,height: 40)
                Text(folders ? "Adicionar repositórios" : wizard ? "Ativar hooks do Git" : "Ajustes e hooks")
                    .font(.system(size: 23, weight: .bold))
                Spacer()
                if wizard { Text(second ? "2 de 2" : "1 de 2").foregroundStyle(Color.muted) }
            }
            Text(folders
                 ? "Escolha uma ou mais pastas raiz de repositórios Git de confiança. O mac-apfs-tool encontra as worktrees registradas, mesmo fora da pasta principal."
                 : wizard
                 ? "Recomendado: ative o hook global uma vez. Os hooks por repositório continuam disponíveis."
                 : "Após checkout ou merge, o Git avisa o mac-apfs-tool para atualizar a análise. A instalação é opcional: global ou por repositório. Os hooks nunca substituem seus arquivos.")
                .foregroundStyle(Color.muted).fixedSize(horizontal: false, vertical: true)
            ScrollView {
                VStack(spacing: 10) {
                    Issues(store: store)
                    if !folders { GlobalHookCard(store: store, wizard: wizard) }
                    ForEach(store.repos) { repo in
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Image(systemName:"folder.fill").foregroundStyle(Color.lilac)
                                Text(repo.name).font(.headline)
                                Spacer()
                                Text(repo.trees.count == 1 ? "1 worktree" : "\(repo.trees.count) worktrees").foregroundStyle(Color.muted)
                                if folders || !wizard {
                                    Button { store.forget(repo.path) } label: { Image(systemName:"minus.circle") }
                                        .buttonStyle(.plain).help("Esquecer no mac-apfs-tool. Mantém os arquivos e hooks.")
                                }
                            }
                            Text(repo.path).lineLimit(1).truncationMode(.middle).foregroundStyle(Color.muted).help(repo.path)
                            if !folders {
                                let global = store.globalHook?.tracks == true
                                let coverage = repo.global ?? .unknown
                                if global {
                                    HStack {
                                        Label(coverage.label, systemImage: coverage.symbol)
                                            .foregroundStyle(coverage.tint).lineLimit(1)
                                        Spacer()
                                        // An exclusion the app registered can always be undone,
                                        // whatever the coverage says (partial, for one).
                                        switch repo.coverageButton {
                                        case .include:
                                            Button("Incluir") { Task { await store.include(repo) } }
                                                .buttonStyle(ActionStyle())
                                        case .exclude:
                                            Button("Excluir do hook global") { Task { await store.exclude(repo) } }
                                                .buttonStyle(ActionStyle())
                                        case nil: EmptyView()
                                        }
                                    }
                                }
                                // Covered repositories need no local scripts; show them only
                                // when present, so they can still be removed.
                                if !(global && coverage == .covered && repo.hooks == .missing) {
                                    HStack {
                                        Label(global ? "Hooks locais: " + repo.hooks.label.lowercased() : repo.hooks.label,
                                              systemImage: repo.hooks == .installed ? "checkmark.circle" : "link")
                                            .foregroundStyle(repo.hooks == .installed ? Color.aqua : global ? Color.muted : Color.amber)
                                        Spacer()
                                        Button {
                                            Task { await store.changeHooks(repo, .status) }
                                        } label: { Image(systemName: "arrow.clockwise") }
                                            .buttonStyle(.plain).help("Verificar hooks")
                                        if repo.hooks != .custom && repo.hooks != .conflict {
                                            Button([.installed, .stale].contains(repo.hooks) ? "Remover hooks" : "Instalar hooks") {
                                                Task { await store.changeHooks(repo, [.installed, .stale].contains(repo.hooks) ? .remove : .install) }
                                            }.buttonStyle(ActionStyle())
                                        }
                                    }
                                }
                            }
                        }.padding(14).background(Color.white.opacity(0.055),in:.rect(cornerRadius:12))
                    }
                    if !folders, let error = store.discoveryError {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .font(.caption).foregroundStyle(Color.amber).lineLimit(3)
                            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    if !folders && !store.visibleDiscoveries.isEmpty { DiscoveredSection(store: store) }
                    if folders || !wizard {
                        Button { Task { await store.pick() } } label: {
                            Label("Selecionar pastas…", systemImage: "folder.badge.plus")
                        }.buttonStyle(ActionStyle(primary: store.repos.isEmpty)).padding(.top, 8)
                    }
                    if !wizard && !store.ignored.isEmpty {
                        Button("Mostrar ignorados novamente") { store.showIgnored() }
                            .buttonStyle(.plain).font(.caption).foregroundStyle(Color.muted)
                    }
                }.padding(2).disabled(store.busy != nil)
            }.frame(height: listHeight ?? (folders ? 228 : 330))
            if store.busy != nil { ActivityBanner(store: store) }
            else if !folders, let status = store.hookActivity {
                Text(status).foregroundStyle(Color.aqua).font(.callout).lineLimit(1).truncationMode(.middle)
            } else if !folders {
                Text("Hooks existentes ou personalizados são preservados. Esquecer uma pasta mantém os hooks instalados.")
                    .font(.caption).foregroundStyle(Color.muted)
            }
            HStack {
                if wizard {
                    Button(second ? "Voltar" : "Fechar") {
                        if second { second = false } else { finish() }
                    }.buttonStyle(ActionStyle())
                }
                Spacer()
                Button(folders ? "Continuar" : wizard ? "Analisar worktrees" : "Concluir") {
                    if folders { second = true } else { finish() }
                }.buttonStyle(ActionStyle(primary: true)).disabled(folders && store.repos.isEmpty)
                    .keyboardShortcut(.defaultAction)
            }.disabled(store.busy != nil)
        }.padding(26).frame(width: 560).background(Color.ink).preferredColorScheme(.dark)
            .interactiveDismissDisabled()
            .task(id: folders) { if !folders && store.autoloadSetup { await store.loadSetup() } }
            .onDisappear { store.hookActivity = nil }
    }
}

struct Confirmation: View {
    @ObservedObject var store: Store
    let repos: [Repo]
    @LocalState private var accepted = false
    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Label("Deduplicar no APFS?", systemImage: "square.3.layers.3d")
                .font(.title2.bold()).foregroundStyle(Color.aqua)
            Text("O mac-apfs-tool vai analisar novamente estas pastas e substituir cópias idênticas elegíveis por clones independentes. Inclui arquivos ignorados pelo Git. Não há reversão do lote.")
                .fixedSize(horizontal: false, vertical: true)
            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(repos) { repo in
                        Text(repo.name + " · " + bytes(repo.totals.potential) + " em duplicatas"
                             + (repo.omitted > 0 ? " · análise parcial" : "")).bold()
                        ForEach(repo.trees) { tree in
                            Text(tree.path).font(.system(size: 12,design: .monospaced))
                                .foregroundStyle(Color.muted).textSelection(.enabled)
                        }
                    }
                }.frame(maxWidth: .infinity,alignment: .leading)
            }.frame(height: 140)
            if repos.contains(where: { $0.omitted > 0 }) {
                Text("A análise anterior foi parcial. A deduplicação relê todas as pastas e é interrompida se algum item continuar ilegível ou mudar.")
                    .foregroundStyle(Color.amber).fixedSize(horizontal: false, vertical: true)
            }
            Text("Feche editores, builds, bancos de dados e sincronizadores. Gravações concorrentes podem ser perdidas.")
                .foregroundStyle(Color.amber).fixedSize(horizontal:false,vertical:true)
            Toggle("Tenho backup e todas as pastas acima estão inativas.", isOn: $accepted)
            HStack {
                Spacer()
                Button("Cancelar") { store.panel = nil }.keyboardShortcut(.cancelAction).buttonStyle(ActionStyle())
                Button("Deduplicar agora") {
                    Task {
                        store.panel = nil
                        await store.refresh(repos, dedup: true)
                    }
                }.disabled(!accepted).buttonStyle(ActionStyle(primary: true))
            }
        }.padding(26).frame(width: 560).background(Color.ink).preferredColorScheme(.dark)
    }
}
