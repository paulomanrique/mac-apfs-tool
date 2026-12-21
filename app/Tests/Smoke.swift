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

    @MainActor static func main() async throws {
        _ = NSApplication.shared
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
        precondition(restored.repos[1].totals.shared > 0 && restored.repos[1].totals.potential == 0)
        precondition(restored.repos[0].totals.shared == 0 && restored.errors.isEmpty)
        await restored.refresh([restored.repos[1]], dedup: true)
        precondition(restored.result?.detail.contains("Nenhum arquivo substituído") == true)
        restored.result = nil
        try render(Setup(store: restored, wizard: false), "hooks", NSSize(width: 560,height: 520))
        try render(Dashboard(store: restored), "dashboard", NSSize(width: 1080,height: 710))
        try render(Confirmation(store: restored, repos: [restored.repos[0]]), "confirm", NSSize(width: 560,height: 470))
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
        print("mac-apfs-tool smoke test passed")
    }
}
