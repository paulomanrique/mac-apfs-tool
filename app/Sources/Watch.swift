import CoreServices
import Foundation

// `copies deps`: installed dependency folders that hold about the same packages.
struct FoundDependencies: Decodable, Sendable {
    struct Root: Decodable, Sendable {
        let path: String
        // The latest change seen in the folder, in whole Unix seconds.
        let changed: Int
    }
    struct Group: Decodable, Sendable {
        let kind: String
        let roots: [Root]
    }
    let groups: [Group]
    let skipped: Int
}

// Which folders of a group to share now, and with which reference. Pure, so the
// rules are tested without waiting: a folder is taken only once it has been
// quiet, and a folder already shared stays the reference and is not rewritten.
enum DependencyPlan {
    static let quiet = 300

    // `touched` holds the last file event seen in each folder: `changed` alone
    // misses an edit deep inside a package.
    static func roots(_ group: FoundDependencies.Group, settled: [String: Int], touched: [String: Int] = [:],
                      now: Int) -> [String]? {
        let done = group.roots.filter { settled[$0.path] == $0.changed }
        let fresh = group.roots.filter { settled[$0.path] != $0.changed && now - last($0, touched) >= quiet }
        guard let reference = done.first ?? fresh.first else { return nil }
        let targets = fresh.filter { $0.path != reference.path }
        return targets.isEmpty ? nil : [reference.path] + targets.map(\.path)
    }

    // A folder still changing now is worth another look later.
    static func waiting(_ groups: [FoundDependencies.Group], settled: [String: Int], touched: [String: Int] = [:],
                        now: Int) -> Bool {
        groups.contains { $0.roots.contains { settled[$0.path] != $0.changed && now - last($0, touched) < quiet } }
    }

    private static func last(_ root: FoundDependencies.Root, _ touched: [String: Int]) -> Int {
        max(root.changed, touched[root.path] ?? 0)
    }
}

// Tells when something under a dependency folder changes. The system journals
// these events anyway: nothing is intercepted and nothing is read here.
final class FolderWatch {
    // Seconds the system gathers events before telling; tests shorten it.
    @MainActor static var latency = 10.0
    private var stream: FSEventStreamRef?
    private let changed: @MainActor @Sendable (Set<String>) -> Void

    @MainActor init?(_ folders: [String], changed: @escaping @MainActor @Sendable (Set<String>) -> Void) {
        self.changed = changed
        guard !folders.isEmpty else { return nil }
        var context = FSEventStreamContext(version: 0, info: Unmanaged.passUnretained(self).toOpaque(),
                                           retain: nil, release: nil, copyDescription: nil)
        let flags = FSEventStreamCreateFlags(kFSEventStreamCreateFlagUseCFTypes)
        stream = FSEventStreamCreate(nil, { _, info, count, paths, flags, _ in
            guard let info, let list = unsafeBitCast(paths, to: NSArray.self) as? [String] else { return }
            let roots = Set(list.compactMap(FolderWatch.dependencyRoot))
            // Too many events to list: anything below may have changed.
            let lost = (0..<count).contains { flags[$0] & UInt32(kFSEventStreamEventFlagMustScanSubDirs) != 0 }
            guard lost || !roots.isEmpty else { return }
            let watch = Unmanaged<FolderWatch>.fromOpaque(info).takeUnretainedValue()
            MainActor.assumeIsolated { watch.changed(roots) }
        }, &context, folders as CFArray, FSEventStreamEventId(kFSEventStreamEventIdSinceNow), Self.latency, flags)
        guard let stream else { return nil }
        // The callback runs on the main queue, where the stream is also stopped,
        // so it can't outlive this object.
        FSEventStreamSetDispatchQueue(stream, .main)
        guard FSEventStreamStart(stream) else {
            FSEventStreamInvalidate(stream)
            FSEventStreamRelease(stream)
            self.stream = nil
            return nil
        }
    }

    // The outermost dependency folder of a changed directory, as `copies deps`
    // reports it. A project moved into place names only its parent, which the
    // store's periodic look covers.
    static func dependencyRoot(_ path: String) -> String? {
        let parts = path.split(separator: "/")
        guard !parts.contains(".mac-apfs-tool-exchange"),
              let i = parts.firstIndex(where: { $0 == "node_modules" || $0 == "vendor" }) else { return nil }
        return "/" + parts[...i].joined(separator: "/")
    }

    func stop() {
        guard let stream else { return }
        FSEventStreamStop(stream)
        FSEventStreamInvalidate(stream)
        FSEventStreamRelease(stream)
        self.stream = nil
    }

    deinit { stop() }
}
