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

    static func repoJSON(_ name: String, omitted: Int? = nil, signal: String? = nil) -> String {
        let extra = omitted.map { ",\"omitted\":\($0)" } ?? ""
        return """
        {"common":"/projects/\(name)/.git","signal":"\(signal ?? "/projects/\(name)/.git/mac-apfs-tool-event")",\
        "scope":"scope-\(name)","hooks":"missing","missing":[],"replaced":0\(extra),\
        "trees":[{"path":"/projects/\(name)","branch":"main",\
        "totals":{"size":482000000,"shared":0,"potential":156000000,"files":9120}}]}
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
    }

    @MainActor static func main() async throws {
        _ = NSApplication.shared
        try schemaChecks()
        let suite = "mac-apfs-tool-test-" + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let tool = URL(fileURLWithPath: "target/release/mac-apfs-tool.app/Contents/MacOS/mac-apfs-tool")
        let native = Native(tool: tool)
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
        print("mac-apfs-tool smoke test passed")
    }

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
