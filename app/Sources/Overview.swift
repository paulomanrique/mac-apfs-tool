import SwiftUI

// What the Overview shows before there are numbers: the one action that
// measures. Nothing is analyzed until the user asks.
struct AnalyzeCall: View {
    @ObservedObject var store: Store
    // The last analysis looked in every folder and found nothing to show.
    private var nothing: Bool {
        store.searchedEveryFolder && store.repos.isEmpty && store.copies.isEmpty
            && store.copyErrors.isEmpty && store.errors.isEmpty
    }

    var body: some View {
        VStack(spacing: 14) {
            Layers().frame(width: 300, height: 160)
            Text("Analyze your folders").font(.title2.bold())
            if nothing {
                Text("No Git repositories found in your folders.").foregroundStyle(Color.muted)
                Text("No copies with duplicate files found.").foregroundStyle(Color.muted)
            } else {
                Text("mac-apfs-tool measures how much space identical files can share. The analysis only reads your files, and it runs when you ask.")
                    .foregroundStyle(Color.muted).multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: 480)
            }
            Button { Task { await store.scan() } } label: {
                Label("Analyze", systemImage: "magnifyingglass")
            }.buttonStyle(ActionStyle(primary: true, large: true)).keyboardShortcut("r").padding(.top, 6)
        }.frame(maxWidth: .infinity).padding(.top, 14).padding(.bottom, 26)
    }
}

// One chosen folder with everything found in it: its numbers in the columns of
// the table and as a bar, then its repositories and the other copies.
struct FolderGroupView: View {
    @ObservedObject var store: Store
    let group: FolderGroup
    // The size of the largest folder: the bars compare the folders.
    let scale: Int64
    @LocalState private var expanded = true

    private var summary: String {
        let dependencies = group.copies.filter(\.dependencies).count
        var parts: [String] = []
        if !group.repos.isEmpty { parts.append(plural("%lld repositories", group.repos.count)) }
        if group.copies.count > dependencies { parts.append(plural("%lld groups of copies", group.copies.count - dependencies)) }
        if dependencies > 0 { parts.append(plural("%lld groups of dependencies", dependencies)) }
        if !parts.isEmpty { return parts.joined(separator: " · ") }
        guard let folder = group.folder else { return "" }
        return store.findings[folder] == nil && !store.copiesSearched.contains(folder)
            ? String(localized: "Not searched yet") : String(localized: "Nothing found")
    }

    // Nothing to open: the band is all there is.
    private var empty: Bool { group.repos.isEmpty && group.copies.isEmpty && group.errors.isEmpty }

    var body: some View {
        VStack(spacing: 0) {
            VStack(spacing: 9) {
                HStack(spacing: 10) {
                    Button { expanded.toggle() } label: {
                        HStack(spacing: 10) {
                            Image(systemName: expanded ? "chevron.down" : "chevron.forward").frame(width: 12)
                                .opacity(empty ? 0 : 1)
                            Image(systemName: "folder.fill").font(.title2).foregroundStyle(Color.aqua.gradient)
                            VStack(alignment: .leading, spacing: 2) {
                                if let folder = group.folder {
                                    Text(verbatim: (folder as NSString).abbreviatingWithTildeInPath)
                                        .font(.system(size: 15, weight: .bold, design: .monospaced))
                                        .lineLimit(1).truncationMode(.middle)
                                } else {
                                    Text("Repositories").font(.system(size: 15, weight: .bold))
                                }
                                if !summary.isEmpty {
                                    Text(verbatim: summary).font(.caption).foregroundStyle(Color.muted).lineLimit(1)
                                }
                            }
                        }.contentShape(Rectangle())
                    }.buttonStyle(.plain).allowsHitTesting(!empty)
                    Spacer(minLength: 0)
                    if group.measured {
                        let totals = group.totals
                        Group {
                            Text(bytes(totals.size)).frame(width: 87, alignment: .trailing)
                            Text(totals.shared == 0 ? "—" : bytes(totals.shared))
                                .foregroundStyle(totals.shared > 0 ? Color.aqua : Color.muted)
                                .frame(width: 104, alignment: .trailing)
                            Text(totals.potential == 0 ? "—" : bytes(totals.potential))
                                .foregroundStyle(totals.potential > 0 ? Color.amber : Color.muted)
                                .frame(width: 103, alignment: .trailing)
                        }.fontWeight(.semibold).monospacedDigit()
                    } else if !group.repos.isEmpty {
                        Text("Waiting for analysis").foregroundStyle(Color.muted)
                    }
                    if let folder = group.folder {
                        Button { NSWorkspace.shared.selectFile(nil, inFileViewerRootedAtPath: folder) } label: {
                            Image(systemName: "arrow.up.forward.square").foregroundStyle(Color.muted)
                        }.buttonStyle(.plain).help("Show in Finder")
                    } else {
                        Image(systemName: "arrow.up.forward.square").hidden()
                    }
                }
                if group.measured && group.totals.size > 0 {
                    ShareBar(totals: group.totals, scale: scale, height: 8)
                }
            }.padding(.horizontal, 11).padding(.vertical, 11)
                .background(Color.white.opacity(0.05), in: .rect(cornerRadius: 12))
                .help(group.folder ?? "")
            if expanded {
                ForEach(group.repos) { repo in GroupView(store: store, repo: repo) }
                if !group.copies.isEmpty || !group.errors.isEmpty {
                    Text("Other duplicated files").font(.system(size: 12, weight: .semibold)).foregroundStyle(Color.muted)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.leading, 11).padding(.top, 14).padding(.bottom, 6)
                        .help("Copies of a project that aren't Git worktrees, such as a Mercurial checkout copied to another folder, and node_modules or vendor folders installed more than once.")
                    ForEach(group.errors, id: \.self) { path in
                        Label {
                            Text(verbatim: "\((path as NSString).lastPathComponent) · \(store.copyErrors[path] ?? "")")
                                .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        } icon: { Image(systemName: "exclamationmark.triangle").foregroundStyle(Color.amber) }
                            .font(.callout).frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.leading, 11).padding(.bottom, 6)
                    }
                    ForEach(group.copies) { copies in CopyGroupView(store: store, group: copies) }
                }
            }
        }.padding(.bottom, 16)
    }
}

// The Overview: the consolidated numbers, then one group for each folder.
struct OverviewList: View {
    @ObservedObject var store: Store

    var body: some View {
        let groups = store.overview
        let totals = groups.map(\.totals).reduce(Totals(), +)
        let measured = groups.contains(where: \.measured)
        let analyzed = store.repos.filter { store.lastScan[$0.id] != nil }
        let omitted = analyzed.map(\.omitted).reduce(0, +) + store.copies.map(\.omitted).reduce(0, +)
        if measured {
            Hero(totals: totals, since: store.analyzedSince).padding(.vertical, 9)
            if analyzed.count != store.repos.count {
                Text("Partial totals · \(analyzed.count) of \(store.repos.count) repositories have an analysis")
                    .foregroundStyle(Color.muted).font(.caption)
            }
            if omitted > 0 {
                Text("Partial totals · \(omittedPhrase(omitted))").foregroundStyle(Color.muted).font(.caption)
            }
        } else if store.busy == nil {
            AnalyzeCall(store: store)
        }
        HStack(spacing: 10) {
            Text("Folders")
            Spacer()
            Text("Size").frame(width: 87, alignment: .trailing)
            Text("Savings").frame(width: 104, alignment: .trailing).foregroundStyle(Color.aqua)
            Text("Potential").frame(width: 103, alignment: .trailing).foregroundStyle(Color.amber)
        }.font(.system(size: 12, weight: .semibold)).foregroundStyle(Color.muted)
            .padding(.leading, 11).padding(.trailing, 36).frame(height: 38)
        let scale = groups.map(\.totals.size).max() ?? 0
        ForEach(groups) { group in FolderGroupView(store: store, group: group, scale: scale) }
        if measured {
            Text("Estimates use logical bytes. The space freed may vary with APFS metadata and snapshots.")
                .foregroundStyle(Color.muted).font(.caption).padding(.bottom, 14)
        }
    }
}
