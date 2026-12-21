import SwiftUI

struct Setup: View {
    @ObservedObject var store: Store
    let wizard: Bool
    @LocalState private var second = false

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
                 : "Após checkout ou merge, o Git avisa o mac-apfs-tool para atualizar a análise. A instalação é opcional e local a cada repositório. Os hooks nunca substituem seus arquivos.")
                .foregroundStyle(Color.muted).fixedSize(horizontal: false, vertical: true)
            ScrollView {
                VStack(spacing: 10) {
                    Issues(store: store)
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
                                HStack {
                                    Label(repo.hooks.label, systemImage: repo.hooks == .installed ? "checkmark.circle" : "link")
                                        .foregroundStyle(repo.hooks == .installed ? Color.aqua : Color.amber)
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
                        }.padding(14).background(Color.white.opacity(0.055),in:.rect(cornerRadius:12))
                    }
                    if folders || !wizard {
                        Button { Task { await store.pick() } } label: {
                            Label("Selecionar pastas…", systemImage: "folder.badge.plus")
                        }.buttonStyle(ActionStyle(primary: store.repos.isEmpty)).padding(.top, 8)
                    }
                }.padding(2).disabled(store.busy != nil)
            }.frame(height: 228)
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
