import SwiftUI

struct Sidebar: View {
    @ObservedObject var store: Store

    func nav(_ name: String, _ symbol: String, _ id: String?) -> some View {
        let active = store.selected == id
        return Button {
            store.selected = id
        } label: {
            HStack(spacing: 11) {
                Image(systemName: symbol).foregroundStyle(active ? Color.aqua : Color.lilac)
                    .font(.system(size: 16)).frame(width: 19)
                Text(name).font(.system(size: 14, weight: active ? .semibold : .regular))
                    .lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
            }.padding(.horizontal, 12).frame(height: 39)
                .background(active ? Color.aqua.opacity(0.13) : Color.clear, in: .rect(cornerRadius: 10))
                .overlay(RoundedRectangle(cornerRadius: 10).stroke(active ? Color.aqua.opacity(0.23) : .clear))
                .contentShape(Rectangle())
        }.buttonStyle(.plain)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 10) {
                Sprout().frame(width: 37, height: 37)
                Text("mac-apfs-tool").font(.system(size: 17, weight: .bold, design: .rounded)).lineLimit(1).minimumScaleFactor(0.8)
            }.padding(.leading, 9).padding(.bottom, 24)
            nav("Visão geral", "square.grid.2x2", nil)
            HStack {
                Text("Repositórios").font(.system(size: 13, weight: .semibold)).foregroundStyle(Color.muted)
                Spacer()
                Button { store.panel = .welcome } label: { Image(systemName: "plus.circle").font(.title3) }
                    .buttonStyle(.plain).help("Adicionar repositórios").disabled(store.busy != nil)
            }.padding(.horizontal, 12).padding(.top, 21).padding(.bottom, 3)
            ScrollView {
                VStack(spacing: 2) {
                    ForEach(store.repos) { repo in nav(repo.name,"folder.fill",repo.id).help(repo.path) }
                }
            }
            Divider()
            Button { store.panel = .settings } label: {
                HStack(spacing: 10) {
                    Image(systemName: "gearshape").font(.title3)
                    Text("Ajustes e hooks").font(.system(size: 13)).lineLimit(1).minimumScaleFactor(0.9)
                    Spacer()
                    if store.repos.contains(where: { $0.hooks != .installed && $0.global != .covered }) {
                        Circle().fill(Color.amber).frame(width: 7, height: 7)
                    }
                }.padding(11).contentShape(Rectangle())
            }.buttonStyle(.plain).disabled(store.busy != nil)
        }
        .padding(.horizontal, 13).padding(.top, 51).padding(.bottom, 14)
        .frame(width: 211)
        .background(LinearGradient(colors: [Color.indigo.opacity(0.23), Color.white.opacity(0.038), Color.purple.opacity(0.14)], startPoint: .top, endPoint: .bottomTrailing))
        .overlay(alignment: .trailing) { Color.line.frame(width: 1) }
    }
}

struct TreeRow: View {
    let tree: Tree
    let unavailable: Bool
    let main: Bool
    let last: Bool

    var body: some View {
        HStack(spacing: 10) {
            if main {
                Image(systemName: "house").foregroundStyle(Color.muted).frame(width: 21)
            } else {
                Canvas { c, size in
                    var p = Path()
                    p.move(to: CGPoint(x: 10, y: 0))
                    p.addLine(to: CGPoint(x: 10, y: last ? 13 : size.height))
                    p.move(to: CGPoint(x: 10, y: 13))
                    p.addQuadCurve(to: CGPoint(x: 20, y: 22), control: CGPoint(x: 10, y: 22))
                    c.stroke(p, with: .color(.muted.opacity(0.55)), lineWidth: 1.2)
                }.frame(width: 21)
            }
            Text(tree.branch).font(.system(size: 13, design: .monospaced))
                .lineLimit(1).truncationMode(.middle)
            if main { Text("Principal").font(.caption).padding(.horizontal, 6).padding(.vertical, 3)
                .background(Color.white.opacity(0.09), in: .rect(cornerRadius: 5)) }
            Spacer(minLength: 0)
            if let t = tree.totals {
                Text(bytes(t.size)).frame(width: 87, alignment: .trailing)
                Text(t.shared == 0 ? "—" : bytes(t.shared)).foregroundStyle(t.shared > 0 ? Color.aqua : Color.muted)
                    .frame(width: 104, alignment: .trailing)
                Text(t.potential == 0 ? "—" : bytes(t.potential)).foregroundStyle(t.potential > 0 ? Color.amber : Color.muted)
                    .frame(width: 103, alignment: .trailing)
            } else {
                Text(unavailable ? "Análise indisponível" : "Aguardando análise").foregroundStyle(Color.muted)
            }
            Button { NSWorkspace.shared.selectFile(nil, inFileViewerRootedAtPath: tree.path) } label: {
                Image(systemName: "arrow.up.forward.square").foregroundStyle(Color.muted)
            }.buttonStyle(.plain).help("Abrir no Finder")
        }.monospacedDigit().frame(height: 44).padding(.horizontal, 11)
            .help(tree.path)
    }
}

struct GroupView: View {
    @ObservedObject var store: Store
    let repo: Repo
    @LocalState private var expanded = true
    // Local hooks, or the global hook covering every worktree.
    private var hooked: Bool { repo.hooks == .installed || repo.global == .covered }
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Button { expanded.toggle() } label: {
                    HStack(spacing: 10) {
                        Image(systemName: expanded ? "chevron.down" : "chevron.right").frame(width: 12)
                        Image(systemName: "folder.fill").font(.title2).foregroundStyle(Color.lilac.gradient)
                        Text(repo.name).font(.system(size: 16, weight: .bold)).lineLimit(1).truncationMode(.middle)
                        Text(String(repo.trees.count)).font(.caption).foregroundStyle(Color.muted)
                            .padding(.horizontal,7).padding(.vertical,3).background(Color.white.opacity(0.08), in: Capsule())
                    }.contentShape(Rectangle())
                }.buttonStyle(.plain).help(repo.path)
                Spacer(minLength: 0)
                Text(repo.measured ? bytes(repo.totals.size) : "—").foregroundStyle(Color.muted)
                Button { store.panel = .settings } label: {
                    Label(hooked ? "Hooks ativos" : "Hooks", systemImage: hooked ? "checkmark.circle" : "link")
                        .font(.callout).foregroundStyle(hooked ? Color.aqua : Color.muted)
                }.buttonStyle(.plain)
                    .help(repo.global == .covered && repo.hooks != .installed ? Coverage.covered.label : repo.hooks.label)
                    .disabled(store.busy != nil)
                if store.activeRepo == repo.id {
                    Label(store.deduplicating ? "Deduplicando…" : "Analisando…", systemImage: "hourglass")
                        .foregroundStyle(Color.aqua).font(.callout.bold())
                } else {
                    Button("Deduplicar") { store.panel = .confirm([repo]) }
                        .buttonStyle(ActionStyle()).disabled(store.busy != nil || repo.totals.potential == 0 || store.lastScan[repo.id] == nil)
                }
            }.padding(.horizontal, 10).frame(height: 56)
            if repo.omitted > 0 {
                Text("Análise parcial · \(omittedPhrase(repo.omitted))")
                    .foregroundStyle(Color.muted).font(.caption)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, 65).padding(.bottom, 4)
            }
            if expanded {
                ForEach(repo.trees) { tree in
                    TreeRow(tree: tree, unavailable: store.errors[repo.path] != nil, main: tree.id == repo.path, last: tree.id == repo.trees.last?.id)
                }
                ForEach(repo.missing, id: \.self) { path in
                    Text("Worktree indisponível · " + path).font(.caption).foregroundStyle(Color.amber)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }.padding(.vertical, 6).overlay(alignment: .top) { Color.line.frame(height: 1) }
    }
}

// New worktrees whose files could be shared with the others.
struct OfferCard: View {
    @ObservedObject var store: Store
    let repo: Repo
    let offer: WorktreeOffer

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "square.on.square.dashed").font(.title3).foregroundStyle(Color.aqua)
            VStack(alignment: .leading, spacing: 4) {
                Text("Nova worktree em \(repo.name): \(offer.names)").font(.headline)
                    .lineLimit(2).truncationMode(.middle)
                Text("\(bytes(repo.totals.potential)) em duplicatas podem ser compartilhados com clones APFS.")
                    .font(.callout).foregroundStyle(Color.muted).fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Button("Compartilhar arquivos…") { store.acceptOffer(offer) }
                .buttonStyle(ActionStyle(primary: true)).disabled(store.busy != nil)
            Button("Dispensar") { store.dismissOffer(offer) }.buttonStyle(ActionStyle())
        }.padding(14).background(Color.aqua.opacity(0.075), in: .rect(cornerRadius: 13))
            .overlay(RoundedRectangle(cornerRadius: 13).stroke(Color.aqua.opacity(0.25)))
    }
}

struct Dashboard: View {
    @ObservedObject var store: Store
    private var ready: [Repo] { store.visible.filter { store.lastScan[$0.id] != nil } }
    private var pending: [Repo] { ready.filter { $0.totals.potential > 0 } }
    private var omitted: Int { ready.map(\.omitted).reduce(0, +) }
    var body: some View {
        HStack(spacing: 0) {
            Sidebar(store: store)
            VStack(alignment: .leading, spacing: 17) {
                HStack(spacing: 12) {
                    Text("Worktrees").font(.system(size: 30, weight: .bold))
                    Spacer()
                    Button { Task { await store.refresh(store.visible) } } label: {
                        Image(systemName: "arrow.clockwise").font(.title3)
                    }.buttonStyle(ActionStyle()).help("Atualizar análise").keyboardShortcut("r")
                        .disabled(store.busy != nil || store.visible.isEmpty)
                    Button { store.panel = .confirm(pending) } label: {
                        Label("Deduplicar pendentes", systemImage: "square.3.layers.3d")
                    }.buttonStyle(ActionStyle(primary: true)).disabled(store.busy != nil || pending.isEmpty)
                }
                if store.busy != nil {
                    ActivityBanner(store: store)
                } else {
                    if let result = store.result {
                        OutcomeBanner(result: result) { store.result = nil }
                    }
                    if let last = store.lastActivity {
                        if store.lastActivityCancelled {
                            Label(last, systemImage: "stop.circle")
                                .foregroundStyle(Color.muted)
                                .font(.callout).lineLimit(1).truncationMode(.middle)
                        } else {
                            Label(last, systemImage: store.errors.isEmpty ? "checkmark.circle" : "exclamationmark.triangle")
                                .foregroundStyle(store.errors.isEmpty ? Color.muted : Color.amber)
                                .font(.callout).lineLimit(1).truncationMode(.middle)
                        }
                    }
                }
                // Pinned above the list (the next offers appear as these are handled).
                ForEach(store.visibleOffers.prefix(3), id: \.offer.id) { item in
                    OfferCard(store: store, repo: item.repo, offer: item.offer)
                }
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        Issues(store: store, excluding: store.busy == nil && store.lastActivity == nil ? store.result?.failedPath : nil)
                        if !store.visible.isEmpty {
                            if !ready.isEmpty {
                                Hero(totals: ready.map(\.totals).reduce(Totals(), +)).padding(.vertical, 9)
                                if ready.count != store.visible.count {
                                    Text("Totais parciais · \(ready.count) de \(store.visible.count) repositórios com análise disponível")
                                        .foregroundStyle(Color.muted).font(.caption)
                                }
                                if omitted > 0 {
                                    Text("Totais parciais · \(omittedPhrase(omitted))")
                                        .foregroundStyle(Color.muted).font(.caption)
                                }
                            }
                            HStack(spacing: 10) {
                                Text("Repositório / Worktree")
                                Spacer()
                                Text("Tamanho").frame(width: 87, alignment: .trailing)
                                Text("Economia").frame(width: 104, alignment: .trailing).foregroundStyle(Color.aqua)
                                Text("Potencial").frame(width: 103, alignment: .trailing).foregroundStyle(Color.amber)
                            }.font(.system(size: 12, weight: .semibold)).foregroundStyle(Color.muted)
                                .padding(.leading,11).padding(.trailing,36).frame(height: 38)
                            ForEach(store.visible) { repo in GroupView(store: store, repo: repo) }
                            Text("Estimativas em bytes lógicos. O espaço liberado pode variar conforme os metadados e snapshots do APFS.")
                                .foregroundStyle(Color.muted).font(.caption).padding(.vertical, 14)
                        } else if store.busy == nil {
                            VStack(spacing: 14) {
                                Layers().frame(width: 320,height: 175)
                                Text("Acompanhe suas worktrees").font(.title2.bold())
                                Text("Selecione os repositórios para medir o espaço compartilhado.").foregroundStyle(Color.muted)
                                Button("Adicionar repositórios") { store.panel = .welcome }.buttonStyle(ActionStyle(primary: true))
                            }.frame(maxWidth:.infinity).padding(.top,54)
                        }
                    }.padding(.horizontal, 2)
                }
            }.padding(.horizontal, 27).padding(.top, 37).padding(.bottom, 8)
        }.background(Color.ink).preferredColorScheme(.dark)
            .frame(minWidth: 930,minHeight: 590).ignoresSafeArea()
            .sheet(item: $store.panel) { panel in
                switch panel {
                case .confirm(let repos): Confirmation(store: store, repos: repos)
                case .welcome: Setup(store: store, wizard: true)
                case .settings: Setup(store: store, wizard: false)
                }
            }
    }
}
