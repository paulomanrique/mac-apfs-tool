import SwiftUI

#if !MAC_APFS_TOOL_TEST
// Quitting in the middle of a consolidation waits for it to finish.
final class QuitDelegate: NSObject, NSApplicationDelegate {
    weak var store: Store?

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let store, store.beginQuitting() else { return .terminateNow }
        Task {
            await store.finishBeforeQuitting()
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }
}

@main
struct MacAPFSTool: App {
    @NSApplicationDelegateAdaptor(QuitDelegate.self) private var delegate
    @StateObject private var store = Store(native: Native(tool:
        Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/mac-apfs-tool")))
    @StateObject private var language = LanguageModel()
    var body: some Scene {
        Window("mac-apfs-tool", id: "mac-apfs-tool") {
            Dashboard(store: store, language: language).followsLanguageDirection()
                .task {
                    delegate.store = store
                    let previous = UserDefaults.standard.persistentDomain(forName: "io.github.paulomanrique.grove")
                    store.importRepositories(previous?["repositories"] as? [String])
                    await store.start()
                    while !Task.isCancelled {
                        do { try await Task.sleep(for: .seconds(4)) } catch { return }
                        await store.checkEvents()
                        await store.shareDependencies()
                    }
                }
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1110, height: 740)
        .windowResizability(.contentMinSize)
        Settings { LanguageSettings(language: language, store: store).followsLanguageDirection() }
    }
}
#endif
