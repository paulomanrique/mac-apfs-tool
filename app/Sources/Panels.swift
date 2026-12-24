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

    // "Include" whenever the app's own exclusion is registered, whatever the
    // coverage says (a partial one for example); "Exclude from the global hook" only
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
            return store.globalError == nil ? (String(localized: "Checking…"), .muted)
                : (String(localized: "Couldn't check"), .amber)
        }
        switch hook.state {
        case .installed: return (String(localized: "Active for all repositories"), .aqua)
        case .missing: return (String(localized: "Off"), .muted)
        case .stale: return (String(localized: "Needs repair"), .amber)
        case .disabled: return (String(localized: "Disabled in your Git configuration"), .amber)
        case .conflict: return (String(localized: "Existing configuration kept"), .amber)
        case .unsupported: return (String(localized: "Unavailable in this Git version"), .amber)
        case .other: return (String(localized: "Unknown state"), .amber)
        }
    }

    // The explanation under the state. A disabled hook names the key from the
    // status (`hook.<name>.enabled`); without a name the sentence leaves it out.
    static func description(_ hook: GlobalHook?) -> String? {
        if hook?.state == .disabled {
            if let name = hook?.name, !name.isEmpty {
                return String(localized: "The hook is installed, but hook.\(name).enabled=false in your Git configuration keeps it off.")
            }
            return String(localized: "The hook is installed, but a Git setting with enabled=false keeps it off.")
        }
        return switch hook?.state {
        case .missing:
            String(localized: "A single hook covers every repository. When any tool creates a worktree, its files are shared before Git finishes, so creating it takes a little longer. Checkouts and merges only refresh the app. Repositories you haven't added yet are listed on this Mac only.")
        case .installed:
            String(localized: "New worktrees share their files before Git finishes creating them. Checkouts and merges only refresh the app.")
        case .stale:
            String(localized: "The hook file doesn't match this app or was removed. Repair it to restore it.")
        case .unsupported:
            String(localized: "Requires Git with named hooks (2.54 or newer). Use the per-repository hooks below.")
        default: nil
        }
    }

    private func line(_ prefix: String, _ path: String) -> some View {
        HStack(spacing: 4) {
            if !prefix.isEmpty { Text(prefix).fixedSize() }
            Text(verbatim: path).lineLimit(1).truncationMode(.middle).help(path)
        }.font(.system(size: 11, design: .monospaced)).foregroundStyle(Color.muted)
    }

    var body: some View {
        let state = stateText
        let hook = store.globalHook
        VStack(alignment: .leading, spacing: 9) {
            HStack(spacing: 8) {
                Image(systemName: "point.3.connected.trianglepath.dotted").foregroundStyle(Color.lilac)
                Text("Global Git hook").font(.headline)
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
                        Text(verbatim: "• " + reason).lineLimit(3).textSelection(.enabled)
                    }
                }.font(.caption).foregroundStyle(Color.amber).fixedSize(horizontal: false, vertical: true)
            }
            if let hook, hook.state != .unsupported, hook.state != .other, !hook.destination.isEmpty {
                VStack(alignment: .leading, spacing: 2) {
                    line(String(localized: "Writes an include.path line to"), hook.destination)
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
                    Button("Turn on for all repositories") { Task { await store.installGlobal() } }
                        .buttonStyle(ActionStyle(primary: wizard))
                case .installed, .disabled, .conflict:
                    Button("Remove") { Task { await store.removeGlobal() } }.buttonStyle(ActionStyle())
                case .stale:
                    Button("Repair") { Task { await store.repairGlobal() } }.buttonStyle(ActionStyle(primary: true))
                    Button("Remove") { Task { await store.removeGlobal() } }.buttonStyle(ActionStyle())
                default: EmptyView()
                }
                Spacer(minLength: 0)
                Button { Task { await store.loadSetup() } } label: { Image(systemName: "arrow.clockwise") }
                    .buttonStyle(.plain).help("Check")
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
                Text("Found by Git").font(.headline)
                Spacer()
                Button("Clear") { Task { await store.clearDiscovered() } }.buttonStyle(ActionStyle())
                    .help("Clear the list. Repositories come back when Git uses them again.")
            }.padding(.top, 6)
            if store.autoShare {
                Text("Adding one from outside your folders also shares its node_modules and vendor automatically.")
                    .font(.caption).foregroundStyle(Color.muted).fixedSize(horizontal: false, vertical: true)
            }
            ForEach(items.prefix(limit)) { item in
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Image(systemName: "folder.badge.questionmark").foregroundStyle(Color.lilac)
                        Text(verbatim: (item.root as NSString).lastPathComponent).font(.headline)
                            .lineLimit(1).truncationMode(.middle)
                        Spacer()
                        Button("Add") { Task { await store.adopt(item) } }.buttonStyle(ActionStyle())
                        Button("Ignore") { Task { await store.ignore(item) } }.buttonStyle(ActionStyle())
                    }
                    Text(verbatim: item.root).lineLimit(1).truncationMode(.middle).foregroundStyle(Color.muted).help(item.root)
                }.padding(14).background(Color.white.opacity(0.055), in: .rect(cornerRadius: 12))
            }
            if items.count > limit {
                Text("and \(items.count - limit) more").font(.caption).foregroundStyle(Color.muted)
            }
        }
    }
}

// The folders the app looks in and what the last search found in each one.
struct FoldersSection: View {
    @ObservedObject var store: Store

    private func summary(_ folder: String) -> String {
        guard let found = store.findings[folder] else { return String(localized: "Not searched yet") }
        let repositories = store.repositories(in: folder)
        var parts: [String] = []
        if repositories.shown > 0 { parts.append(plural("%lld repositories", repositories.shown)) }
        if !found.copies.isEmpty { parts.append(plural("%lld groups of copies", found.copies.count)) }
        if !found.dependencies.isEmpty { parts.append(plural("%lld groups of dependencies", found.dependencies.count)) }
        if repositories.ignored > 0 { parts.append(plural("%lld ignored repositories", repositories.ignored)) }
        return parts.isEmpty ? String(localized: "Nothing found") : parts.joined(separator: " · ")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("Folders").font(.headline)
                Spacer()
                if !store.folders.isEmpty {
                    Button("Search again") { Task { await store.search(store.folders) } }.buttonStyle(ActionStyle())
                }
                Button { Task { await store.pick() } } label: {
                    Label("Add folders…", systemImage: "folder.badge.plus")
                }.buttonStyle(ActionStyle(primary: store.folders.isEmpty))
            }
            if store.folders.isEmpty {
                Text("No folders yet.").foregroundStyle(Color.muted)
                    .frame(maxWidth: .infinity, minHeight: 90)
                    .background(Color.white.opacity(0.035), in: .rect(cornerRadius: 12))
            }
            ForEach(store.folders, id: \.self) { folder in
                let found = store.findings[folder]
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 9) {
                        Image(systemName: "folder.fill").foregroundStyle(Color.lilac)
                        Text(verbatim: (folder as NSString).abbreviatingWithTildeInPath)
                            .font(.system(size: 13, design: .monospaced)).lineLimit(1).truncationMode(.middle).help(folder)
                        Spacer(minLength: 8)
                        Button { store.removeFolder(folder) } label: { Image(systemName: "minus.circle") }
                            .buttonStyle(.plain).help("Stop looking in this folder. Keeps your files and hooks.")
                    }
                    if let error = found?.error {
                        Text(verbatim: error).font(.caption).foregroundStyle(Color.amber).lineLimit(3).textSelection(.enabled)
                    } else {
                        Text(verbatim: summary(folder)).font(.callout).foregroundStyle(Color.muted)
                        if found?.skipped == true {
                            Text("Some items in this folder couldn't be read, so something may be missing.")
                                .font(.caption).foregroundStyle(Color.amber)
                        }
                    }
                }.fixedSize(horizontal: false, vertical: true)
                    .padding(14).background(Color.white.opacity(0.055), in: .rect(cornerRadius: 12))
            }
            if !store.ignored.isEmpty {
                Button("Show ignored again") { Task { await store.showIgnored() } }
                    .buttonStyle(.plain).font(.caption).foregroundStyle(Color.muted)
            }
            if !store.folders.isEmpty {
                Toggle(isOn: Binding(get: { store.autoShare }, set: { store.setAutoShare($0) })) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text("Share node_modules and vendor automatically")
                        Text("While the app is open, looks inside these folders and shares new or updated dependencies after 5 minutes without changes. Project files are never shared automatically.")
                            .font(.caption).foregroundStyle(Color.muted).fixedSize(horizontal: false, vertical: true)
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }.toggleStyle(.switch).tint(Color.aqua).padding(.vertical, 4)
            }
        }
    }
}

struct Setup: View {
    @ObservedObject var store: Store
    let wizard: Bool
    // The language menu on the header; without it the header has none.
    private let language: LanguageModel?
    @LocalState private var second: Bool
    // Height of the scrolling list. Only tests pass it, to render all of it.
    private let listHeight: CGFloat?

    init(store: Store, wizard: Bool, language: LanguageModel? = nil, second: Bool = false, listHeight: CGFloat? = nil) {
        self.store = store
        self.wizard = wizard
        self.language = language
        self.listHeight = listHeight
        _second = LocalState(initialValue: second)
    }

    private var folders: Bool { wizard && !second }
    // Only the guide's Analyze button measures. Closing it or leaving the
    // configuration starts nothing: what is new waits on the Overview.
    private func finish(analyze: Bool = false) {
        store.panel = nil
        if analyze { Task { await store.analyzeFound() } }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 17) {
            HStack {
                Sprout().frame(width: 40,height: 40)
                (folders ? Text("Choose folders") : wizard ? Text("Turn on Git hooks") : Text("Configuration"))
                    .font(.system(size: 23, weight: .bold)).lineLimit(1).minimumScaleFactor(0.7)
                Spacer()
                if wizard { (second ? Text("2 of 2") : Text("1 of 2")).foregroundStyle(Color.muted) }
                if let language { LanguageMenu(language: language).disabled(store.busy != nil) }
            }
            if let language { LanguageRestart(language: language, store: store) }
            (folders
                 ? Text("Add as many folders as you like. mac-apfs-tool looks inside for Git repositories with their worktrees, copies of projects and repeated dependencies.")
                 : wizard
                 ? Text("Recommended: turn on the global hook once. Per-repository hooks are still available.")
                 : Text("mac-apfs-tool looks in these folders for Git repositories with their worktrees, copies of projects and repeated dependencies."))
                .foregroundStyle(Color.muted).fixedSize(horizontal: false, vertical: true)
            ScrollView {
                VStack(spacing: 10) {
                    if folders || !wizard { FoldersSection(store: store) }
                    Issues(store: store)
                    if !folders { GlobalHookCard(store: store, wizard: wizard).padding(.top, wizard ? 0 : 6) }
                    if !folders && !store.repos.isEmpty {
                        Text("Repositories found").font(.headline)
                            .frame(maxWidth: .infinity, alignment: .leading).padding(.top, 6)
                    }
                    ForEach(folders ? [] : store.repos) { repo in
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Image(systemName:"folder.fill").foregroundStyle(Color.lilac)
                                Text(verbatim: repo.name).font(.headline)
                                Spacer()
                                Text(verbatim: plural("%lld worktrees", repo.trees.count)).foregroundStyle(Color.muted)
                                if !wizard {
                                    Button { store.forget(repo.path) } label: { Image(systemName:"minus.circle") }
                                        .buttonStyle(.plain).help("Ignore this repository. Keeps your files and hooks.")
                                }
                            }
                            Text(verbatim: repo.path).lineLimit(1).truncationMode(.middle).foregroundStyle(Color.muted).help(repo.path)
                            let global = store.globalHook?.tracks == true
                            let coverage = repo.global ?? .unknown
                            if global {
                                HStack {
                                    Label(coverage.label, systemImage: coverage.symbol)
                                        .foregroundStyle(coverage.tint).lineLimit(2)
                                    Spacer()
                                    // An exclusion the app registered can always be undone,
                                    // whatever the coverage says (partial, for one).
                                    switch repo.coverageButton {
                                    case .include:
                                        Button("Include") { Task { await store.include(repo) } }
                                            .buttonStyle(ActionStyle())
                                    case .exclude:
                                        Button("Exclude from the global hook") { Task { await store.exclude(repo) } }
                                            .buttonStyle(ActionStyle())
                                    case nil: EmptyView()
                                    }
                                }
                            }
                            // Covered repositories need no local scripts; show them only
                            // when present, so they can still be removed.
                            if !(global && coverage == .covered && repo.hooks == .missing) {
                                HStack {
                                    Label(global ? repo.hooks.localLabel : repo.hooks.label,
                                          systemImage: repo.hooks == .installed ? "checkmark.circle" : "link")
                                        .foregroundStyle(repo.hooks == .installed ? Color.aqua : global ? Color.muted : Color.amber)
                                    Spacer()
                                    Button {
                                        Task { await store.changeHooks(repo, .status) }
                                    } label: { Image(systemName: "arrow.clockwise") }
                                        .buttonStyle(.plain).help("Check hooks")
                                    if repo.hooks != .custom && repo.hooks != .conflict {
                                        Button([.installed, .stale].contains(repo.hooks) ? String(localized: "Remove hooks") : String(localized: "Install hooks")) {
                                            Task { await store.changeHooks(repo, [.installed, .stale].contains(repo.hooks) ? .remove : .install) }
                                        }.buttonStyle(ActionStyle())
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
                }.padding(2).disabled(store.busy != nil)
            }.frame(height: listHeight ?? (folders ? 300 : 330))
            if store.busy != nil { ActivityBanner(store: store) }
            else if !folders, let status = store.hookActivity {
                Text(status).foregroundStyle(Color.aqua).font(.callout).lineLimit(1).truncationMode(.middle)
            } else if !folders {
                Text("Existing and custom hooks are kept. Removing a folder leaves its files and installed hooks in place.")
                    .font(.caption).foregroundStyle(Color.muted)
            }
            HStack {
                if wizard {
                    Button(second ? String(localized: "Back") : String(localized: "Close")) {
                        if second { second = false } else { finish() }
                    }.buttonStyle(ActionStyle())
                }
                Spacer()
                Button(folders ? String(localized: "Continue") : wizard ? String(localized: "Analyze") : String(localized: "Done")) {
                    if folders { second = true } else { finish(analyze: wizard) }
                }.buttonStyle(ActionStyle(primary: true)).disabled(folders && store.folders.isEmpty)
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
    // The affected folders, listed whole, and what confirming runs.
    struct Item: Identifiable {
        let id, name: String
        let potential: Int64
        let omitted: Int
        let paths: [String]
    }
    let items: [Item]
    private let explanation: LocalizedStringKey
    let run: @MainActor () async -> Void
    @LocalState private var accepted = false

    init(store: Store, repos: [Repo]) {
        self.store = store
        items = repos.map {
            Item(id: $0.id, name: $0.name, potential: $0.totals.potential, omitted: $0.omitted, paths: $0.trees.map(\.path))
        }
        explanation = "mac-apfs-tool will analyze these folders again and replace eligible identical copies with independent clones. This includes files ignored by Git. The batch can't be undone."
        run = { await store.refresh(repos, dedup: true) }
    }

    init(store: Store, copies: CopyGroup) {
        self.store = store
        items = [Item(id: copies.id, name: copies.name, potential: copies.totals.potential,
                      omitted: copies.omitted, paths: copies.roots)]
        explanation = "mac-apfs-tool will analyze these folders again and replace eligible identical copies with independent clones. Each folder keeps working on its own, and .hg and .svn data isn't touched. The batch can't be undone."
        run = { await store.deduplicateCopies(copies) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Label("Deduplicate on APFS?", systemImage: "square.3.layers.3d")
                .font(.title2.bold()).foregroundStyle(Color.aqua)
            Text(explanation)
                .fixedSize(horizontal: false, vertical: true)
            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(items) { item in
                        Text(verbatim: item.omitted > 0
                             ? String(localized: "\(item.name) · \(bytes(item.potential)) in duplicates · partial analysis")
                             : String(localized: "\(item.name) · \(bytes(item.potential)) in duplicates")).bold()
                        ForEach(item.paths, id: \.self) { path in
                            Text(verbatim: path).font(.system(size: 12,design: .monospaced))
                                .foregroundStyle(Color.muted).textSelection(.enabled)
                        }
                    }
                }.frame(maxWidth: .infinity,alignment: .leading)
            }.frame(height: 140)
            if items.contains(where: { $0.omitted > 0 }) {
                Text("The previous analysis was partial. Deduplication rereads every folder and stops if any item is still unreadable or changes.")
                    .foregroundStyle(Color.amber).fixedSize(horizontal: false, vertical: true)
            }
            Text("Close editors, builds, databases and sync tools. Concurrent writes may be lost.")
                .foregroundStyle(Color.amber).fixedSize(horizontal:false,vertical:true)
            Toggle("Nothing is writing to the folders above.", isOn: $accepted)
            HStack {
                Spacer()
                Button("Cancel") { store.panel = nil }.keyboardShortcut(.cancelAction).buttonStyle(ActionStyle())
                Button("Deduplicate now") {
                    Task {
                        store.panel = nil
                        await run()
                    }
                }.disabled(!accepted).buttonStyle(ActionStyle(primary: true))
            }
        }.padding(26).frame(width: 560).background(Color.ink).preferredColorScheme(.dark)
    }
}
