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

    // What the file events told: `changed` alone misses an edit deep inside a
    // package.
    struct Events: Equatable {
        // When the watch began, or last lost track: nothing is known before it.
        var since = 0
        // The last event in each folder, and the folders with one since they
        // were shared.
        var touched: [String: Int] = [:]
        var dirty: Set<String> = []
        // Counts events: two in the same second must not look like one.
        private var losses = 0
        private var counts: [String: Int] = [:]

        // Written out: with the private counters above, compilers before
        // Swift 6.4 keep the memberwise initializer private to this file.
        init(since: Int = 0, touched: [String: Int] = [:], dirty: Set<String> = []) {
            self.since = since
            self.touched = touched
            self.dirty = dirty
        }

        // An empty set: something changed, but the system could not tell where.
        mutating func record(_ roots: Set<String>, known: some Sequence<String>, at second: Int) {
            if roots.isEmpty {
                since = second
                losses += 1
                dirty.formUnion(known)
            }
            for root in roots {
                touched[root] = second
                counts[root, default: 0] += 1
            }
            dirty.formUnion(roots)
        }

        func unchanged(_ root: String, since before: Self) -> Bool {
            since == before.since && losses == before.losses && counts[root] == before.counts[root]
        }
    }

    static func roots(_ group: FoundDependencies.Group, settled: [String: Int], events: Events = Events(),
                      now: Int) -> [String]? {
        let done = group.roots.filter { isDone($0, settled, events) }
        let fresh = group.roots.filter { !isDone($0, settled, events) && now - last($0, events) >= quiet }
        guard let reference = done.first ?? fresh.first(where: { settled[$0.path] != nil }) ?? fresh.first
        else { return nil }
        let targets = fresh.filter { $0.path != reference.path }
        return targets.isEmpty ? nil : [reference.path] + targets.map(\.path)
    }

    // A folder still changing now is worth another look later.
    static func waiting(_ groups: [FoundDependencies.Group], settled: [String: Int], events: Events = Events(),
                        now: Int) -> Bool {
        groups.contains { $0.roots.contains { !isDone($0, settled, events) && now - last($0, events) < quiet } }
    }

    private static func isDone(_ root: FoundDependencies.Root, _ settled: [String: Int], _ events: Events) -> Bool {
        settled[root.path] == root.changed && !events.dirty.contains(root.path)
    }

    private static func last(_ root: FoundDependencies.Root, _ events: Events) -> Int {
        max(root.changed, events.since, events.touched[root.path] ?? 0)
    }
}

// Tells when something under a dependency folder changes. The system journals
// these events anyway: nothing is intercepted and nothing is read here.
final class FolderWatch {
    // Seconds the system gathers events before telling; tests shorten it.
    @MainActor static var latency = 10.0
    private let events: Events

    @MainActor init?(_ folders: [String], changed: @escaping @MainActor @Sendable (Set<String>) -> Void) {
        guard !folders.isEmpty, let events = Events(folders, latency: Self.latency, changed: changed) else { return nil }
        self.events = events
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

    // Returns once what happened before the call was reported. The system needs
    // a moment to learn of a change, and holds it back for `latency` unless
    // asked; what it then sends takes one more moment to reach the main queue.
    @MainActor func catchUp() async {
        try? await Task.sleep(for: .milliseconds(300))
        let events = events
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            // Never on the main thread: see `Events`.
            DispatchQueue.global(qos: .userInitiated).async {
                events.flush()
                done.resume()
            }
        }
        try? await Task.sleep(for: .milliseconds(200))
    }

    func stop() { events.stop() }

    deinit { stop() }
}

// The stream and what its callback reaches. The events arrive on a queue of
// their own and are passed on to the main one. A flush waits for an answer that
// comes through the stream's queue, so with the main queue there a flush from
// the main thread never returned once something was pending.
private final class Events: @unchecked Sendable {
    private let lock = NSLock()
    private var stream: FSEventStreamRef?
    private let queue = DispatchQueue(label: "mac-apfs-tool.folder-watch")
    private let changed: @MainActor @Sendable (Set<String>) -> Void

    init?(_ folders: [String], latency: Double, changed: @escaping @MainActor @Sendable (Set<String>) -> Void) {
        self.changed = changed
        var context = FSEventStreamContext(version: 0, info: Unmanaged.passUnretained(self).toOpaque(),
                                           retain: nil, release: nil, copyDescription: nil)
        let flags = FSEventStreamCreateFlags(kFSEventStreamCreateFlagUseCFTypes)
        let stream = FSEventStreamCreate(nil, { _, info, count, paths, flags, _ in
            guard let info, let list = unsafeBitCast(paths, to: NSArray.self) as? [String] else { return }
            let roots = Set(list.compactMap(FolderWatch.dependencyRoot))
            // Too many events to list: anything below may have changed.
            let lost = (0..<count).contains { flags[$0] & UInt32(kFSEventStreamEventFlagMustScanSubDirs) != 0 }
            guard lost || !roots.isEmpty else { return }
            // Held from here on: `stop` waits for this callback before the
            // object can go.
            let events = Unmanaged<Events>.fromOpaque(info).takeUnretainedValue()
            DispatchQueue.main.async { MainActor.assumeIsolated { events.report(lost ? [] : roots) } }
        }, &context, folders as CFArray, FSEventStreamEventId(kFSEventStreamEventIdSinceNow), latency, flags)
        guard let stream else { return nil }
        FSEventStreamSetDispatchQueue(stream, queue)
        guard FSEventStreamStart(stream) else {
            FSEventStreamInvalidate(stream)
            FSEventStreamRelease(stream)
            return nil
        }
        self.stream = stream
    }

    // Nothing is told once the watch was stopped.
    @MainActor private func report(_ roots: Set<String>) {
        lock.lock()
        let watching = stream != nil
        lock.unlock()
        if watching { changed(roots) }
    }

    // Blocks until the system handed over what it knows. Not for the main
    // thread, nor for the stream's queue.
    func flush() {
        lock.lock()
        defer { lock.unlock() }
        if let stream { FSEventStreamFlushSync(stream) }
    }

    func stop() {
        lock.lock()
        let stream = self.stream
        self.stream = nil
        lock.unlock()
        guard let stream else { return }
        FSEventStreamStop(stream)
        FSEventStreamInvalidate(stream)
        // A callback already running ends here.
        queue.sync {}
        FSEventStreamRelease(stream)
    }
}
