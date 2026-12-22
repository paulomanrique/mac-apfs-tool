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

    static func roots(_ group: FoundDependencies.Group, settled: [String: Int], now: Int) -> [String]? {
        let done = group.roots.filter { settled[$0.path] == $0.changed }
        let fresh = group.roots.filter { settled[$0.path] != $0.changed && now - $0.changed >= quiet }
        guard let reference = done.first ?? fresh.first else { return nil }
        let targets = fresh.filter { $0.path != reference.path }
        return targets.isEmpty ? nil : [reference.path] + targets.map(\.path)
    }

    // A folder still changing now is worth another look later.
    static func waiting(_ groups: [FoundDependencies.Group], settled: [String: Int], now: Int) -> Bool {
        groups.contains { $0.roots.contains { settled[$0.path] != $0.changed && now - $0.changed < quiet } }
    }
}

// Tells when something under a dependency folder changes. The system journals
// these events anyway: nothing is intercepted and nothing is read here.
final class FolderWatch {
    // Seconds the system gathers events before telling; tests shorten it.
    @MainActor static var latency = 10.0
    private var stream: FSEventStreamRef?
    private let changed: @MainActor @Sendable () -> Void

    @MainActor init?(_ folders: [String], changed: @escaping @MainActor @Sendable () -> Void) {
        self.changed = changed
        guard !folders.isEmpty else { return nil }
        var context = FSEventStreamContext(version: 0, info: Unmanaged.passUnretained(self).toOpaque(),
                                           retain: nil, release: nil, copyDescription: nil)
        let flags = FSEventStreamCreateFlags(kFSEventStreamCreateFlagUseCFTypes)
        stream = FSEventStreamCreate(nil, { _, info, _, paths, _, _ in
            guard let info, let list = unsafeBitCast(paths, to: NSArray.self) as? [String],
                  list.contains(where: FolderWatch.relevant) else { return }
            let watch = Unmanaged<FolderWatch>.fromOpaque(info).takeUnretainedValue()
            MainActor.assumeIsolated { watch.changed() }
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

    // Directory-level events: installing creates or replaces entries inside a
    // node_modules or vendor folder. A coalesced event may name only a parent,
    // which the store's periodic look covers.
    static func relevant(_ path: String) -> Bool {
        let parts = path.split(separator: "/")
        return (parts.contains("node_modules") || parts.contains("vendor"))
            && !parts.contains(".mac-apfs-tool-exchange")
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
