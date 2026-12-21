import SwiftUI

@main
struct Smoke {
    @MainActor static func render<V: View>(_ view: V, _ name: String, _ size: NSSize) throws {
        let host = NSHostingView(rootView: view.environment(\.colorScheme, .dark))
        host.frame = NSRect(origin: .zero, size: size)
        let window = NSWindow(contentRect: host.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let path = URL(fileURLWithPath: "target/mac-apfs-tool-" + name + ".png")
        try bitmap.representation(using: .png, properties: [:])!.write(to: path)
    }

    // Fixture repositories live under /projects, never under a real path. `trees`
    // lists extra or replacement worktree paths; `potential` is per tree.
    static func repoJSON(_ name: String, omitted: Int? = nil, signal: String? = nil, global: String? = nil,
                         trees: [String]? = nil, potential: Int = 156_000_000, measured: Bool = true) -> String {
        var extra = omitted.map { ",\"omitted\":\($0)" } ?? ""
        extra += global.map { ",\"global\":\"\($0)\"" } ?? ""
        let totals = measured
            ? "{\"size\":482000000,\"shared\":0,\"potential\":\(potential),\"files\":9120}" : "null"
        let list = (trees ?? ["/projects/\(name)"]).enumerated().map { index, path in
            "{\"path\":\"\(path)\",\"branch\":\"\(index == 0 ? "main" : "feat-\(index)")\",\"totals\":\(totals)}"
        }.joined(separator: ",")
        return """
        {"common":"/projects/\(name)/.git","signal":"\(signal ?? "/projects/\(name)/.git/mac-apfs-tool-event")",\
        "scope":"scope-\(name)","hooks":"missing","missing":[],"replaced":0\(extra),"trees":[\(list)]}
        """
    }

    static func hookJSON(_ state: String, reasons: [String] = [], target: String? = nil,
                         git: String? = "git version 2.54.0 (Apple Git-157)") -> String {
        let reasons = reasons.map { "\"\($0)\"" }.joined(separator: ",")
        let target = target.map { "\"\($0)\"" } ?? "null"
        let git = git.map { "\"\($0)\"" } ?? "null"
        return """
        {"state":"\(state)","reasons":[\(reasons)],"destination":"/projects/demo/.gitconfig",\
        "destination_target":\(target),"fragment":"/projects/demo/data/git-hook.gitconfig",\
        "git_path":"/usr/bin/git","git_version":\(git),"executable":"/projects/demo/mac-apfs-tool"}
        """
    }

    static func progressJSON(_ phase: String, done: Int?, total: Int?, pass: String = "scan",
                             targets: Int = 0, reviewed: Int = 0) -> String {
        let extra = done.map { ",\"done\":\($0),\"total\":\(total ?? 0)" } ?? ""
        return """
        {"pass":"\(pass)","phase":"\(phase)","path":"/projects/atlas-web/node_modules/pkg/index.js",\
        "files":12800,"dirs":410,"checked":0,"candidates":0,"comparisons":0,"hashes":37,"groups":0,\
        "targets":\(targets),"reviewed":\(reviewed),"replaced":0,"skipped":0,"hash_bytes":null\(extra)}
        """
    }

    static func script(_ url: URL, _ body: String) throws {
        try ("#!/bin/sh\n" + body + "\n").write(to: url, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
    }

    // Old CLI output (no done/total/omitted) must keep decoding with defaults.
    static func schemaChecks() throws {
        let decoder = JSONDecoder.tool
        let old = try decoder.decode(ScanProgress.self, from: Data(progressJSON("Hashing contents", done: nil, total: nil).utf8))
        precondition(old.done == 0 && old.total == 0 && old.fraction == nil)
        precondition(old.detail == "37 leituras iniciadas")
        let oldReplace = try decoder.decode(ScanProgress.self, from: Data(
            progressJSON("Replacing", done: nil, total: nil, pass: "prepare", targets: 4, reviewed: 1).utf8))
        precondition(oldReplace.fraction == 0.25)
        let new = try decoder.decode(ScanProgress.self, from: Data(progressJSON("Hashing contents", done: 12800, total: 51200).utf8))
        precondition(new.done == 12800 && new.total == 51200 && new.fraction == 0.25)
        precondition(new.detail == "12.800 de 51.200 leituras")
        let clones = try decoder.decode(ScanProgress.self, from: Data(progressJSON("Checking clones", done: 1, total: 4).utf8))
        precondition(clones.detail == "1 de 4 arquivos")
        let compare = try decoder.decode(ScanProgress.self, from: Data(progressJSON("Comparing bytes", done: 2, total: 3).utf8))
        precondition(compare.detail == "2 de 3 comparações")
        let inventory = try decoder.decode(ScanProgress.self, from: Data(progressJSON("Reading directory", done: 0, total: 0).utf8))
        precondition(inventory.fraction == nil)
        let legacy = try decoder.decode(Repo.self, from: Data(repoJSON("atlas-web").utf8))
        precondition(legacy.omitted == 0 && legacy.trees.count == 1)
        let partial = try decoder.decode(Repo.self, from: Data(repoJSON("atlas-web", omitted: 3).utf8))
        precondition(partial.omitted == 3)
        // An older CLI has no `global`; coverage values decode, unknown ones fall back.
        precondition(legacy.global == nil && partial.global == nil)
        for (raw, expected) in [("covered", Coverage.covered), ("excluded", .excluded), ("user-disabled", .userDisabled),
                                ("partial", .partial), ("off", .off), ("unknown", .unknown), ("from-the-future", .unknown)] {
            let repo = try decoder.decode(Repo.self, from: Data(repoJSON("atlas-web", global: raw).utf8))
            precondition(repo.global == expected, raw)
        }
        // Status JSON, including a state this app does not know and missing optional fields.
        let status = try decoder.decode(GlobalHook.self, from: Data(hookJSON("conflict", reasons: ["Foreign key"], target: "/projects/real").utf8))
        precondition(status.state == .conflict && status.reasons == ["Foreign key"] && status.tracks == false)
        precondition(status.destination == "/projects/demo/.gitconfig" && status.destinationTarget == "/projects/real")
        precondition(status.gitVersion == "git version 2.54.0 (Apple Git-157)" && status.gitPath == "/usr/bin/git")
        let unknown = try decoder.decode(GlobalHook.self, from: Data(hookJSON("from-the-future", git: nil).utf8))
        precondition(unknown.state == .other && unknown.gitVersion == nil && unknown.destinationTarget == nil)
        let bare = try decoder.decode(GlobalHook.self, from: Data("{\"state\":\"missing\"}".utf8))
        precondition(bare.state == .missing && bare.reasons.isEmpty && bare.destination.isEmpty)
        for state in ["installed", "stale", "disabled"] {
            let tracked = try decoder.decode(GlobalHook.self, from: Data(hookJSON(state).utf8))
            precondition(tracked.tracks, state)
        }
        // Discovery records: text paths are kept, base64-only records are skipped.
        let queue = try decoder.decode(DiscoveryList.self, from: Data("""
        {"discovered":[{"root":"/projects/one","common":"/projects/one/.git","at":1},\
        {"root_b64":"L3Byb2plY3RzL/8=","common_b64":"L3Byb2plY3RzL/8vLmdpdA==","at":2},\
        {"root":"/projects/two","common":"/projects/two/.git","at":3}]}
        """.utf8))
        precondition(queue.items.map(\.root) == ["/projects/one", "/projects/two"])
        let empty = try decoder.decode(DiscoveryList.self, from: Data("{\"discovered\":[]}".utf8))
        precondition(empty.items.isEmpty)
    }

    @MainActor static func main() async throws {
        _ = NSApplication.shared
        try schemaChecks()
        let suite = "mac-apfs-tool-test-" + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let tool = URL(fileURLWithPath: "target/release/mac-apfs-tool.app/Contents/MacOS/mac-apfs-tool")
        // Every call of the real CLI runs with its own Git configuration, home and
        // app data directory, so no test can read or write the real ones.
        let sandbox = try tempDir("mac-apfs-tool-sandbox-")
        defer { try? FileManager.default.removeItem(at: sandbox) }
        let native = Native(tool: tool, environment: try isolated(sandbox))
        let store = Store(native: native, defaults: defaults)
        await store.start()
        precondition(store.panel != nil)
        store.panel = nil
        let root = CommandLine.arguments[1]
        await store.add(["atlas-web", "wt 1", "orbit-api"].map { root + "/" + $0 })
        precondition(store.repos.count == 2 && store.errors.isEmpty)
        try render(Setup(store: store, wizard: true), "setup", NSSize(width: 560, height: 460))
        await store.changeHooks(store.repos[0], .install)
        precondition(store.repos[0].hooks == .installed)
        let restored = Store(native: native, defaults: defaults)
        restored.importRepositories([])
        await restored.start()
        precondition(restored.repos.count == 2 && restored.repos[0].trees.count == 3)
        precondition(restored.repos[0].totals.potential > 0)
        // Launch reads the global hook status first; nothing is installed here.
        precondition(restored.globalHook?.state == .missing && restored.globalError == nil)
        precondition(restored.repos.allSatisfy { $0.global == .off })
        // First sight of each repository records its worktrees without an offer.
        precondition(restored.offers.isEmpty)
        restored.autoloadSetup = false
        store.autoloadSetup = false
        let git = Process()
        git.executableURL = URL(fileURLWithPath: "/usr/bin/git")
        git.arguments = ["-C", root + "/wt 1", "checkout", "-q", "-b", "fix/login"]
        try git.run()
        git.waitUntilExit()
        precondition(git.terminationStatus == 0)
        await restored.checkEvents()
        precondition(restored.repos[0].trees.contains(where: { $0.branch == "fix/login" }))
        var updates: [ScanProgress] = []
        let token = restored.$progress.sink { event in
            if let event {
                precondition(restored.busy != nil && restored.activeRepo == restored.repos[1].id)
                updates.append(event)
            }
        }
        await restored.refresh([restored.repos[1]], dedup: true)
        token.cancel()
        precondition(updates.first?.pass == "prepare")
        precondition(updates.contains { $0.replacing && $0.targets == 1 && $0.reviewed == 1 && $0.replaced == 1 })
        precondition(updates.last?.pass == "verify")
        precondition(restored.busy == nil && restored.activeRepo == nil && restored.progress == nil)
        precondition(restored.result?.detail.contains("1 arquivo substituído") == true)
        try render(Dashboard(store: restored), "complete", NSSize(width: 980, height: 640))
        await restored.refresh(restored.repos)
        precondition(restored.result?.detail.contains("1 arquivo substituído") == true)
        store.repos = restored.repos
        store.lastScan = restored.lastScan
        store.busy = "Deduplicando orbit-api"
        store.activeRepo = store.repos[1].id
        store.deduplicating = true
        store.progress = updates.last(where: { $0.replacing })
        try render(Dashboard(store: store), "progress", NSSize(width: 930, height: 590))
        store.busy = nil
        store.activeRepo = nil
        store.progress = nil
        store.deduplicating = false
        store.busy = "Analisando atlas-web · Repositório 1 de 2"
        store.activeRepo = store.repos[0].id
        store.canCancel = true
        store.progress = try JSONDecoder.tool.decode(ScanProgress.self,
            from: Data(progressJSON("Hashing contents", done: 12800, total: 51200).utf8))
        try render(Dashboard(store: store), "progress-scan", NSSize(width: 930, height: 590))
        store.busy = nil
        store.activeRepo = nil
        store.progress = nil
        store.canCancel = false
        precondition(restored.repos[1].totals.shared > 0 && restored.repos[1].totals.potential == 0)
        precondition(restored.repos[0].totals.shared == 0 && restored.errors.isEmpty)
        await restored.refresh([restored.repos[1]], dedup: true)
        precondition(restored.result?.detail.contains("Nenhum arquivo substituído") == true)
        restored.result = nil
        try render(Setup(store: restored, wizard: false), "hooks", NSSize(width: 560,height: 520))
        try render(Dashboard(store: restored), "dashboard", NSSize(width: 1080,height: 710))
        try render(Confirmation(store: restored, repos: [restored.repos[0]]), "confirm", NSSize(width: 560,height: 470))
        restored.repos[0].omitted = 3
        restored.repos[1].omitted = 1
        try render(Dashboard(store: restored), "partial", NSSize(width: 1080,height: 710))
        try render(Confirmation(store: restored, repos: [restored.repos[0]]), "confirm-partial", NSSize(width: 560,height: 500))
        restored.repos[0].omitted = 0
        restored.repos[1].omitted = 0
        let stage = URL(fileURLWithPath: root + "/atlas-web/.mac-apfs-tool-exchange")
        try FileManager.default.createDirectory(at: stage, withIntermediateDirectories: false)
        await restored.refresh(restored.repos, dedup: true)
        precondition(restored.result?.failed == true && restored.result?.detail.contains(".mac-apfs-tool-exchange") == true)
        precondition(restored.busy == nil && restored.progress == nil && restored.lastScan[restored.repos[0].id] == nil)
        precondition(restored.repos[1].totals.shared > 0)
        try render(Dashboard(store: restored), "interrupted", NSSize(width: 930, height: 590))
        await restored.changeHooks(restored.repos[0], .remove)
        precondition(restored.repos[0].hooks == .missing)
        await store.changeHooks(store.repos[0], .status)
        precondition(store.repos[0].hooks == .missing)
        defaults.removeObject(forKey: "repositories")
        store.importRepositories([root + "/atlas-web"])
        precondition(defaults.stringArray(forKey: "repositories") == [root + "/atlas-web"])
        try await cancelChecks(root: root)
        try await globalChecks(tool: tool)
        try logicChecks(tool: tool)
        try globalRenders(tool: tool)
        print("mac-apfs-tool smoke test passed")
    }

    // MARK: Isolation helpers

    static func realPath(_ path: String) -> String {
        var buffer = [CChar](repeating: 0, count: Int(PATH_MAX) + 1)
        return realpath(path, &buffer) != nil ? String(cString: buffer) : path
    }

    // A fresh, canonical (/var -> /private/var) temporary directory.
    static func tempDir(_ prefix: String) throws -> URL {
        let url = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent(prefix + UUID().uuidString)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return URL(fileURLWithPath: realPath(url.path))
    }

    // The environment that confines Git configuration, the home directory and
    // the app data directory (the global hook's files) to `base`.
    static func isolated(_ base: URL) throws -> [String: String] {
        let home = base.appendingPathComponent("home"), xdg = base.appendingPathComponent("xdg")
        for dir in [home, xdg] { try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true) }
        let environment = [
            "HOME": home.path,
            "XDG_CONFIG_HOME": xdg.path,
            "GIT_CONFIG_GLOBAL": base.appendingPathComponent("gitconfig").path,
            "GIT_CONFIG_NOSYSTEM": "1",
            "MAC_APFS_TOOL_DATA_DIR": base.appendingPathComponent("data").path,
        ]
        // Never hand a test a path outside its temporary directory.
        for value in environment.values where value != "1" {
            precondition(value.hasPrefix(base.path + "/"), "unisolated environment value: \(value)")
        }
        return environment
    }

    @discardableResult
    static func git(_ directory: String, _ arguments: [String], environment: [String: String]) throws -> Int32 {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/git")
        process.arguments = ["-C", directory] + arguments
        process.environment = ProcessInfo.processInfo.environment.merging(environment) { _, new in new }
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        precondition(process.terminationStatus == 0, "git \(arguments.joined(separator: " ")) failed")
        return process.terminationStatus
    }

    // A one-commit repository under `base`, created with an empty Git configuration.
    static func fixture(_ name: String, in base: URL) throws -> String {
        let path = base.appendingPathComponent(name).path
        try FileManager.default.createDirectory(atPath: path, withIntermediateDirectories: true)
        let quiet = ["GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1"]
        try git(path, ["init", "-q", "--template=", "-b", "main"], environment: quiet)
        try Data("sample".utf8).write(to: URL(fileURLWithPath: path + "/example"))
        try git(path, ["add", "example"], environment: quiet)
        try git(path, ["-c", "user.name=fixture", "-c", "user.email=fixture@localhost", "commit", "-qm", "test"],
                environment: quiet)
        return path
    }

    // MARK: Global hook against the real CLI, fully isolated

    @MainActor static func globalChecks(tool: URL) async throws {
        let base = try tempDir("mac-apfs-tool-global-")
        defer { try? FileManager.default.removeItem(at: base) }
        let environment = try isolated(base)
        let config = environment["GIT_CONFIG_GLOBAL"]!
        let suite = "mac-apfs-tool-global-" + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = Store(native: Native(tool: tool, environment: environment), defaults: defaults)
        store.autoloadSetup = false
        let alpha = try fixture("alpha", in: base), bravo = try fixture("bravo", in: base)
        let charlie = try fixture("charlie", in: base)

        await store.add([alpha])
        precondition(store.repos.count == 1 && store.errors.isEmpty && store.repos[0].global == .off)
        await store.loadGlobal()
        precondition(store.globalError == nil && store.globalHook?.state == .missing)
        precondition(store.globalHook?.destination == config, "the destination must be the isolated file")
        precondition(!FileManager.default.fileExists(atPath: store.repos[0].signal))

        // Install: the destination comes from the last status, and the added
        // repository is tracked, which makes it covered.
        await store.installGlobal()
        precondition(store.globalError == nil && store.errors.isEmpty && store.busy == nil)
        precondition(store.globalHook?.state == .installed)
        precondition(store.hookActivity == "Hook global ativado")
        precondition(store.repos[0].global == .covered)
        precondition(FileManager.default.fileExists(atPath: store.repos[0].signal))
        let text = try String(contentsOfFile: config, encoding: .utf8)
        precondition(text.contains("include") && text.contains(store.globalHook!.fragment))
        await store.loadGlobal()
        precondition(store.globalHook?.state == .installed)

        // A fragment that no longer matches the app is stale, and repair fixes it.
        let fragment = URL(fileURLWithPath: store.globalHook!.fragment)
        let original = try Data(contentsOf: fragment)
        try (original + Data("# changed\n".utf8)).write(to: fragment)
        await store.loadGlobal()
        precondition(store.globalHook?.state == .stale)
        await store.repairGlobal()
        precondition(store.globalHook?.state == .installed && store.hookActivity == "Hook global reparado")
        let repaired = try Data(contentsOf: fragment)
        precondition(repaired == original && store.repos[0].global == .covered)

        // A repository added afterwards is tracked by add().
        await store.add([bravo])
        precondition(store.repos.count == 2 && store.errors.isEmpty)
        precondition(store.repos[1].global == .covered && FileManager.default.fileExists(atPath: store.repos[1].signal))

        // Exclude removes the marker and the coverage; include restores both.
        await store.exclude(store.repos[0])
        precondition(store.repos[0].global == .excluded && store.errors.isEmpty)
        precondition(!FileManager.default.fileExists(atPath: store.repos[0].signal))
        precondition(store.hookActivity == "alpha · Hook global · Excluído do hook global")
        await store.include(store.repos[0])
        precondition(store.repos[0].global == .covered && FileManager.default.fileExists(atPath: store.repos[0].signal))

        // A repository the hook sees but the app does not track is discovered,
        // from a checkout made by plain Git. Ignoring it hides it, even when the
        // hook queues it again; showing ignored repositories brings it back.
        try git(charlie, ["checkout", "-q", "-b", "topic"], environment: environment)
        await store.loadDiscovered()
        let found = store.visibleDiscoveries
        precondition(found.count == 1 && found[0].root == charlie && found[0].common == charlie + "/.git", "\(found)")
        await store.ignore(found[0])
        precondition(store.ignored == [charlie + "/.git"] && store.discovered.isEmpty)
        precondition(defaults.stringArray(forKey: "ignoredDiscoveries") == [charlie + "/.git"])
        try git(charlie, ["checkout", "-q", "-b", "topic-2"], environment: environment)
        await store.loadDiscovered()
        precondition(store.discovered.count == 1 && store.visibleDiscoveries.isEmpty)
        store.showIgnored()
        precondition(store.ignored.isEmpty && defaults.object(forKey: "ignoredDiscoveries") == nil)
        await adoptCheck(store, charlie: charlie)

        // Forgetting untracks (marker gone) and remembers the repository as ignored.
        let marker = store.repos[1].signal, common = store.repos[1].common
        precondition(FileManager.default.fileExists(atPath: marker))
        await store.forget(bravo)?.value
        precondition(store.repos.count == 2 && !FileManager.default.fileExists(atPath: marker))
        precondition(store.ignored == [common] && store.visibleDiscoveries.isEmpty)

        // Remove leaves the repositories, and their coverage is read again.
        await store.removeGlobal()
        precondition(store.globalError == nil && store.errors.isEmpty && store.busy == nil)
        precondition(store.globalHook?.state == .missing && store.hookActivity == "Hook global removido")
        precondition(store.repos.allSatisfy { $0.global == .off })
        precondition(!((try? String(contentsOfFile: config, encoding: .utf8))?.contains("mac-apfs-tool") ?? false))
        await store.loadGlobal()
        precondition(store.globalHook?.state == .missing)

        // A failed status is an error, not "missing".
        let broken = Store(native: Native(tool: base.appendingPathComponent("absent"), environment: environment),
                           defaults: defaults)
        await broken.loadGlobal()
        precondition(broken.globalHook == nil && broken.globalError != nil)
    }

    // Adding a discovered repository tracks it and removes it from the queue.
    @MainActor static func adoptCheck(_ store: Store, charlie: String) async {
        let item = store.visibleDiscoveries.first
        precondition(item?.root == charlie)
        await store.adopt(item!)
        precondition(store.repos.contains { $0.path == charlie } && store.errors.isEmpty)
        precondition(store.discovered.isEmpty && store.visibleDiscoveries.isEmpty)
        let adopted = store.repos.first { $0.path == charlie }
        precondition(adopted?.global == .covered && FileManager.default.fileExists(atPath: adopted!.signal))
    }

    // MARK: Discovery filtering and new-worktree offers

    @MainActor static func logicChecks(tool: URL) throws {
        let decoder = JSONDecoder.tool
        let atlas = try decoder.decode(Repo.self, from: Data(repoJSON("atlas-web").utf8))
        let orbit = try decoder.decode(Repo.self, from: Data(repoJSON("orbit-api").utf8))
        let found = ["atlas-web", "orbit-api", "lumen-docs", "tide-kit"].map {
            Discovery(root: "/projects/" + $0, common: "/projects/\($0)/.git")
        }
        let suite = "mac-apfs-tool-logic-" + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(["/projects/tide-kit/.git/"], forKey: "ignoredDiscoveries")
        let store = Store(native: Native(tool: tool), defaults: defaults)
        store.repos = [atlas, orbit]
        store.discovered = found
        // Added repositories and ignored common directories (also with a trailing
        // slash) are hidden.
        precondition(store.visibleDiscoveries == [found[2]])
        store.repos = [atlas]
        precondition(store.visibleDiscoveries == [found[1], found[2]])
        precondition(Store.filter(found, repos: [], ignored: []) == found)

        // New worktrees. The first sight of a repository only records its trees.
        let main = "/projects/atlas-web", extra = "/projects/atlas-web-wt"
        func atlasTrees(_ trees: [String], potential: Int = 156_000_000, measured: Bool = true) throws -> Repo {
            try decoder.decode(Repo.self, from: Data(
                repoJSON("atlas-web", trees: trees, potential: potential, measured: measured).utf8))
        }
        let sessions = Store(native: Native(tool: tool), defaults: defaults)
        sessions.repos = [atlas]
        sessions.reconcileWorktrees(try atlasTrees([main]))
        precondition(sessions.offers.isEmpty)
        sessions.reconcileWorktrees(try atlasTrees([main]))
        precondition(sessions.offers.isEmpty)
        // A new tree seen without measurements cannot be judged yet.
        sessions.reconcileWorktrees(try atlasTrees([main, extra], measured: false))
        precondition(sessions.offers.isEmpty)
        // Measured, with duplicate bytes: an offer for the new tree only.
        let withExtra = try atlasTrees([main, extra])
        sessions.reconcileWorktrees(withExtra)
        precondition(sessions.offers == [WorktreeOffer(repo: atlas.id, paths: [extra])])
        precondition(sessions.offers[0].names == "atlas-web-wt")
        sessions.reconcileWorktrees(withExtra)
        precondition(sessions.offers.count == 1, "the same offer is not repeated")
        // The offer survives a restart (it is derived from what was seen, not stored).
        let restarted = Store(native: Native(tool: tool), defaults: defaults)
        restarted.reconcileWorktrees(withExtra)
        precondition(restarted.offers.map(\.paths) == [[extra]])
        // Dismissing marks the tree as seen.
        sessions.dismissOffer(sessions.offers[0])
        precondition(sessions.offers.isEmpty)
        sessions.reconcileWorktrees(withExtra)
        precondition(sessions.offers.isEmpty)
        let afterDismiss = Store(native: Native(tool: tool), defaults: defaults)
        afterDismiss.reconcileWorktrees(withExtra)
        precondition(afterDismiss.offers.isEmpty)
        // Nothing to share: a new tree is marked as seen without an offer.
        let third = "/projects/atlas-web-wt-2"
        sessions.reconcileWorktrees(try atlasTrees([main, extra, third], potential: 0))
        precondition(sessions.offers.isEmpty)
        sessions.reconcileWorktrees(try atlasTrees([main, extra, third]))
        precondition(sessions.offers.isEmpty)
        // A newer tree, offered, then accepted: the usual confirmation opens for it.
        let fourth = "/projects/atlas-web-wt-3"
        let latest = try atlasTrees([main, extra, third, fourth])
        sessions.repos = [latest]
        sessions.reconcileWorktrees(latest)
        precondition(sessions.offers.map(\.paths) == [[fourth]])
        sessions.acceptOffer(sessions.offers[0])
        precondition(sessions.offers.isEmpty)
        guard case .confirm(let repos)? = sessions.panel else { preconditionFailure("no confirmation") }
        precondition(repos.map(\.id) == [atlas.id])
    }

    // MARK: Renders

    @MainActor static func renderStore(tool: URL, defaults: UserDefaults, global: [String], hook: String?,
                                       error: String? = nil) throws -> Store {
        let decoder = JSONDecoder.tool
        let names = ["atlas-web", "orbit-api", "lumen-docs", "tide-kit"]
        let store = Store(native: Native(tool: tool), defaults: defaults)
        store.autoloadSetup = false
        store.repos = try zip(names, global).map {
            try decoder.decode(Repo.self, from: Data(repoJSON($0, global: $1).utf8))
        }
        store.lastScan = Dictionary(uniqueKeysWithValues: store.repos.map { ($0.id, Date(timeIntervalSince1970: 1_700_000_000)) })
        store.globalHook = try hook.map { try decoder.decode(GlobalHook.self, from: Data($0.utf8)) }
        store.globalError = error
        return store
    }

    @MainActor static func globalRenders(tool: URL) throws {
        let suite = "mac-apfs-tool-render-" + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        // The sheet is about 590 pt tall with its default list; the `-full` renders
        // give the list more room so every row can be inspected.
        let size = NSSize(width: 560, height: 600)

        // Wizard, step 2: the global hook is not installed yet.
        let wizard = try renderStore(tool: tool, defaults: defaults, global: ["off", "off"], hook: hookJSON("missing"))
        try render(Setup(store: wizard, wizard: true, second: true), "global-wizard", size)
        try render(Setup(store: wizard, wizard: true, second: true, listHeight: 330), "global-wizard-full",
                   NSSize(width: 560, height: 592))

        // Settings: installed, every coverage label, two discoveries, one ignored.
        defaults.set(["/projects/old-one/.git"], forKey: "ignoredDiscoveries")
        let installed = try renderStore(tool: tool, defaults: defaults,
                                        global: ["covered", "excluded", "partial", "user-disabled"],
                                        hook: hookJSON("installed"))
        installed.discovered = [
            Discovery(root: "/projects/scratch-pad", common: "/projects/scratch-pad/.git"),
            Discovery(root: "/projects/deep/nested/folders/for/a/very/long/repository/path/to/check/truncation/in-the-middle",
                      common: "/projects/deep/.git"),
        ]
        installed.hookActivity = "Hook global ativado · 4 repositórios"
        try render(Setup(store: installed, wizard: false), "global-installed", size)
        try render(Setup(store: installed, wizard: false, listHeight: 1140), "global-installed-full",
                   NSSize(width: 560, height: 262 + 1140))
        installed.repos[0].global = .off
        installed.repos[1].global = nil
        installed.repos[2].global = .unknown
        installed.hookActivity = nil
        try render(Setup(store: installed, wizard: false, listHeight: 1140), "global-installed-other",
                   NSSize(width: 560, height: 262 + 1140))
        defaults.removeObject(forKey: "ignoredDiscoveries")

        let unsupported = try renderStore(tool: tool, defaults: defaults, global: ["off", "off"],
                                          hook: hookJSON("unsupported", reasons: ["git does not run named hooks"]))
        try render(Setup(store: unsupported, wizard: false, listHeight: 330), "global-unsupported", size)

        let conflict = try renderStore(tool: tool, defaults: defaults, global: ["off", "off"],
                                       hook: hookJSON("conflict", reasons: [
                                           "Foreign key hook.mac-apfs-tool.command in /projects/demo/shared.gitconfig",
                                           "The include for the fragment appears more than once"]))
        try render(Setup(store: conflict, wizard: false), "global-conflict", size)

        // A stale fragment through a symlinked configuration, and a failed action.
        let stale = try renderStore(tool: tool, defaults: defaults, global: ["covered", "covered"],
                                    hook: hookJSON("stale", target: "/projects/dotfiles/git/config"),
                                    error: "Another operation is in progress")
        try render(Setup(store: stale, wizard: false), "global-stale", size)

        let failed = try renderStore(tool: tool, defaults: defaults, global: ["off", "off"], hook: nil,
                                     error: "O processo terminou sem relatório (código 1).")
        try render(Setup(store: failed, wizard: false), "global-error", size)

        // Dashboard: a new worktree with duplicates to share, global coverage.
        let decoder = JSONDecoder.tool
        let offered = try renderStore(tool: tool, defaults: defaults, global: ["covered", "off", "partial", "excluded"],
                                      hook: hookJSON("installed"))
        offered.repos[0] = try decoder.decode(Repo.self, from: Data(repoJSON(
            "atlas-web", global: "covered", trees: ["/projects/atlas-web", "/projects/atlas-web-hotfix"]).utf8))
        offered.lastScan[offered.repos[0].id] = Date(timeIntervalSince1970: 1_700_000_000)
        offered.offers = [WorktreeOffer(repo: offered.repos[0].id, paths: ["/projects/atlas-web-hotfix"])]
        try render(Dashboard(store: offered), "global-offer", NSSize(width: 1080, height: 710))    }

    static func invocations(_ log: URL) throws -> Int {
        try String(contentsOf: log, encoding: .utf8).split(separator: "\n").count
    }

    // precondition's autoclosure cannot await.
    static func check(_ ok: Bool, _ message: String = "") { precondition(ok, message) }

    static func childPid(_ file: URL) throws -> Int32 {
        let text = try String(contentsOf: file, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        guard let pid = Int32(text) else { throw CocoaError(.fileReadCorruptFile) }
        return pid
    }

    // True if the process no longer exists. Cancellation must wait for the
    // child's exit, so callers check this as soon as the call returns.
    static func exited(_ pid: Int32) -> Bool { kill(pid, 0) == -1 && errno == ESRCH }

    // True once the process no longer exists; polls for up to 5 s.
    static func gone(_ pid: Int32) async -> Bool {
        for _ in 0..<500 {
            if kill(pid, 0) == -1 && errno == ESRCH { return true }
            try? await Task.sleep(nanoseconds: 10_000_000)
        }
        return false
    }

    // Polls on the main actor for up to 5 s, so a regression fails instead of hanging.
    @MainActor static func waitFor(_ condition: @MainActor () -> Bool) async -> Bool {
        for _ in 0..<500 {
            if condition() { return true }
            try? await Task.sleep(nanoseconds: 10_000_000)
        }
        return false
    }

    @MainActor static func freshStore(dir: URL, tool: URL) throws -> (store: Store, defaults: UserDefaults) {
        let defaults = UserDefaults(suiteName: "mac-apfs-tool-cancel-" + UUID().uuidString)!
        let store = Store(native: Native(tool: tool), defaults: defaults)
        store.repos = try ["atlas-web", "orbit-api"].map {
            try JSONDecoder.tool.decode(Repo.self, from: Data(
                repoJSON($0, signal: dir.appendingPathComponent($0 + ".signal").path).utf8))
        }
        store.lastScan = Dictionary(uniqueKeysWithValues: store.repos.map { ($0.id, Date(timeIntervalSince1970: 1_700_000_000)) })
        return (store, defaults)
    }

    // A controllable fake tool: logs each invocation, reports its pid, emits one
    // progress event and then sleeps (exec, so the pid is the sleeper itself).
    @MainActor static func cancelChecks(root: String) async throws {
        let dir = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("mac-apfs-tool-fake-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let log = dir.appendingPathComponent("invocations.log"), pidFile = dir.appendingPathComponent("pid")
        let tool = dir.appendingPathComponent("fake-tool")
        let event = "mac-apfs-tool-progress " + progressJSON("Checking clones", done: 1, total: 4)
        try script(tool, """
        echo "$@" >> '\(log.path)'
        echo $$ > '\(pidFile.path)'
        echo '\(event)' >&2
        exec sleep 60
        """)
        let suite = "mac-apfs-tool-cancel-" + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = Store(native: Native(tool: tool), defaults: defaults)
        let decoder = JSONDecoder.tool
        store.repos = try ["atlas-web", "orbit-api"].map {
            try decoder.decode(Repo.self, from: Data(repoJSON($0, signal: dir.appendingPathComponent($0 + ".signal").path).utf8))
        }
        let stamp = Date(timeIntervalSince1970: 1_700_000_000)
        store.lastScan = Dictionary(uniqueKeysWithValues: store.repos.map { ($0.id, stamp) })
        let before = store.repos.map(\.totals.potential)
        // Hook markers exist, so an unrestored marker would restart a repository.
        for repo in store.repos { try Data().write(to: URL(fileURLWithPath: repo.signal)) }
        var early = false, requested = false, aliveAtCancel = false, timedOut = false
        let ready = store.$canCancel.sink { value in
            if value && store.progress == nil && !requested { early = true }
        }
        let first = store.$progress.sink { event in
            guard event != nil, !requested else { return }
            requested = true
            // The child must still be running when the cancel is requested.
            aliveAtCancel = (try? childPid(pidFile)).map { kill($0, 0) == 0 } ?? false
            store.cancelRefresh()
        }
        // Fail fast instead of hanging if progress never arrives while the child sleeps.
        let watchdog = Task { @MainActor in
            try? await Task.sleep(nanoseconds: 10_000_000_000)
            if !requested { timedOut = true; store.cancelRefresh() }
        }
        await store.refresh(store.repos)
        watchdog.cancel()
        ready.cancel()
        first.cancel()
        precondition(!timedOut, "no progress while the child was running")
        precondition(early && requested && aliveAtCancel)
        let pid = try childPid(pidFile)
        check(exited(pid), "refresh returned before the child exited")
        let count = try invocations(log)
        precondition(count == 1)
        precondition(store.busy == nil && store.activeRepo == nil && store.progress == nil)
        precondition(!store.canCancel && !store.cancelling)
        precondition(store.errors.isEmpty && store.result == nil)
        precondition(store.repos.map(\.totals.potential) == before && store.repos.allSatisfy { $0.measured })
        precondition(store.lastScan.count == 2 && store.lastScan.values.allSatisfy { $0 == stamp })
        precondition(store.lastActivityCancelled && store.lastActivity?.hasPrefix("Análise cancelada · atlas-web · ") == true)
        await store.checkEvents()
        let countAfter = try invocations(log)
        precondition(countAfter == 1)
        precondition(store.busy == nil)
        try render(Dashboard(store: store), "cancelled", NSSize(width: 930, height: 590))

        // Live progress: the event must reach the store while the child is still
        // running (the old 64 KiB blocking read only delivered it at exit).
        let live = try freshStore(dir: dir, tool: tool)
        let liveRun = Task { @MainActor in await live.store.refresh(live.store.repos) }
        check(await waitFor { live.store.progress != nil && live.store.canCancel },
                     "progress did not arrive while the child was running")
        let livePid = try childPid(pidFile)
        precondition(kill(livePid, 0) == 0, "the child must still be running")
        live.store.cancelRefresh()
        await liveRun.value
        check(exited(livePid), "refresh returned before the child exited")
        precondition(live.store.lastActivityCancelled && live.store.errors.isEmpty)

        // Swift Task cancellation (a torn-down .task) behaves like the user cancel:
        // the child is terminated, no failure, totals kept, no further repository.
        try? FileManager.default.removeItem(at: log)
        let torn = try freshStore(dir: dir, tool: tool)
        let tornRun = Task { @MainActor in await torn.store.refresh(torn.store.repos) }
        check(await waitFor { torn.store.progress != nil },
                     "progress did not arrive while the child was running")
        let tornPid = try childPid(pidFile)
        precondition(kill(tornPid, 0) == 0, "the child must still be running")
        tornRun.cancel()
        await tornRun.value
        check(exited(tornPid), "the Task cancel returned before the child exited")
        let tornCount = try invocations(log); precondition(tornCount == 1)
        precondition(torn.store.busy == nil && torn.store.activeRepo == nil && torn.store.progress == nil)
        precondition(!torn.store.canCancel && !torn.store.cancelling)
        precondition(torn.store.errors.isEmpty && torn.store.result == nil)
        precondition(torn.store.repos.map(\.totals.potential) == before && torn.store.repos.allSatisfy { $0.measured })
        precondition(torn.store.lastScan.values.allSatisfy { $0 == stamp })
        precondition(torn.store.lastActivityCancelled && torn.store.lastActivity?.hasPrefix("Análise cancelada · atlas-web · ") == true)
        // Native.run itself reports ScanCancelled, never Failure, for a cancelled Task.
        let direct = Task { () -> Bool in
            do { _ = try await Native(tool: tool).run(["repo", "scan", "x"], cancel: CancelToken()); return false }
            catch is ScanCancelled { return true }
            catch { return false }
        }
        try await Task.sleep(nanoseconds: 300_000_000)
        direct.cancel()
        check(await direct.value, "a cancelled Task must throw ScanCancelled")
        check(exited(try childPid(pidFile)), "run returned before the child exited")

        // A run without a token (consolidation, hooks) is never interrupted: a
        // cancelled Task still waits for the child and reports its real outcome.
        let finished = dir.appendingPathComponent("finished")
        let steady = dir.appendingPathComponent("steady-tool")
        try script(steady, """
        sleep 1
        touch '\(finished.path)'
        echo "error: steady outcome" >&2
        exit 3
        """)
        let uninterrupted = Task { () -> String in
            do { _ = try await Native(tool: steady).run(["repo", "dedup", "--offline", "x", "y"]); return "ok" }
            catch is ScanCancelled { return "cancelled" }
            catch let failure as Failure { return failure.text }
            catch { return "other" }
        }
        try await Task.sleep(nanoseconds: 300_000_000)
        uninterrupted.cancel()
        let outcome = await uninterrupted.value
        check(outcome == "error: steady outcome", "a token-less run was interrupted: \(outcome)")
        check(FileManager.default.fileExists(atPath: finished.path), "the token-less child did not finish")

        // The CLI prints its error last: keep the final 4 KiB of other output.
        let noisy = dir.appendingPathComponent("noisy-tool")
        try script(noisy, """
        i=0
        while [ $i -lt 400 ]; do echo "diagnostic line $i with some filler text to pad the output out"; i=$((i+1)); done
        echo "error: the last line matters" >&2
        exit 1
        """)
        do {
            _ = try await Native(tool: noisy).run(["repo", "scan", "x"])
            preconditionFailure("the noisy tool must fail")
        } catch let failure as Failure {
            precondition(failure.text.hasSuffix("error: the last line matters"))
            precondition(failure.text.utf8.count <= 4096 && failure.text.contains("diagnostic line 399"))
        }
    }
}
