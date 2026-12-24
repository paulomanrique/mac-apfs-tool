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
                        Image(systemName: expanded ? "chevron.down" : "chevron.forward").frame(width: 12)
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
