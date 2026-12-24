import SwiftUI

struct Sidebar: View {
    @ObservedObject var store: Store

    func nav(_ name: Text, _ symbol: String, _ id: String?) -> some View {
        let active = store.selected == id
        return Button {
            store.selected = id
        } label: {
            HStack(spacing: 11) {
                Image(systemName: symbol).foregroundStyle(active ? Color.aqua : Color.lilac)
                    .font(.system(size: 16)).frame(width: 19)
                name.font(.system(size: 14, weight: active ? .semibold : .regular))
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
            nav(Text("Overview"), "square.grid.2x2", nil)
            HStack {
                Text("Repositories").font(.system(size: 13, weight: .semibold)).foregroundStyle(Color.muted)
                Spacer()
                Button { store.panel = .settings } label: { Image(systemName: "plus.circle").font(.title3) }
                    .buttonStyle(.plain).help("Add folders").disabled(store.busy != nil)
            }.padding(.horizontal, 12).padding(.top, 21).padding(.bottom, 3)
            ScrollView {
                VStack(spacing: 2) {
                    ForEach(store.repos) { repo in nav(Text(verbatim: repo.name),"folder.fill",repo.id).help(repo.path) }
                }
            }
            Divider()
            Button { store.panel = .settings } label: {
                HStack(spacing: 10) {
                    Image(systemName: "gearshape").font(.title3)
                    Text("Configuration").font(.system(size: 13)).lineLimit(1).minimumScaleFactor(0.9)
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
                }.frame(width: 21).flipsForRightToLeftLayoutDirection(true)
            }
            Text(verbatim: tree.branch).font(.system(size: 13, design: .monospaced))
                .lineLimit(1).truncationMode(.middle)
            if main { Text("Main").font(.caption).padding(.horizontal, 6).padding(.vertical, 3)
                .background(Color.white.opacity(0.09), in: .rect(cornerRadius: 5)) }
            Spacer(minLength: 0)
            if let t = tree.totals {
                Text(bytes(t.size)).frame(width: 87, alignment: .trailing)
                Text(t.shared == 0 ? "—" : bytes(t.shared)).foregroundStyle(t.shared > 0 ? Color.aqua : Color.muted)
                    .frame(width: 104, alignment: .trailing)
                Text(t.potential == 0 ? "—" : bytes(t.potential)).foregroundStyle(t.potential > 0 ? Color.amber : Color.muted)
                    .frame(width: 103, alignment: .trailing)
            } else {
                (unavailable ? Text("Analysis unavailable") : Text("Waiting for analysis")).foregroundStyle(Color.muted)
            }
            Button { NSWorkspace.shared.selectFile(nil, inFileViewerRootedAtPath: tree.path) } label: {
                Image(systemName: "arrow.up.forward.square").foregroundStyle(Color.muted)
            }.buttonStyle(.plain).help("Show in Finder")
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
                        Image(systemName: expanded ? "chevron.down" : "chevron.forward").frame(width: 12)
                        Image(systemName: "folder.fill").font(.title2).foregroundStyle(Color.lilac.gradient)
                        Text(repo.name).font(.system(size: 16, weight: .bold)).lineLimit(1).truncationMode(.middle)
                        Text(verbatim: String(repo.trees.count)).font(.caption).foregroundStyle(Color.muted)
                            .padding(.horizontal,7).padding(.vertical,3).background(Color.white.opacity(0.08), in: Capsule())
                    }.contentShape(Rectangle())
                }.buttonStyle(.plain).help(repo.path)
                Spacer(minLength: 0)
                Text(repo.measured ? bytes(repo.totals.size) : "—").foregroundStyle(Color.muted)
                Button { store.panel = .settings } label: {
                    let title: LocalizedStringKey = hooked ? "Hooks active" : "Hooks"
                    Label(title, systemImage: hooked ? "checkmark.circle" : "link")
                        .font(.callout).foregroundStyle(hooked ? Color.aqua : Color.muted)
                }.buttonStyle(.plain)
                    .help(repo.global == .covered && repo.hooks != .installed ? Coverage.covered.label : repo.hooks.label)
                    .disabled(store.busy != nil)
                if store.activeRepo == repo.id {
                    let title: LocalizedStringKey = store.deduplicating ? "Deduplicating…" : "Analyzing…"
                    Label(title, systemImage: "hourglass")
                        .foregroundStyle(Color.aqua).font(.callout.bold())
                } else {
                    Button("Deduplicate") { store.panel = .confirm([repo]) }
                        .buttonStyle(ActionStyle()).disabled(store.busy != nil || repo.totals.potential == 0 || store.lastScan[repo.id] == nil)
                }
            }.padding(.horizontal, 10).frame(height: 56)
            if repo.omitted > 0 {
                Text("Partial analysis · \(omittedPhrase(repo.omitted))")
                    .foregroundStyle(Color.muted).font(.caption)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, 65).padding(.bottom, 4)
            }
            if expanded {
                ForEach(repo.trees) { tree in
                    TreeRow(tree: tree, unavailable: store.errors[repo.path] != nil, main: tree.id == repo.path, last: tree.id == repo.trees.last?.id)
                }
                ForEach(repo.missing, id: \.self) { path in
                    Text("Worktree unavailable · \(path)").font(.caption).foregroundStyle(Color.amber)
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
                Text(verbatim: plural("New worktrees in %2$@: %3$@", offer.paths.count, repo.name, offer.names)).font(.headline)
                    .lineLimit(2).truncationMode(.middle)
                Text("\(bytes(repo.totals.potential)) of duplicate data can be shared using APFS clones.")
                    .font(.callout).foregroundStyle(Color.muted).fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Button(plural("Share the new worktrees' files…", offer.paths.count)) { store.acceptOffer(offer) }
                .buttonStyle(ActionStyle(primary: true)).disabled(store.busy != nil)
            Button("Dismiss") { store.dismissOffer(offer) }.buttonStyle(ActionStyle())
        }.padding(14).background(Color.aqua.opacity(0.075), in: .rect(cornerRadius: 13))
            .overlay(RoundedRectangle(cornerRadius: 13).stroke(Color.aqua.opacity(0.25)))
    }
}

struct Dashboard: View {
    @ObservedObject var store: Store
    var language: LanguageModel?
    private var ready: [Repo] { store.visible.filter { store.lastScan[$0.id] != nil } }
    private var pending: [Repo] { ready.filter { $0.totals.potential > 0 } }
    private var omitted: Int { ready.map(\.omitted).reduce(0, +) }
    // The Overview has numbers to show.
    private var measured: Bool { !store.repos.allSatisfy { store.lastScan[$0.id] == nil } || !store.copies.isEmpty }
    var body: some View {
        HStack(spacing: 0) {
            Sidebar(store: store)
            VStack(alignment: .leading, spacing: 17) {
                HStack(spacing: 12) {
                    (store.selected == nil ? Text("Overview") : Text("Worktrees")).font(.system(size: 30, weight: .bold))
                    Spacer()
                    if store.selected != nil {
                        Button { Task { await store.refresh(store.visible) } } label: {
                            Image(systemName: "arrow.clockwise").font(.title3)
                        }.buttonStyle(ActionStyle()).help("Refresh analysis").keyboardShortcut("r")
                            .disabled(store.busy != nil || store.visible.isEmpty)
                    } else if measured {
                        // Without numbers the large button below is the one to press.
                        Button { Task { await store.scan() } } label: {
                            Label("Analyze", systemImage: "arrow.clockwise")
                        }.buttonStyle(ActionStyle()).keyboardShortcut("r").disabled(store.busy != nil)
                    }
                    if store.selected != nil || measured {
                        Button { store.panel = .confirm(pending) } label: {
                            Label("Deduplicate pending", systemImage: "square.3.layers.3d")
                        }.buttonStyle(ActionStyle(primary: true)).disabled(store.busy != nil || pending.isEmpty)
                    }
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
                        if store.selected == nil {
                            if store.folders.isEmpty && store.repos.isEmpty {
                                if store.busy == nil {
                                    VStack(spacing: 14) {
                                        Layers().frame(width: 320,height: 175)
                                        Text("Keep track of your worktrees").font(.title2.bold())
                                        Text("Choose the folders to look in.").foregroundStyle(Color.muted)
                                        Button("Add folders") { store.panel = .welcome }
                                            .buttonStyle(ActionStyle(primary: true))
                                    }.frame(maxWidth:.infinity).padding(.top,54)
                                }
                            } else {
                                OverviewList(store: store)
                            }
                        } else if !store.visible.isEmpty {
                            if !ready.isEmpty {
                                Hero(totals: ready.map(\.totals).reduce(Totals(), +), since: ready.compactMap { store.lastScan[$0.id] }.min())
                                    .padding(.vertical, 9)
                                if omitted > 0 {
                                    Text("Partial totals · \(omittedPhrase(omitted))")
                                        .foregroundStyle(Color.muted).font(.caption)
                                }
                            }
                            HStack(spacing: 10) {
                                Text("Repository / Worktree")
                                Spacer()
                                Text("Size").frame(width: 87, alignment: .trailing)
                                Text("Savings").frame(width: 104, alignment: .trailing).foregroundStyle(Color.aqua)
                                Text("Potential").frame(width: 103, alignment: .trailing).foregroundStyle(Color.amber)
                            }.font(.system(size: 12, weight: .semibold)).foregroundStyle(Color.muted)
                                .padding(.leading,11).padding(.trailing,36).frame(height: 38)
                            ForEach(store.visible) { repo in GroupView(store: store, repo: repo) }
                            Text("Estimates use logical bytes. The space freed may vary with APFS metadata and snapshots.")
                                .foregroundStyle(Color.muted).font(.caption).padding(.vertical, 14)
                        }
                    }.padding(.horizontal, 2)
                }
            }.padding(.horizontal, 27).padding(.top, 37).padding(.bottom, 8)
        }.background(Color.ink).preferredColorScheme(.dark)
            .frame(minWidth: 930,minHeight: 590).ignoresSafeArea()
            .sheet(item: $store.panel) { panel in
                switch panel {
                case .confirm(let repos): Confirmation(store: store, repos: repos)
                case .confirmCopies(let group): Confirmation(store: store, copies: group)
                case .welcome: Setup(store: store, wizard: true, language: language)
                case .settings: Setup(store: store, wizard: false, language: language)
                }
            }
    }
}
