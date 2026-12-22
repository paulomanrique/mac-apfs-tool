import SwiftUI

#if !MAC_APFS_TOOL_TEST
@main
struct MacAPFSTool: App {
    @StateObject private var store = Store(native: Native(tool:
        Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/mac-apfs-tool")))
    @StateObject private var language = LanguageModel()
    var body: some Scene {
        Window("mac-apfs-tool", id: "mac-apfs-tool") {
            Dashboard(store: store)
                .task {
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
        Settings { LanguageSettings(language: language, store: store) }
    }
}
#endif
