import SwiftUI

// One folder of a group of copies, in the columns of the worktree table.
struct CopyRow: View {
    let copy: CopyTree
    let first: Bool

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: first ? "folder" : "doc.on.doc").foregroundStyle(Color.muted).frame(width: 21)
            Text(verbatim: copy.name).font(.system(size: 13, design: .monospaced))
                .lineLimit(1).truncationMode(.middle)
            Spacer(minLength: 0)
            Text(bytes(copy.totals.size)).frame(width: 87, alignment: .trailing)
            Text(copy.totals.shared == 0 ? "—" : bytes(copy.totals.shared))
                .foregroundStyle(copy.totals.shared > 0 ? Color.aqua : Color.muted)
                .frame(width: 104, alignment: .trailing)
            Text(copy.totals.potential == 0 ? "—" : bytes(copy.totals.potential))
                .foregroundStyle(copy.totals.potential > 0 ? Color.amber : Color.muted)
                .frame(width: 103, alignment: .trailing)
            Button { NSWorkspace.shared.selectFile(nil, inFileViewerRootedAtPath: copy.path) } label: {
                Image(systemName: "arrow.up.forward.square").foregroundStyle(Color.muted)
            }.buttonStyle(.plain).help("Show in Finder")
        }.monospacedDigit().frame(height: 44).padding(.horizontal, 11).help(copy.path)
    }
}

struct CopyGroupView: View {
    @ObservedObject var store: Store
    let group: CopyGroup
    // Dependency folders can come by the dozen: long groups start closed.
    @LocalState private var expanded: Bool

    init(store: Store, group: CopyGroup) {
        self.store = store
        self.group = group
        _expanded = LocalState(initialValue: group.trees.count <= 6)
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Button { expanded.toggle() } label: {
                    HStack(spacing: 10) {
                        Image(systemName: expanded ? "chevron.down" : "chevron.right").frame(width: 12)
                        Image(systemName: "square.on.square").font(.title3).foregroundStyle(Color.lilac.gradient)
                        Text(verbatim: group.name).font(.system(size: 16, weight: .bold)).lineLimit(1).truncationMode(.middle)
                        Text(verbatim: String(group.trees.count)).font(.caption).foregroundStyle(Color.muted)
                            .padding(.horizontal, 7).padding(.vertical, 3).background(Color.white.opacity(0.08), in: Capsule())
                    }.contentShape(Rectangle())
                }.buttonStyle(.plain)
                Spacer(minLength: 0)
                Text(bytes(group.totals.size)).foregroundStyle(Color.muted)
                if store.activeCopies == group.id {
                    Label("Deduplicating…", systemImage: "hourglass")
                        .foregroundStyle(Color.aqua).font(.callout.bold())
                } else {
                    Button("Deduplicate") { store.panel = .confirmCopies(group) }
                        .buttonStyle(ActionStyle()).disabled(store.busy != nil || group.totals.potential == 0)
                }
            }.padding(.horizontal, 10).frame(height: 56)
            if group.omitted > 0 {
                Text("Partial analysis · \(omittedPhrase(group.omitted))")
                    .foregroundStyle(Color.muted).font(.caption)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, 42).padding(.bottom, 4)
            }
            if expanded {
                ForEach(group.trees) { copy in CopyRow(copy: copy, first: copy.id == group.trees.first?.id) }
            }
        }.padding(.vertical, 6).overlay(alignment: .top) { Color.line.frame(height: 1) }
    }
}

// Copies of a project that Git does not know about, found in chosen folders.
struct CopiesSection: View {
    @ObservedObject var store: Store
    private var potential: Int64 { store.copies.map(\.totals.potential).reduce(0, +) }

    var body: some View {
        VStack(alignment: .leading, spacing: 11) {
            HStack(spacing: 10) {
                Text("Other duplicated files").font(.system(size: 20, weight: .bold))
                Spacer(minLength: 8)
                if !store.copyFolders.isEmpty {
                    Button(store.copiesChecked == nil ? String(localized: "Look for copies") : String(localized: "Look again")) {
                        Task { await store.findCopies() }
                    }.buttonStyle(ActionStyle(primary: store.copiesChecked == nil))
                }
                Button { Task { await store.pickCopyFolders() } } label: {
                    Label("Choose folders…", systemImage: "folder.badge.plus")
                }.buttonStyle(ActionStyle(primary: store.copyFolders.isEmpty))
            }.disabled(store.busy != nil)
            Text("Copies of a project that aren't Git worktrees, such as a Mercurial checkout copied to another folder, and node_modules or vendor folders installed more than once.")
                .font(.callout).foregroundStyle(Color.muted).fixedSize(horizontal: false, vertical: true)
            ForEach(store.copyFolders, id: \.self) { folder in
                HStack(spacing: 8) {
                    Image(systemName: "folder").foregroundStyle(Color.muted)
                    Text(verbatim: (folder as NSString).abbreviatingWithTildeInPath)
                        .font(.system(size: 12, design: .monospaced)).lineLimit(1).truncationMode(.middle).help(folder)
                    Button { store.forgetCopyFolder(folder) } label: { Image(systemName: "minus.circle") }
                        .buttonStyle(.plain).help("Stop looking in this folder. Keeps your files.")
                        .disabled(store.busy != nil)
                }.foregroundStyle(Color.muted)
            }
            if !store.copyFolders.isEmpty {
                Toggle(isOn: Binding(get: { store.autoShare }, set: { store.setAutoShare($0) })) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text("Share node_modules and vendor automatically")
                        Text("While the app is open, looks inside these folders and shares new or updated dependencies after 5 minutes without changes. Project files are never shared automatically.")
                            .font(.caption).foregroundStyle(Color.muted).fixedSize(horizontal: false, vertical: true)
                    }
                }.toggleStyle(.switch).tint(Color.aqua).padding(.vertical, 4)
            }
            ForEach(store.copyErrors.keys.sorted(), id: \.self) { path in
                Label {
                    Text(verbatim: "\((path as NSString).lastPathComponent) · \(store.copyErrors[path] ?? "")")
                        .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                } icon: { Image(systemName: "exclamationmark.triangle").foregroundStyle(Color.amber) }
                    .font(.callout)
            }
            if potential > 0 {
                HStack(spacing: 8) {
                    Image(systemName: "arrow.down.right.circle.fill").foregroundStyle(Color.amber)
                    Text(bytes(potential)).bold().foregroundStyle(Color.amber)
                    Text("can be shared using APFS clones").foregroundStyle(Color.muted)
                }.font(.system(size: 13))
            } else if store.searchedEveryFolder && store.copies.isEmpty && store.copyErrors.isEmpty {
                Text("No copies with duplicate files found.").font(.callout).foregroundStyle(Color.muted)
            }
            VStack(spacing: 0) {
                ForEach(store.copies) { group in CopyGroupView(store: store, group: group) }
            }
        }.padding(.top, 22).padding(.bottom, 14)
    }
}
