import SwiftUI

extension String {
    // In a right-to-left language macOS wraps each value of a localized text in
    // invisible direction marks (U+2068, U+2069), and some texts start with
    // U+200F; a test looks past them.
    var plain: String { filter { !["\u{200F}", "\u{2068}", "\u{2069}"].contains($0) } }
}

@main
struct Smoke {
    // The language this run was launched with (`-AppleLanguages`), as the bundle
    // resolved it from the .lproj folders next to the executable.
    static let language = Bundle.main.preferredLocalizations.first ?? "en"

    // A text this test knows in two languages, to prove that the run really shows
    // its own; other languages answer with what the bundle has.
    static func expected(_ text: String, english: String, portuguese: String) -> String {
        switch language {
        case "en": english
        case "pt-BR": portuguese
        default: text
        }
    }

    // The localized text of a key in this run's language, formatted the way the
    // app formats it. Assertions on app text go through it, never a fixed string.
    static func tr(_ key: String, _ arguments: CVarArg...) -> String {
        String(format: NSLocalizedString(key, comment: ""), locale: Locale.current, arguments: arguments)
    }

    @MainActor static func render<V: View>(_ view: V, _ name: String, _ size: NSSize) throws {
        let host = NSHostingView(rootView: view.followsLanguageDirection().environment(\.colorScheme, .dark))
        host.frame = NSRect(origin: .zero, size: size)
        let window = NSWindow(contentRect: host.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let path = URL(fileURLWithPath: "target/mac-apfs-tool-\(name)-\(language).png")
        try bitmap.representation(using: .png, properties: [:])!.write(to: path)
    }

    // Fixture repositories live under /projects, never under a real path. `trees`
    // lists extra or replacement worktree paths; `potential` is per tree.
    static func repoJSON(_ name: String, omitted: Int? = nil, signal: String? = nil, global: String? = nil,
                         excluded: Bool? = nil, trees: [String]? = nil, potential: Int = 156_000_000,
                         measured: Bool = true) -> String {
        var extra = omitted.map { ",\"omitted\":\($0)" } ?? ""
        extra += global.map { ",\"global\":\"\($0)\"" } ?? ""
        extra += excluded.map { ",\"excluded_by_app\":\($0)" } ?? ""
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
                         git: String? = "git version 2.54.0 (Apple Git-157)",
                         name: String? = "mac-apfs-tool-1a2b3c4d") -> String {
        let reasons = reasons.map { "\"\($0)\"" }.joined(separator: ",")
        let target = target.map { "\"\($0)\"" } ?? "null"
        let git = git.map { "\"\($0)\"" } ?? "null"
        let name = name.map { "\"\($0)\"" } ?? "null"
        return """
        {"state":"\(state)","name":\(name),"reasons":[\(reasons)],"destination":"/projects/demo/.gitconfig",\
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
        precondition(old.detail == tr("%@ reads started", grouped(37)))
        precondition(old.detail == expected(old.detail, english: "37 reads started", portuguese: "37 leituras iniciadas"))
        let oldReplace = try decoder.decode(ScanProgress.self, from: Data(
            progressJSON("Replacing", done: nil, total: nil, pass: "prepare", targets: 4, reviewed: 1).utf8))
        precondition(oldReplace.fraction == 0.25)
        let new = try decoder.decode(ScanProgress.self, from: Data(progressJSON("Hashing contents", done: 12800, total: 51200).utf8))
        precondition(new.done == 12800 && new.total == 51200 && new.fraction == 0.25)
        precondition(new.detail == tr("%@ of %@ reads", grouped(12800), grouped(51200)))
        let clones = try decoder.decode(ScanProgress.self, from: Data(progressJSON("Checking clones", done: 1, total: 4).utf8))
        precondition(clones.detail == tr("%@ of %@ files", grouped(1), grouped(4)))
        let compare = try decoder.decode(ScanProgress.self, from: Data(progressJSON("Comparing bytes", done: 2, total: 3).utf8))
        precondition(compare.detail == tr("%@ of %@ comparisons", grouped(2), grouped(3)))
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
        // `excluded_by_app` is independent of coverage; an older CLI only says
        // `excluded` through the coverage.
        precondition(legacy.excludedByApp == false && partial.excludedByApp == false)
        let oldExcluded = try decoder.decode(Repo.self, from: Data(repoJSON("atlas-web", global: "excluded").utf8))
        precondition(oldExcluded.excludedByApp && oldExcluded.coverageButton == .include)
        let partialExcluded = try decoder.decode(Repo.self, from: Data(
            repoJSON("atlas-web", global: "partial", excluded: true).utf8))
        precondition(partialExcluded.global == .partial && partialExcluded.excludedByApp)
        precondition(partialExcluded.coverageButton == .include, "Include must show for a partial, excluded repository")
        let partialOpen = try decoder.decode(Repo.self, from: Data(
            repoJSON("atlas-web", global: "partial", excluded: false).utf8))
        precondition(!partialOpen.excludedByApp && partialOpen.coverageButton == .exclude)
        let coveredOpen = try decoder.decode(Repo.self, from: Data(repoJSON("atlas-web", global: "covered").utf8))
        precondition(coveredOpen.coverageButton == .exclude)
        for raw in ["off", "user-disabled", "stale", "unknown"] {
            let repo = try decoder.decode(Repo.self, from: Data(repoJSON("atlas-web", global: raw, excluded: false).utf8))
            precondition(repo.coverageButton == nil, raw)
        }
        // Status JSON, including a state this app does not know and missing optional fields.
        let status = try decoder.decode(GlobalHook.self, from: Data(hookJSON("conflict", reasons: ["Foreign key"], target: "/projects/real").utf8))
        precondition(status.state == .conflict && status.reasons == ["Foreign key"] && status.tracks == false)
        precondition(status.destination == "/projects/demo/.gitconfig" && status.destinationTarget == "/projects/real")
        precondition(status.gitVersion == "git version 2.54.0 (Apple Git-157)" && status.gitPath == "/usr/bin/git")
        let unknown = try decoder.decode(GlobalHook.self, from: Data(hookJSON("from-the-future", git: nil).utf8))
        precondition(unknown.state == .other && unknown.gitVersion == nil && unknown.destinationTarget == nil)
        let bare = try decoder.decode(GlobalHook.self, from: Data("{\"state\":\"missing\"}".utf8))
        precondition(bare.state == .missing && bare.reasons.isEmpty && bare.destination.isEmpty && bare.name == nil)
        // The disabled card names the key the status reports, never a retired one.
        let named = try decoder.decode(GlobalHook.self, from: Data(hookJSON("disabled").utf8))
        precondition(named.name == "mac-apfs-tool-1a2b3c4d")
        let namedText = (GlobalHookCard.description(named) ?? "").plain
        precondition(namedText.contains("hook.mac-apfs-tool-1a2b3c4d.enabled=false"), namedText)
        precondition(!namedText.contains("hook.mac-apfs-tool.enabled"))
        let anonymous = try decoder.decode(GlobalHook.self, from: Data(hookJSON("disabled", name: nil).utf8))
        let anonymousText = (GlobalHookCard.description(anonymous) ?? "").plain
        precondition(anonymous.name == nil && !anonymousText.isEmpty, anonymousText)
        precondition(!anonymousText.contains("hook.") && !anonymousText.contains("mac-apfs-tool"), anonymousText)
        precondition(GlobalHookCard.description(nil) == nil)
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
        let launch = CommandLine.arguments
        guard let flag = launch.firstIndex(of: "-AppleLanguages"), flag + 1 < launch.count else {
            preconditionFailure("run with -AppleLanguages '(en)' or another language")
        }
        let requested = launch[flag + 1].trimmingCharacters(in: CharacterSet(charactersIn: "()"))
        precondition(Bundle.main.preferredLocalizations.first == requested,
                     "asked for \(requested), the bundle resolved \(Bundle.main.preferredLocalizations)")
        try schemaChecks()
        try FileManager.default.createDirectory(at: preferences, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: preferences) }
        let suite = suiteName("test")
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let tool = URL(fileURLWithPath: "target/release/mac-apfs-tool.app/Contents/MacOS/mac-apfs-tool")
        // Every call of the real CLI runs with its own Git configuration, home and
        // app data directory, so no test can read or write the real ones.
        let sandbox = try tempDir("mac-apfs-tool-sandbox-")
        defer { try? FileManager.default.removeItem(at: sandbox) }
        let isolation = try isolated(sandbox)
        let native = Native(tool: tool, environment: isolation)
        let store = Store(native: native, defaults: defaults)
        await store.start()
        precondition(store.panel != nil)
        store.panel = nil
        let root = CommandLine.arguments[1]
        // The parent folder holds two repositories and their worktrees: each
        // repository is added once, worktrees never as repositories of their own.
        let lone = try tempDir("mac-apfs-tool-empty-")
        defer { try? FileManager.default.removeItem(at: lone) }
        await store.addFolders([root, lone.path])
        precondition(store.repos.count == 2 && store.repos.map(\.trees.count) == [3, 2])
        // The preferences of the test are a file under the temporary folder.
        defaults.synchronize()
        precondition(FileManager.default.fileExists(atPath: suite + ".plist"), "the test preferences are not in the temporary folder")
        precondition(store.folders == [canonicalPath(root), lone.path] && defaults.stringArray(forKey: "folders") == store.folders)
        precondition(store.repositories(in: canonicalPath(root)) == (2, 0) && store.findings[lone.path]?.empty == true)
        precondition(store.errors.isEmpty && store.needsAnalysis)
        // An unreadable child may hide a repository: the folder says so.
        let locked = lone.appendingPathComponent("locked")
        try FileManager.default.createDirectory(at: locked, withIntermediateDirectories: true)
        try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: locked.path)
        await store.addFolders([lone.path])
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: locked.path)
        precondition(store.repos.count == 2 && store.busy == nil
                     && store.findings[lone.path]?.skipped == true)
        // A worktree inside a folder already chosen adds nothing new.
        await store.addFolders([root + "/wt 1"])
        precondition(store.repos.count == 2 && store.errors.isEmpty)
        precondition(store.folders == [canonicalPath(root), lone.path])
        try render(Setup(store: store, wizard: true), "setup", NSSize(width: 560, height: 560))
        await store.changeHooks(store.repos[0], .install)
        precondition(store.repos[0].hooks == .installed)
        let restored = Store(native: native, defaults: defaults)
        restored.importRepositories([])
        await restored.start()
        precondition(restored.repos.count == 2 && restored.repos[0].trees.count == 3)
        // Launch shows what is known and measures nothing, hook markers or not:
        // that waits for the user.
        await restored.checkEvents()
        precondition(restored.lastScan.isEmpty && restored.repos.allSatisfy { !$0.measured } && restored.busy == nil,
                     "something was measured without being asked")
        precondition(restored.overview.map(\.folder) == [canonicalPath(root), lone.path]
                     && restored.overview[0].repos.count == 2 && !restored.overview[0].measured)
        try render(Dashboard(store: restored), "overview-start", NSSize(width: 1080, height: 710))
        await restored.scan()
        precondition(restored.repos[0].totals.potential > 0 && restored.lastScan.count == 2)
        precondition(restored.overview[0].measured && restored.overview[0].totals.size == restored.repos.map(\.totals.size).reduce(0, +))
        // Launch reads the global hook status first; nothing is installed here.
        precondition(restored.globalHook?.state == .missing && restored.globalError == nil)
        precondition(restored.repos.allSatisfy { $0.global == .off })
        // First sight of each repository records its worktrees without an offer.
        precondition(restored.offers.isEmpty)
        restored.autoloadSetup = false
        store.autoloadSetup = false
        try git(root + "/wt 1", ["checkout", "-q", "-b", "fix/login"], environment: isolation)
        // The hook signals after Git returns: wait (at most 5 s) for the marker.
        var seen = false
        for _ in 0..<100 where !seen {
            await restored.checkEvents()
            seen = restored.repos[0].trees.contains(where: { $0.branch == "fix/login" })
            if !seen { try await Task.sleep(nanoseconds: 50_000_000) }
        }
        precondition(seen, "the checkout event never refreshed the repository")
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
        precondition(restored.result?.detail.contains(tr("%lld files replaced", 1)) == true)
        try render(Dashboard(store: restored), "complete", NSSize(width: 980, height: 640))
        await restored.refresh(restored.repos)
        precondition(restored.result?.detail.contains(tr("%lld files replaced", 1)) == true)
        store.repos = restored.repos
        store.lastScan = restored.lastScan
        store.busy = tr("Deduplicating %@", "orbit-api")
        store.activeRepo = store.repos[1].id
        store.deduplicating = true
        store.progress = updates.last(where: { $0.replacing })
        try render(Dashboard(store: store), "progress", NSSize(width: 930, height: 590))
        store.busy = nil
        store.activeRepo = nil
        store.progress = nil
        store.deduplicating = false
        store.busy = tr("Analyzing %@ · Repository %lld of %lld", "atlas-web", 1, 2)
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
        precondition(restored.result?.detail.contains(tr("%lld files replaced", 0)) == true)
        restored.result = nil
        try render(Setup(store: restored, wizard: false), "hooks", NSSize(width: 560,height: 600))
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
        try await folderChecks(tool: tool, environment: isolation)
        try await copyChecks(tool: tool, environment: isolation)
        try await dependencyChecks(tool: tool, environment: isolation)
        try await globalChecks(tool: tool)
        try await discoveryChecks()
        try await adoptionChecks()
        try logicChecks(tool: tool)
        try globalRenders(tool: tool)
        try await languageChecks(tool: tool)
        print("mac-apfs-tool smoke test passed")
    }

    // MARK: Language

    @MainActor static func languageChecks(tool: URL) async throws {
        // The run really is in the language it was launched with.
        let requested = UserDefaults.standard.stringArray(forKey: "AppleLanguages")?.first
        precondition(requested == language, "asked for \(requested ?? "nothing"), running in \(language)")
        precondition(tr("Cancel") == expected(tr("Cancel"), english: "Cancel", portuguese: "Cancelar"))
        precondition(tr("%lld files replaced", 0) == expected(tr("%lld files replaced", 0), english: "No files replaced", portuguese: "Nenhum arquivo substituído"))
        precondition(tr("%lld files replaced", 1) == expected(tr("%lld files replaced", 1), english: "1 file replaced", portuguese: "1 arquivo substituído"))
        precondition(tr("%lld files replaced", 2) == expected(tr("%lld files replaced", 2), english: "2 files replaced", portuguese: "2 arquivos substituídos"))

        // Every language has a name of its own, finds its plural forms and shows
        // the number in them.
        let codes = LanguageChoice.available.map(\.code)
        precondition(codes.count > 1 && Set(codes).count == codes.count && codes.contains("en") && codes.contains("pt-BR"))
        precondition(Set(LanguageChoice.available.map(\.name)).count == codes.count)
        // The app's bundle lists each language twice, for its folder and for the
        // Info.plist entry. This binary has no Info.plist, so the list is doubled here.
        precondition(LanguageChoice.choices(codes + ["Base"] + codes).map(\.code) == codes)
        precondition(LanguageChoice.name(of: "en") == "English" && LanguageChoice.name(of: "pt-BR") == "Português (Brasil)")
        for code in codes {
            let bundle = Bundle(path: Bundle.main.path(forResource: code, ofType: "lproj")!)!
            let key = "%lld repositories"
            let format = bundle.localizedString(forKey: key, value: nil, table: nil)
            for count in [0, 1, 2, 3, 5, 6, 10, 11, 21, 100, 1_000_000] {
                let text = String(format: format, locale: Locale(identifier: code), count)
                precondition(!text.isEmpty && text != key && !text.contains("%"), "\(code), \(count): \(text)")
                if count > 2 { precondition(text.contains(where: \.isNumber), "\(code), \(count): \(text)") }
            }
        }

        // The setting lives in the domain it is given, never the real preferences;
        // the launch argument does not leak into it.
        let suite = suiteName("language")
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let setting = LanguageSetting(defaults: defaults, domain: suite)
        func stored() -> [String]? { defaults.persistentDomain(forName: suite)?["AppleLanguages"] as? [String] }
        precondition(setting.choice == .system && stored() == nil)
        setting.apply(.language("pt-BR"))
        precondition(stored() == ["pt-BR"] && setting.choice == .language("pt-BR"))
        setting.apply(.language("en"))
        precondition(stored() == ["en"] && setting.choice == .language("en"))
        setting.apply(.system)
        precondition(stored() == nil && setting.choice == .system)
        // System Settings writes the region too, and may write a language the app lacks.
        for (written, expected) in [("en-US", LanguageChoice.language("en")), ("pt-BR", .language("pt-BR")), ("pt-AO", .language("pt-PT")),
                                    ("zh-TW", .language("zh-Hant")), ("nn-NO", .language("nb")), ("es-MX", .language("es-419")), ("es-ES", .language("es")),
                                    ("xx-YY", .system)] {
            defaults.set([written], forKey: LanguageSetting.key)
            precondition(setting.choice == expected, written)
        }
        setting.apply(.system)

        // A choice other than the one the app launched with asks for a restart.
        let model = LanguageModel(setting: setting)
        precondition(model.choice == .system && !model.needsRestart)
        let sandbox = try tempDir("mac-apfs-tool-language-")
        defer { try? FileManager.default.removeItem(at: sandbox) }
        let store = Store(native: Native(tool: tool, environment: try isolated(sandbox)), defaults: defaults)
        try render(LanguageSettings(language: model, store: store), "settings", NSSize(width: 440, height: 130))
        model.choice = .language("pt-BR")
        precondition(model.needsRestart && stored() == ["pt-BR"])
        try render(LanguageSettings(language: model, store: store), "settings-restart", NSSize(width: 440, height: 190))
        // The same choice as a menu on the header of the app's own configuration.
        try render(Setup(store: store, wizard: false, language: model), "language-menu-restart", NSSize(width: 560, height: 660))
        try render(Setup(store: store, wizard: true, language: model), "language-menu-wizard", NSSize(width: 560, height: 620))
        model.choice = .system
        try render(Setup(store: store, wizard: false, language: model), "language-menu", NSSize(width: 560, height: 600))
        model.choice = .system
        precondition(!model.needsRestart && stored() == nil)
        // A launch already in English or Portuguese reads its own saved choice.
        setting.apply(.language("en"))
        precondition(LanguageModel(setting: setting).choice == .language("en") && !LanguageModel(setting: setting).needsRestart)
        // The relaunch opens a second instance before the running one quits.
        precondition(Relaunch.configuration.createsNewApplicationInstance)
        // A failed launch keeps the app, frees it and says why; a good one quits,
        // with the store still busy so nothing starts in between.
        var quits = 0
        var launched: NSWorkspace.OpenConfiguration?
        let failed = await Relaunch.now(store, launch: { _, configuration in
            launched = configuration
            precondition(store.busy == tr("Restarting…"))
            return "denied"
        }, quit: { quits += 1 })
        precondition(failed == tr("Couldn't restart: %@", "denied") && quits == 0 && store.busy == nil)
        precondition(launched?.createsNewApplicationInstance == true)
        let restarted = await Relaunch.now(store, launch: { _, _ in nil }, quit: { quits += 1 })
        precondition(restarted == nil)
        precondition(quits == 1 && store.busy == tr("Restarting…"))
        // Busy: no second launch.
        let again = await Relaunch.now(store, launch: { _, _ in preconditionFailure("launched while busy") },
                                       quit: { quits += 1 })
        precondition(again == nil && quits == 1)
        store.busy = nil

        // The CLI always learns the language the app resolved; a test may override it.
        let fake = sandbox.appendingPathComponent("echo-language")
        try script(fake, #"printf '{"state":"missing","reasons":["%s"]}\n' "$MAC_APFS_TOOL_LANG""#)
        let plain = try await Native(tool: fake).request(["x"], as: GlobalHook.self)
        precondition(plain.reasons == [language], "\(plain.reasons)")
        let isolation = try await Native(tool: fake, environment: try isolated(sandbox)).request(["x"], as: GlobalHook.self)
        precondition(isolation.reasons == [language], "\(isolation.reasons)")
        let pinned = try await Native(tool: fake, environment: ["MAC_APFS_TOOL_LANG": "pt-BR"]).request(["x"], as: GlobalHook.self)
        precondition(pinned.reasons == ["pt-BR"], "\(pinned.reasons)")
    }

    // MARK: Isolation helpers

    static func realPath(_ path: String) -> String {
        var buffer = [CChar](repeating: 0, count: Int(PATH_MAX) + 1)
        return realpath(path, &buffer) != nil ? String(cString: buffer) : path
    }

    // The preferences of every test: a suite named by a path is stored in that
    // file, so none of them reaches the Library. Removed when the run ends.
    static let preferences = URL(fileURLWithPath: NSTemporaryDirectory())
        .appendingPathComponent("mac-apfs-tool-preferences-" + UUID().uuidString)

    static func suiteName(_ kind: String) -> String {
        preferences.appendingPathComponent(kind + "-" + UUID().uuidString).path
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

    // The one way this test starts Git: every GIT_* variable the caller holds is
    // dropped (a GIT_DIR, GIT_CONFIG_COUNT or GIT_CONFIG_PARAMETERS could redirect
    // Git or load the user's hooks), then the isolation from `isolated(_:)` is
    // applied: HOME, XDG_CONFIG_HOME, GIT_CONFIG_GLOBAL, GIT_CONFIG_NOSYSTEM.
    static func gitEnvironment(_ isolation: [String: String]) -> [String: String] {
        for key in ["HOME", "XDG_CONFIG_HOME", "GIT_CONFIG_GLOBAL", "GIT_CONFIG_NOSYSTEM", "MAC_APFS_TOOL_DATA_DIR"] {
            precondition(isolation[key] != nil, "isolation without \(key)")
        }
        return ProcessInfo.processInfo.environment.filter { !$0.key.hasPrefix("GIT_") }
            .merging(isolation) { _, new in new }
    }

    @discardableResult
    static func git(_ directory: String, _ arguments: [String], environment isolation: [String: String]) throws -> Int32 {
        let process = Process()
        // The Git in PATH, the same one the tool runs.
        process.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        process.arguments = ["git", "-C", directory] + arguments
        process.environment = gitEnvironment(isolation)
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        precondition(process.terminationStatus == 0, "git \(arguments.joined(separator: " ")) failed")
        return process.terminationStatus
    }

    // A one-commit repository under `base`, created under the same isolation as
    // the CLI calls (`isolation` comes from `isolated(base)`).
    static func fixture(_ name: String, in base: URL, isolation: [String: String]) throws -> String {
        let path = base.appendingPathComponent(name).path
        try FileManager.default.createDirectory(atPath: path, withIntermediateDirectories: true)
        try git(path, ["init", "-q", "--template=", "-b", "main"], environment: isolation)
        try Data("sample".utf8).write(to: URL(fileURLWithPath: path + "/example"))
        try git(path, ["add", "example"], environment: isolation)
        try git(path, ["-c", "user.name=fixture", "-c", "user.email=fixture@localhost", "commit", "-qm", "test"],
                environment: isolation)
        return path
    }

    // MARK: Global hook against the real CLI, fully isolated

    @MainActor static func globalChecks(tool: URL) async throws {
        let base = try tempDir("mac-apfs-tool-global-")
        defer { try? FileManager.default.removeItem(at: base) }
        let environment = try isolated(base)
        let config = environment["GIT_CONFIG_GLOBAL"]!
        let suite = suiteName("global")
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        // The CLI answers in the language it is told. This run pins Portuguese for
        // the one assertion on CLI text, whatever language the app runs in.
        let cliEnvironment = environment.merging(["MAC_APFS_TOOL_LANG": "pt-BR"]) { _, new in new }
        let store = Store(native: Native(tool: tool, environment: cliEnvironment), defaults: defaults)
        store.autoloadSetup = false
        let alpha = try fixture("alpha", in: base, isolation: environment)
        let bravo = try fixture("bravo", in: base, isolation: environment)
        let charlie = try fixture("charlie", in: base, isolation: environment)
        let delta = try fixture("delta", in: base, isolation: environment)
        let echo = try fixture("echo", in: base, isolation: environment)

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
        precondition(store.hookActivity == tr("Global hook turned on"))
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
        precondition(store.globalHook?.state == .installed && store.hookActivity == tr("Global hook repaired"))
        let repaired = try Data(contentsOf: fragment)
        precondition(repaired == original && store.repos[0].global == .covered)

        // A repository added afterwards is tracked by add().
        await store.add([bravo])
        precondition(store.repos.count == 2 && store.errors.isEmpty)
        precondition(store.repos[1].global == .covered && FileManager.default.fileExists(atPath: store.repos[1].signal))

        try await trackingChecks(tool: tool, environment: environment, echo: echo)

        // Exclude removes the marker and the coverage; include restores both.
        await store.exclude(store.repos[0])
        precondition(store.repos[0].global == .excluded && store.errors.isEmpty)
        precondition(!FileManager.default.fileExists(atPath: store.repos[0].signal))
        precondition(store.hookActivity == tr("%@ · Global hook · %@", "alpha", tr("Excluded from the global hook")))
        await store.include(store.repos[0])
        precondition(store.repos[0].global == .covered && FileManager.default.fileExists(atPath: store.repos[0].signal))

        // A repository the hook sees but the app does not track is discovered,
        // from a checkout made by plain Git. Ignoring it hides it, even when the
        // hook queues it again; showing ignored repositories brings it back.
        // The hook runs detached, so its record appears shortly after Git returns:
        // reload the queue until it does (at most 5 s).
        func discoveries(_ expected: Int, visible: Bool) async -> Bool {
            for _ in 0..<100 {
                await store.loadDiscovered()
                if (visible ? store.visibleDiscoveries.count : store.discovered.count) == expected { return true }
                try? await Task.sleep(nanoseconds: 50_000_000)
            }
            return false
        }
        try git(charlie, ["checkout", "-q", "-b", "topic"], environment: environment)
        check(await discoveries(1, visible: true), "the hook never queued the checkout")
        let found = store.visibleDiscoveries
        precondition(found.count == 1 && found[0].root == charlie && found[0].common == charlie + "/.git", "\(found)")
        await store.ignore(found[0])
        precondition(store.ignored == [charlie + "/.git"] && store.discovered.isEmpty && store.discoveryError == nil)
        precondition(defaults.stringArray(forKey: "ignoredDiscoveries") == [charlie + "/.git"])
        try git(charlie, ["checkout", "-q", "-b", "topic-2"], environment: environment)
        check(await discoveries(1, visible: false), "the hook never queued the second checkout")
        precondition(store.discovered.count == 1 && store.visibleDiscoveries.isEmpty)
        await store.showIgnored()
        precondition(store.ignored.isEmpty && defaults.object(forKey: "ignoredDiscoveries") == nil)

        // A record whose folder now belongs to another repository adds nothing,
        // tracks nothing and leaves the queue, with a message.
        let stale = Discovery(root: charlie, common: delta + "/.git")
        await store.adopt(stale)
        precondition(!store.repos.contains { $0.path == charlie || $0.path == delta })
        precondition(store.errors[charlie] == nil && store.discoveryError == tr(
                        "%@ was not added and left the list: the repository in the folder changed since Git registered it.",
                        (charlie as NSString).lastPathComponent),
                     store.discoveryError ?? "no message")
        let probe = try await Native(tool: tool, environment: environment).run(["hooks", "status", delta])
        precondition(!FileManager.default.fileExists(atPath: probe.signal), "an unrelated repository was tracked")
        store.discoveryError = nil
        await store.loadDiscovered()
        await adoptCheck(store, charlie: charlie)

        // Forgetting untracks (marker gone) and remembers the repository as ignored.
        let marker = store.repos[1].signal, common = store.repos[1].common
        precondition(FileManager.default.fileExists(atPath: marker))
        await store.forget(bravo)?.value
        precondition(store.repos.count == 2 && !FileManager.default.fileExists(atPath: marker))
        precondition(store.ignored == [common] && store.visibleDiscoveries.isEmpty)

        // Alpha partly excluded: the app's exclusion, and one worktree that turns
        // the hook back on in its own configuration. It keeps its marker.
        let alphaTree = base.appendingPathComponent("alpha-tree").path
        let hookName = store.globalHook!.name!
        try git(alpha, ["worktree", "add", "-q", "-b", "side", alphaTree], environment: environment)
        try git(alpha, ["config", "extensions.worktreeConfig", "true"], environment: environment)
        try git(alphaTree, ["config", "--worktree", "hook.\(hookName).enabled", "true"], environment: environment)
        await store.exclude(store.repos[0])
        precondition(store.errors.isEmpty && store.repos[0].excludedByApp && store.repos[0].global == .partial,
                     "\(String(describing: store.repos[0].global)) \(store.errors)")

        // Remove leaves the repositories, and their coverage is read again.
        await store.removeGlobal()
        precondition(store.globalError == nil && store.errors.isEmpty && store.busy == nil)
        precondition(store.globalHook?.state == .missing && store.hookActivity == tr("Global hook removed"))
        precondition(store.repos.allSatisfy { $0.global == .off })
        precondition(!((try? String(contentsOfFile: config, encoding: .utf8))?.contains("mac-apfs-tool") ?? false))
        await store.loadGlobal()
        precondition(store.globalHook?.state == .missing)

        // Installing again reads the coverage before tracking: the partly
        // excluded repository gets its marker back although the coverage held
        // since the removal said off.
        try FileManager.default.removeItem(atPath: store.repos[0].signal)
        await store.installGlobal()
        precondition(store.globalError == nil && store.errors.isEmpty, "\(store.errors)")
        precondition(store.repos[0].global == .partial && FileManager.default.fileExists(atPath: store.repos[0].signal),
                     "the partly excluded repository was not tracked on install")
        // A hook file that is no longer the app's is kept on removal, and the app
        // says so instead of a plain success.
        try Data("[user]\n\tname = someone\n".utf8).write(to: URL(fileURLWithPath: store.globalHook!.fragment))
        await store.loadGlobal()
        await store.removeGlobal()
        // The include is gone; the foreign file at the fragment path is a
        // conflict the card lists, so no success is announced.
        precondition(store.globalHook?.state == .conflict && store.hookActivity == nil,
                     "\(String(describing: store.globalHook?.state)) \(store.hookActivity ?? "")")
        precondition(!((try? String(contentsOfFile: config, encoding: .utf8))?.contains(store.globalHook!.fragment) ?? false))
        // This note is the CLI's own wording, which follows MAC_APFS_TOOL_LANG and not
        // the app's language (see `cliEnvironment`): it is asserted in Portuguese.
        precondition(store.globalError?.contains("não é do app") == true, store.globalError ?? "no note")
        store.globalError = nil

        // A failed status is an error, not "missing".
        let broken = Store(native: Native(tool: base.appendingPathComponent("absent"), environment: environment),
                           defaults: defaults)
        await broken.loadGlobal()
        precondition(broken.globalHook == nil && broken.globalError != nil)
    }

    // The hook is already installed (by an earlier run or another window) when
    // these stores start: coverage must never show without the marker.
    @MainActor static func trackingChecks(tool: URL, environment: [String: String], echo: String) async throws {
        let suite = suiteName("tracking")
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let native = Native(tool: tool, environment: environment)
        func marker() async throws -> String { try await native.run(["hooks", "status", echo]).signal }

        // First run: the wizard's store knows the status before any folder is added.
        let wizard = Store(native: native, defaults: defaults)
        wizard.autoloadSetup = false
        await wizard.start()
        precondition(wizard.panel != nil && wizard.globalHook?.state == .installed, "the first run must read the status")
        wizard.panel = nil
        // add() on a store that never loaded the status reads it first, then tracks.
        let early = Store(native: native, defaults: defaults)
        early.autoloadSetup = false
        precondition(early.globalHook == nil)
        await early.add([echo])
        let signal = try await marker()
        precondition(early.errors.isEmpty && early.repos.count == 1 && early.repos[0].global == .covered)
        precondition(FileManager.default.fileExists(atPath: signal), "coverage without a marker")
        // Analyze measures a repository added on its own, with no folder chosen.
        precondition(early.folders.isEmpty && early.lastScan.isEmpty)
        await early.scan()
        precondition(early.lastScan.count == 1 && early.repos[0].measured && early.overview.map(\.folder) == [nil],
                     "Analyze did nothing without a folder")

        // A repository added before the status arrived is registered when it does.
        _ = try await native.run(["hooks", "untrack", echo])
        precondition(!FileManager.default.fileExists(atPath: signal))
        await early.loadGlobal()
        precondition(FileManager.default.fileExists(atPath: signal), "the status arrived but nothing was tracked")
        precondition(early.repos[0].global == .covered && early.errors.isEmpty && early.busy == nil)

        // An excluded repository stays without a marker.
        await early.exclude(early.repos[0])
        precondition(early.repos[0].excludedByApp && !FileManager.default.fileExists(atPath: signal))
        await early.loadGlobal()
        precondition(!FileManager.default.fileExists(atPath: signal), "reconcile re-tracked an excluded repository")
        await early.include(early.repos[0])
        precondition(!early.repos[0].excludedByApp && FileManager.default.fileExists(atPath: signal))

        // Forget untracks in the background; adding the same folder at once must
        // end tracked, not have the late untrack remove the new marker.
        let pending = early.forget(echo)
        precondition(early.repos.isEmpty)
        await early.add([echo])
        await pending?.value
        precondition(early.repos.count == 1 && early.errors.isEmpty)
        precondition(FileManager.default.fileExists(atPath: signal) && early.repos[0].global == .covered,
                     "a forgotten and re-added repository lost its marker")
        _ = try await native.run(["hooks", "untrack", echo])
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
        let suite = suiteName("logic")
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
        // The global hook shares new worktrees itself: a covered repository drops
        // its offer and counts every tree as seen.
        let hookSuite = suite + "-hook"
        let hookDefaults = UserDefaults(suiteName: hookSuite)!
        defer { hookDefaults.removePersistentDomain(forName: hookSuite) }
        let hooked = Store(native: Native(tool: tool), defaults: hookDefaults)
        hooked.reconcileWorktrees(try atlasTrees([main]))
        hooked.reconcileWorktrees(withExtra)
        precondition(hooked.offers.count == 1)
        hooked.reconcileWorktrees(try decoder.decode(Repo.self, from: Data(
            repoJSON("atlas-web", global: "covered", trees: [main, extra]).utf8)))
        precondition(hooked.offers.isEmpty, "a repository covered by the hook was offered")
        hooked.reconcileWorktrees(withExtra)
        precondition(hooked.offers.isEmpty)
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
        sessions.lastScan[latest.id] = Date()
        sessions.acceptOffer(sessions.offers[0])
        guard case .confirm(let repos)? = sessions.panel else { preconditionFailure("no confirmation") }
        precondition(repos.map(\.id) == [atlas.id])
        // Opening the confirmation does not spend the offer; cancelling it keeps it.
        precondition(sessions.offers.map(\.paths) == [[fourth]] && sessions.visibleOffers.count == 1)
        sessions.panel = nil
        precondition(sessions.offers.map(\.paths) == [[fourth]] && sessions.visibleOffers.count == 1)
        // Coverage by the global hook hides it at once, before any reconciliation.
        sessions.repos[0].global = .covered
        precondition(sessions.visibleOffers.isEmpty)
        sessions.acceptOffer(sessions.offers[0])
        precondition(sessions.panel == nil, "a covered repository opened a confirmation")
        // A failed scan (no measurements, no scan time) hides the offer without losing it.
        var failed = latest
        failed.trees = latest.trees.map { Tree(path: $0.path, branch: $0.branch, totals: nil) }
        sessions.repos = [failed]
        precondition(sessions.visibleOffers.isEmpty && sessions.offers.count == 1)
        sessions.repos = [latest]
        sessions.lastScan[latest.id] = nil
        precondition(sessions.visibleOffers.isEmpty)
        sessions.lastScan[latest.id] = Date()
        precondition(sessions.visibleOffers.count == 1)
        // A consolidation that ran settles it: the trees count as seen.
        sessions.reconcileWorktrees(latest, consolidated: true)
        precondition(sessions.offers.isEmpty)
        sessions.reconcileWorktrees(latest)
        precondition(sessions.offers.isEmpty)

        // A worktree that vanished and is created again at the same path is new again.
        let again = Store(native: Native(tool: tool), defaults: UserDefaults(suiteName: suite + "-again")!)
        defer { defaults.removePersistentDomain(forName: suite + "-again") }
        again.repos = [atlas]
        again.reconcileWorktrees(try atlasTrees([main, extra]))
        precondition(again.offers.isEmpty)
        again.reconcileWorktrees(try atlasTrees([main]))
        precondition(again.offers.isEmpty)
        again.reconcileWorktrees(try atlasTrees([main, extra]))
        precondition(again.offers.map(\.paths) == [[extra]], "the recreated path was not offered")
        // Dismissed, gone and back: offered once more.
        again.dismissOffer(again.offers[0])
        again.reconcileWorktrees(try atlasTrees([main]))
        again.reconcileWorktrees(try atlasTrees([main, extra]))
        precondition(again.offers.map(\.paths) == [[extra]], "a dismissed path that came back was not offered")

        // The same path with another directory behind it (deleted and created
        // again between two looks, so it never left the inventory) is new.
        let base = try tempDir("mac-apfs-tool-identity-")
        defer { try? FileManager.default.removeItem(at: base) }
        let manager = FileManager.default
        let home = base.appendingPathComponent("main").path, tree = base.appendingPathComponent("tree").path
        for path in [home, tree] { try manager.createDirectory(atPath: path, withIntermediateDirectories: true) }
        let identitySuite = suite + "-identity"
        let identityDefaults = UserDefaults(suiteName: identitySuite)!
        defer { identityDefaults.removePersistentDomain(forName: identitySuite) }
        let both = try atlasTrees([home, tree])
        let tracker = Store(native: Native(tool: tool), defaults: identityDefaults)
        tracker.repos = [atlas]
        tracker.reconcileWorktrees(both)
        tracker.reconcileWorktrees(both)
        precondition(tracker.offers.isEmpty, "the same directory was offered")
        let saved = identityDefaults.dictionary(forKey: "knownWorktrees")?[atlas.id] as? [[String: String]]
        precondition(saved?.count == 2 && saved?.allSatisfy { $0["device"] != nil && $0["node"] != nil } == true,
                     "identities were not saved: \(String(describing: saved))")
        try manager.removeItem(atPath: tree)
        try manager.createDirectory(atPath: tree, withIntermediateDirectories: true)
        tracker.reconcileWorktrees(both)
        precondition(tracker.offers.map(\.paths) == [[tree]], "a recreated directory at a known path was not offered")
        // Dismissing records the directory that is there now.
        tracker.dismissOffer(tracker.offers[0])
        tracker.reconcileWorktrees(both)
        precondition(tracker.offers.isEmpty)
        let reopened = Store(native: Native(tool: tool), defaults: identityDefaults)
        reopened.reconcileWorktrees(both)
        precondition(reopened.offers.isEmpty)
        // A directory replaced while its offer is on screen: Dispensar marks the
        // one the offer described, so the replacement is offered next time.
        try manager.removeItem(atPath: tree)
        try manager.createDirectory(atPath: tree, withIntermediateDirectories: true)
        tracker.reconcileWorktrees(both)
        precondition(tracker.offers.map(\.paths) == [[tree]])
        let shown = tracker.offers[0]
        try manager.removeItem(atPath: tree)
        try manager.createDirectory(atPath: tree, withIntermediateDirectories: true)
        tracker.dismissOffer(shown)
        precondition(tracker.offers.isEmpty)
        tracker.reconcileWorktrees(both)
        precondition(tracker.offers.map(\.paths) == [[tree]], "Dispensar marked the replacement as seen")

        // Preferences from before identities held plain paths: they stay known,
        // whatever is behind them, and are upgraded on the next save.
        let oldSuite = suite + "-paths"
        let oldDefaults = UserDefaults(suiteName: oldSuite)!
        defer { oldDefaults.removePersistentDomain(forName: oldSuite) }
        oldDefaults.set([atlas.id: [home, tree]], forKey: "knownWorktrees")
        let upgraded = Store(native: Native(tool: tool), defaults: oldDefaults)
        upgraded.repos = [atlas]
        upgraded.reconcileWorktrees(both)
        precondition(upgraded.offers.isEmpty, "a path from the old format was offered")
        let migrated = oldDefaults.dictionary(forKey: "knownWorktrees")?[atlas.id] as? [[String: String]]
        precondition(migrated?.count == 2 && migrated?.allSatisfy { $0["node"] != nil } == true, "the old format was not upgraded")
        try manager.removeItem(atPath: tree)
        try manager.createDirectory(atPath: tree, withIntermediateDirectories: true)
        upgraded.reconcileWorktrees(both)
        precondition(upgraded.offers.map(\.paths) == [[tree]], "the upgraded entry did not notice a recreated directory")
        // A path that left the inventory and came back is new, as before.
        let vanished = Store(native: Native(tool: tool), defaults: oldDefaults)
        vanished.reconcileWorktrees(try atlasTrees([home]))
        vanished.reconcileWorktrees(both)
        precondition(vanished.offers.map(\.paths) == [[tree]])
    }

    // Discovery reads against a fake CLI: an older list never overwrites a newer
    // clear, and a failed read, drop or clear is reported.
    @MainActor static func discoveryChecks() async throws {
        let dir = try tempDir("mac-apfs-tool-queue-")
        defer { try? FileManager.default.removeItem(at: dir) }
        let slow = dir.appendingPathComponent("slow"), broken = dir.appendingPathComponent("broken")
        let slowClear = dir.appendingPathComponent("slow-clear"), cleared = dir.appendingPathComponent("cleared")
        let locked = dir.appendingPathComponent("locked")
        let drops = dir.appendingPathComponent("drops.log")
        let tool = dir.appendingPathComponent("fake-tool")
        // `clear` with slow-clear present commits (creates `cleared`) only after a
        // second; `list` then reports an empty queue. `drop` logs what it got.
        try script(tool, """
        case "$3" in
        list)
            if [ -f '\(broken.path)' ]; then echo "error: queue unreadable" >&2; exit 1; fi
            if [ -f '\(slow.path)' ]; then sleep 1; fi
            if [ -f '\(cleared.path)' ]; then echo '{"discovered":[]}'; exit 0; fi
            echo '{"discovered":[{"root":"/projects/one","common":"/projects/one/.git","at":1}]}' ;;
        clear)
            if [ -f '\(slowClear.path)' ]; then sleep 1; touch '\(cleared.path)'; fi
            echo '{"discovered":[]}' ;;
        drop)
            echo "$@" >> '\(drops.path)'
            if [ -f '\(locked.path)' ]; then echo "error: queue is locked" >&2; exit 1; fi
            echo '{"discovered":[]}' ;;
        esac
        """)
        try Data().write(to: locked)
        let suite = suiteName("queue")
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = Store(native: Native(tool: tool), defaults: defaults)
        let one = Discovery(root: "/projects/one", common: "/projects/one/.git")
        store.discovered = [one]

        // A list that started before Limpar finishes after it and is dropped.
        try Data().write(to: slow)
        let older = Task { @MainActor in await store.loadDiscovered() }
        try await Task.sleep(nanoseconds: 300_000_000)
        await store.clearDiscovered()
        precondition(store.discovered.isEmpty && store.discoveryError == nil)
        await older.value
        precondition(store.discovered.isEmpty, "a stale list brought the cleared rows back")
        precondition(store.discoveryError == nil)
        try FileManager.default.removeItem(at: slow)
        await store.loadDiscovered()
        precondition(store.discovered == [one])

        // Failures are shown, and the rows stay as they were.
        try Data().write(to: broken)
        await store.loadDiscovered()
        precondition(store.discovered == [one])
        precondition(store.discoveryError == tr("Couldn't read the repositories found: %@", "error: queue unreadable"),
                     store.discoveryError ?? "no message")
        try FileManager.default.removeItem(at: broken)
        await store.loadDiscovered()
        precondition(store.discoveryError == nil)
        await store.ignore(one)   // the drop fails; the list is read again, the message stays
        precondition(store.discoveryError == tr("Couldn't remove %@ from the repositories found: %@", "one",
                                                 "error: queue is locked"),
                     store.discoveryError ?? "no message")
        precondition(store.discovered == [one] && store.visibleDiscoveries.isEmpty)
        let named = try String(contentsOf: drops, encoding: .utf8)
        precondition(named == "hooks discovered drop /projects/one/.git /projects/one\n",
                     "the drop must name the record's common directory and root")
        try FileManager.default.removeItem(at: locked)
        try FileManager.default.removeItem(at: drops)

        // Once the queue is free the drop goes through in a single call.
        store.discovered = [one]
        store.discoveryError = nil
        await store.ignore(one)
        precondition(store.discoveryError == nil && store.discovered.isEmpty)
        let once = try invocations(drops)
        precondition(once == 1)

        // A list issued while a clear is still running waits for it: it reads the
        // queue after the clear committed, so the cleared rows do not come back.
        try Data().write(to: slowClear)
        let clearing = Task { @MainActor in await store.clearDiscovered() }
        try await Task.sleep(nanoseconds: 300_000_000)
        let listing = Task { @MainActor in await store.loadDiscovered() }
        await listing.value
        precondition(FileManager.default.fileExists(atPath: cleared.path), "the list ran before the clear committed")
        precondition(store.discovered.isEmpty && store.discoveryError == nil, "the list brought the cleared rows back")
        await clearing.value
        precondition(store.discovered.isEmpty && store.discoveryError == nil)
    }

    // MARK: Adoption and tracking against a fake CLI

    // Which repositories get a marker follows their effective coverage, and an
    // adopted record is only spent when it is really spent.
    @MainActor static func adoptionChecks() async throws {
        let dir = try tempDir("mac-apfs-tool-adopt-")
        defer { try? FileManager.default.removeItem(at: dir) }
        let callsLog = dir.appendingPathComponent("calls.log"), count = dir.appendingPathComponent("count")
        let fail = dir.appendingPathComponent("fail")
        let tool = dir.appendingPathComponent("fake-tool")
        func file(_ name: String) -> URL { dir.appendingPathComponent(name) }
        // `repo inspect` answers with inspect.json (inspect2.json from the second
        // call on, when present), or fails; `hooks track` with track-<folder>.json.
        try script(tool, """
        echo "$@" >> '\(callsLog.path)'
        case "$1 $2" in
        "repo inspect")
            n=$(cat '\(count.path)' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '\(count.path)'
            if [ -f '\(fail.path)' ]; then echo "error: could not inspect" >&2; exit 1; fi
            if [ $n -ge 2 ] && [ -f '\(file("inspect2.json").path)' ]; then cat '\(file("inspect2.json").path)'; exit 0; fi
            cat '\(file("inspect.json").path)' ;;
        "hooks track") cat "\(dir.path)/track-$(basename "$3").json" ;;
        "hooks untrack") sleep 1; echo '{}' ;;
        "hooks global") cat '\(file("status.json").path)' ;;
        "hooks discovered") echo '{"discovered":[]}' ;;
        esac
        """)
        try hookJSON("installed").write(to: file("status.json"), atomically: true, encoding: .utf8)
        func calls() -> [String] {
            ((try? String(contentsOf: callsLog, encoding: .utf8)) ?? "").split(separator: "\n").map(String.init)
        }
        func reset() {
            for name in ["count", "fail", "inspect2.json", "calls.log"] { try? FileManager.default.removeItem(at: file(name)) }
        }
        let decoder = JSONDecoder.tool
        func installedStore(_ defaults: UserDefaults) throws -> Store {
            let store = Store(native: Native(tool: tool), defaults: defaults)
            store.autoloadSetup = false
            store.globalHook = try decoder.decode(GlobalHook.self, from: Data(hookJSON("installed").utf8))
            return store
        }
        let suite = suiteName("adopt")
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }

        // Marker by coverage, whatever the app's own exclusion says: only
        // excluded, user-disabled and off repositories stay without one. This
        // reaches reconcileTracking through the status.
        let kinds: [(name: String, global: String?, excluded: Bool?, tracked: Bool)] = [
            ("part", "partial", true, true),      // partly excluded: its other worktrees still need it
            ("cov", "covered", false, true),
            ("stale", "stale", nil, true),
            ("unk", "unknown", nil, true),
            ("none", nil, nil, true),
            ("excl", "excluded", true, false),
            ("dis", "user-disabled", false, false),
            ("off", "off", false, false),
            ("marked", "covered", false, false), // has its marker already
        ]
        let reconciled = try installedStore(defaults)
        reconciled.globalHook = nil
        reconciled.repos = try kinds.map { kind in
            let signal = file(kind.name + ".signal")
            if kind.name == "marked" { try Data().write(to: signal) }
            try repoJSON(kind.name, signal: signal.path, global: kind.global, excluded: kind.excluded)
                .write(to: file("track-\(kind.name).json"), atomically: true, encoding: .utf8)
            return try decoder.decode(Repo.self, from: Data(
                repoJSON(kind.name, signal: signal.path, global: kind.global, excluded: kind.excluded).utf8))
        }
        reset()
        await reconciled.loadGlobal()
        let tracked = Set(calls().filter { $0.hasPrefix("hooks track ") }.map { String($0.dropFirst("hooks track ".count)) })
        precondition(tracked == Set(kinds.filter(\.tracked).map { "/projects/" + $0.name }),
                     "tracked \(tracked.sorted())")
        precondition(reconciled.errors.isEmpty && reconciled.busy == nil)

        // The same decision when a folder is added (add() inspects it first).
        func adding(_ global: String?, excluded: Bool?) async throws -> (store: Store, tracks: Bool) {
            reset()
            try repoJSON("added", signal: file("added.signal").path, global: global, excluded: excluded)
                .write(to: file("inspect.json"), atomically: true, encoding: .utf8)
            try repoJSON("added", signal: file("added.signal").path, global: "covered", excluded: excluded)
                .write(to: file("track-added.json"), atomically: true, encoding: .utf8)
            let store = try installedStore(defaults)
            let results = await store.add(["/projects/added"])
            precondition(results == [.added] && store.repos.count == 1, "\(results)")
            return (store, calls().contains("hooks track /projects/added"))
        }
        func expect(_ global: String, excluded: Bool?, tracks: Bool) async throws {
            let outcome = try await adding(global, excluded: excluded)
            precondition(outcome.tracks == tracks, "\(global) excluded=\(String(describing: excluded)) tracked=\(outcome.tracks)")
            if tracks { precondition(outcome.store.repos[0].global == .covered) }
        }
        try await expect("partial", excluded: true, tracks: true)   // partly excluded still needs its marker
        try await expect("covered", excluded: false, tracks: true)
        try await expect("excluded", excluded: true, tracks: false)
        try await expect("user-disabled", excluded: false, tracks: false)
        try await expect("off", excluded: nil, tracks: false)

        // Adopting a record whose folder changed while a forget was untracking it:
        // the answer after the wait is the one that is checked. Nothing is
        // tracked, the exact record (common directory and root) is dropped.
        let item = Discovery(root: "/projects/x", common: "/projects/x/.git")
        reset()
        try repoJSON("x", global: "covered").write(to: file("inspect.json"), atomically: true, encoding: .utf8)
        try repoJSON("y", global: "covered", trees: ["/projects/x"]).write(to: file("inspect2.json"), atomically: true, encoding: .utf8)
        try repoJSON("x", global: "covered").write(to: file("track-x.json"), atomically: true, encoding: .utf8)
        let forgetting = try installedStore(defaults)
        forgetting.repos = [try decoder.decode(Repo.self, from: Data(repoJSON("x", global: "covered").utf8))]
        forgetting.discovered = [item]
        let untracking = forgetting.forget("/projects/x")
        precondition(untracking != nil && forgetting.repos.isEmpty)
        await forgetting.adopt(item)
        await untracking?.value
        precondition(forgetting.repos.isEmpty, "the changed folder was added")
        precondition(!calls().contains { $0.hasPrefix("hooks track") }, "an unrelated repository was tracked")
        precondition(calls().contains("hooks discovered drop /projects/x/.git /projects/x"), "\(calls())")
        precondition(forgetting.discoveryError == tr(
            "%@ was not added and left the list: the repository in the folder changed since Git registered it.",
            (item.root as NSString).lastPathComponent))
        precondition(forgetting.errors[item.root] == nil)

        // The folder cannot be inspected and no longer exists: the record is spent.
        reset()
        try Data().write(to: fail)
        let gone = Discovery(root: dir.path + "/vanished", common: dir.path + "/vanished/.git")
        let missing = try installedStore(defaults)
        missing.discovered = [gone]
        await missing.adopt(gone)
        precondition(calls().contains("hooks discovered drop \(gone.common) \(gone.root)"), "\(calls())")
        precondition(missing.discoveryError == tr("%@ was not added and left the list: the folder is not available.", "vanished")
                     && missing.repos.isEmpty)

        // The folder exists but could not be inspected this time: keep the record
        // and show the error (nothing is dropped).
        reset()
        try Data().write(to: fail)
        let there = Discovery(root: dir.path, common: dir.path + "/.git")
        let kept = try installedStore(defaults)
        kept.discovered = [there]
        await kept.adopt(there)
        precondition(!calls().contains { $0.hasPrefix("hooks discovered") }, "the record was dropped: \(calls())")
        precondition(kept.discovered == [there] && kept.repos.isEmpty && kept.errors[there.root] == nil)
        precondition(kept.discoveryError == tr("%@ was not added: %@", (dir.path as NSString).lastPathComponent,
                                               "error: could not inspect"),
                     kept.discoveryError ?? "no message")
    }

    // MARK: Renders

    @MainActor static func renderStore(tool: URL, defaults: UserDefaults, global: [String], hook: String?,
                                       excluded: [Int] = [], error: String? = nil) throws -> Store {
        let decoder = JSONDecoder.tool
        let names = ["atlas-web", "orbit-api", "lumen-docs", "tide-kit", "ember-cli"]
        let store = Store(native: Native(tool: tool), defaults: defaults)
        store.autoloadSetup = false
        store.repos = try zip(names, global).enumerated().map { index, pair in
            // Only the repositories listed in `excluded` carry `excluded_by_app`.
            try decoder.decode(Repo.self, from: Data(repoJSON(
                pair.0, global: pair.1, excluded: excluded.isEmpty ? nil : excluded.contains(index)).utf8))
        }
        store.lastScan = Dictionary(uniqueKeysWithValues: store.repos.map { ($0.id, Date(timeIntervalSince1970: 1_700_000_000)) })
        store.globalHook = try hook.map { try decoder.decode(GlobalHook.self, from: Data($0.utf8)) }
        store.globalError = error
        return store
    }

    @MainActor static func globalRenders(tool: URL) throws {
        let suite = suiteName("render")
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        // The sheet is about 590 pt tall with its default list; the `-full` renders
        // give the list more room so every row can be inspected.
        let size = NSSize(width: 560, height: 600)

        // The folders, in every state a row can have. The wizard starts with none.
        let empty = try renderStore(tool: tool, defaults: defaults, global: [], hook: hookJSON("missing"))
        try render(Setup(store: empty, wizard: true), "folders-empty", NSSize(width: 560, height: 560))
        defaults.set(["/projects", "/projects-old", "/Volumes/archive", "/empty", "/new"], forKey: "folders")
        defaults.set(["/projects/tide-kit/.git"], forKey: "ignoredDiscoveries")
        let chosen = try renderStore(tool: tool, defaults: defaults, global: ["covered", "covered"], hook: hookJSON("installed"))
        chosen.findings = [
            "/projects": .init(repositories: ["atlas-web", "orbit-api", "tide-kit"].map { ("/projects/\($0)", "/projects/\($0)/.git") },
                               copies: [["/a", "/b"]], dependencies: [["/a", "/b"], ["/c", "/d"]]),
            "/projects-old": .init(copies: [["/a", "/b"]], skipped: true),
            "/Volumes/archive": .init(error: "error: No such file or directory"),
            "/empty": .init(),
        ]
        precondition(chosen.repositories(in: "/projects") == (2, 1))
        try render(Setup(store: chosen, wizard: false), "folders", size)
        try render(Setup(store: chosen, wizard: false, listHeight: 1040), "folders-full", NSSize(width: 560, height: 262 + 1040))
        try render(Setup(store: chosen, wizard: true), "folders-wizard", NSSize(width: 560, height: 560))
        defaults.removeObject(forKey: "ignoredDiscoveries")
        defaults.set(["/projects"], forKey: "folders")

        // Wizard, step 2: the global hook is not installed yet.
        let wizard = try renderStore(tool: tool, defaults: defaults, global: ["off", "off"], hook: hookJSON("missing"))
        try render(Setup(store: wizard, wizard: true, second: true), "global-wizard", size)
        try render(Setup(store: wizard, wizard: true, second: true, listHeight: 330), "global-wizard-full",
                   NSSize(width: 560, height: 592))

        // Settings: installed, every coverage label, two discoveries, one ignored.
        defaults.set(["/projects/old-one/.git"], forKey: "ignoredDiscoveries")
        // The fifth repository is partly covered and excluded by the app: it must
        // offer Incluir, while the third (partial, not excluded) offers Excluir.
        let installed = try renderStore(tool: tool, defaults: defaults,
                                        global: ["covered", "excluded", "partial", "user-disabled", "partial"],
                                        hook: hookJSON("installed"), excluded: [1, 4])
        installed.discovered = [
            Discovery(root: "/projects/scratch-pad", common: "/projects/scratch-pad/.git"),
            Discovery(root: "/projects/deep/nested/folders/for/a/very/long/repository/path/to/check/truncation/in-the-middle",
                      common: "/projects/deep/.git"),
        ]
        installed.hookActivity = tr("%2$@ · %1$lld repositories failed", 2, tr("Global hook turned on"))
        installed.discoveryError = tr("Couldn't read the repositories found: %@", "error: queue unreadable")
        precondition(installed.repos.map(\.coverageButton) == [.exclude, .include, .exclude, nil, .include])
        try render(Setup(store: installed, wizard: false), "global-installed", size)
        try render(Setup(store: installed, wizard: false, listHeight: 1560), "global-installed-full",
                   NSSize(width: 560, height: 262 + 1560))
        installed.discoveryError = nil
        installed.repos[0].global = .off
        installed.repos[1].global = nil
        installed.repos[2].global = .unknown
        installed.hookActivity = nil
        try render(Setup(store: installed, wizard: false, listHeight: 1560), "global-installed-other",
                   NSSize(width: 560, height: 262 + 1560))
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

        // Disabled in the user's configuration: the card names the key from the status.
        let disabled = try renderStore(tool: tool, defaults: defaults, global: ["covered", "covered"],
                                       hook: hookJSON("disabled", target: "/projects/demo/.gitconfig"))
        try render(Setup(store: disabled, wizard: false), "global-disabled", size)

        let failed = try renderStore(tool: tool, defaults: defaults, global: ["off", "off"], hook: nil,
                                     error: tr("The process ended without a report (code %lld).", 1))
        try render(Setup(store: failed, wizard: false), "global-error", size)

        // Dashboard: a new worktree with duplicates to share, where the hook is off.
        let decoder = JSONDecoder.tool
        let offered = try renderStore(tool: tool, defaults: defaults, global: ["off", "off", "partial", "excluded"],
                                      hook: hookJSON("installed"))
        offered.repos[0] = try decoder.decode(Repo.self, from: Data(repoJSON(
            "atlas-web", global: "off", trees: ["/projects/atlas-web", "/projects/atlas-web-hotfix"]).utf8))
        offered.lastScan[offered.repos[0].id] = Date(timeIntervalSince1970: 1_700_000_000)
        offered.offers = [WorktreeOffer(repo: offered.repos[0].id, paths: ["/projects/atlas-web-hotfix"])]
        try render(Dashboard(store: offered), "global-offer", NSSize(width: 1080, height: 710))    }

    static func copiesJSON(_ trees: [(path: String, shared: Int, potential: Int)], replaced: Int = 0, omitted: Int = 0) -> String {
        let list = trees.map {
            "{\"path\":\"\($0.path)\",\"totals\":{\"size\":940000000,\"shared\":\($0.shared),\"potential\":\($0.potential),\"files\":62000}}"
        }.joined(separator: ",")
        return "{\"scope\":\"s1\",\"trees\":[\(list)],\"replaced\":\(replaced),\"omitted\":\(omitted)}"
    }

    // The one list of folders: what a search brings in, what leaves with a folder,
    // what is ignored, and the lists of earlier versions.
    @MainActor static func folderChecks(tool: URL, environment: [String: String]) async throws {
        let dir = try tempDir("mac-apfs-tool-folders-")
        defer { try? FileManager.default.removeItem(at: dir) }
        var suites: [String] = []
        defer { suites.forEach { UserDefaults.standard.removePersistentDomain(forName: $0) } }
        func preferences() -> UserDefaults {
            suites.append(suiteName("folders"))
            return UserDefaults(suiteName: suites.last!)!
        }
        func repository(_ path: String) throws -> String {
            let root = dir.appendingPathComponent(path).path
            try FileManager.default.createDirectory(atPath: root, withIntermediateDirectories: true)
            try git(root, ["init", "-q"], environment: environment)
            try Data(path.utf8).write(to: URL(fileURLWithPath: root + "/file"))
            try git(root, ["add", "."], environment: environment)
            try git(root, ["-c", "user.name=fixture", "-c", "user.email=fixture@localhost", "commit", "-qm", "test"],
                    environment: environment)
            return root
        }
        let native = Native(tool: tool, environment: environment)
        let work = dir.appendingPathComponent("work").path, other = dir.appendingPathComponent("other").path
        let one = try repository("work/one"), two = try repository("work/two"), three = try repository("other/three")
        // A worktree of a repository in another folder.
        try git(three, ["worktree", "add", "-q", other + "/../trees/three-fix"], environment: environment)
        let trees = dir.appendingPathComponent("trees").path

        let defaults = preferences()
        let store = Store(native: native, defaults: defaults)
        store.autoloadSetup = false
        await store.addFolders([work, trees])
        precondition(store.repos.map(\.path).sorted() == [three, one, two].sorted() && store.errors.isEmpty)
        // Closing the screen measures nothing: what is new waits to be asked for.
        await store.checkEvents()
        precondition(store.lastScan.isEmpty && store.needsAnalysis && store.copiesChecked == nil)
        await store.analyze()
        precondition(store.lastScan.count == 3 && !store.needsAnalysis && store.copiesChecked != nil)

        // Ignored: the next searches leave it out, also after a restart, until
        // its folder is added again.
        await store.forget(one)?.value
        await store.search(store.folders)
        precondition(store.repos.count == 2 && store.repositories(in: work) == (1, 1))
        let restarted = Store(native: native, defaults: defaults)
        await restarted.start()
        precondition(restarted.panel == nil && restarted.repos.count == 2)
        // The numbers of the last analysis come back, with nothing measured again.
        precondition(restarted.lastScan == store.lastScan && restarted.repos.allSatisfy(\.measured), "the last analysis was not kept")
        precondition(restarted.repos.map(\.totals.size).sorted() == store.repos.map(\.totals.size).sorted()
                     && restarted.copiesChecked == store.copiesChecked && restarted.analyzedSince != nil)
        await store.addFolders([work])
        precondition(store.repos.count == 3 && store.ignored.isEmpty && store.folders == [work, trees])
        // Also one whose main folder is elsewhere.
        await store.forget(three)?.value
        await store.addFolders([trees])
        precondition(store.repos.contains { $0.path == three } && store.ignored.isEmpty)

        // Cloned into, and deleted from, a folder: the next launch knows.
        let four = try repository("work/four")
        try FileManager.default.removeItem(atPath: two)
        let next = Store(native: native, defaults: defaults)
        await next.start()
        // The launch shows what it knew, without the one that is gone.
        precondition(next.repos.map(\.path).sorted() == [three, one].sorted() && next.errors.isEmpty, "\(next.errors)")
        await next.scan()
        precondition(next.repos.map(\.path).sorted() == [three, four, one].sorted() && next.errors.isEmpty, "\(next.errors)")
        precondition(next.lastScan.count == 3)

        // A folder leaves with what came only from it, and nothing is ignored.
        await next.addFolders([other])
        next.removeFolder(trees)
        precondition(next.repos.contains { $0.path == three }, "found in another folder too")
        // The main folder leaves while another folder still holds a worktree.
        await next.addFolders([trees])
        next.removeFolder(other)
        precondition(next.repos.contains { $0.path == three }, "its worktree is in another folder")
        precondition(defaults.stringArray(forKey: "repositories")?.contains(three) == true)
        // A folder that can't be read keeps what it held, and still takes it away.
        try FileManager.default.moveItem(atPath: trees, toPath: trees + "-away")
        await next.search([trees])
        precondition(next.repos.contains { $0.path == three } && next.findings[trees]?.error != nil)
        try FileManager.default.moveItem(atPath: trees + "-away", toPath: trees)
        next.removeFolder(trees)
        precondition(!next.repos.contains { $0.path == three })
        await next.addFolders([other])
        // Repositories inside an unreadable folder are not gone.
        try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: work)
        await next.search([work])
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: work)
        precondition(next.repos.count == 3, "\(next.repos.map(\.path))")
        let deep = try repository("work/group/deep")
        await next.search([work])
        precondition(next.repos.count == 4)
        try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: work + "/group")
        await next.search([work])
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: work + "/group")
        precondition(next.repos.contains { $0.path == deep } && next.findings[work]?.skipped == true)
        // One that stopped being a repository is.
        try FileManager.default.removeItem(atPath: deep + "/.git")
        await next.search([work])
        precondition(!next.repos.contains { $0.path == deep })
        // A canceled search brings nothing ignored back.
        await next.forget(one)?.value
        let canceled = Task { @MainActor in await next.addFolders([work]) }
        // The search may be over within one poll: stop it at its first step.
        for _ in 0..<1000 where !next.canCancel { await Task.yield() }
        precondition(next.canCancel, "the search never started")
        next.cancelRefresh()
        await canceled.value
        precondition(next.lastActivityCancelled && next.ignored == [one + "/.git"])
        await next.addFolders([work])
        precondition(next.ignored.isEmpty && next.repos.count == 3)
        next.removeFolder(work)
        precondition(next.repos.map(\.path) == [three] && next.folders == [other] && next.ignored.isEmpty)
        precondition(defaults.stringArray(forKey: "repositories") == [three] && FileManager.default.fileExists(atPath: four))
        next.removeFolder(other)
        precondition(next.repos.isEmpty && defaults.stringArray(forKey: "folders") == [])
        // One repository chosen first is not listed apart from its parent.
        await next.addFolders([one])
        precondition(next.folders == [one] && next.repos.count == 1)
        await next.addFolders([work])
        precondition(next.folders == [work] && next.repos.count == 2)
        // A folder that is gone says so and drops nothing found in it.
        try FileManager.default.moveItem(atPath: work, toPath: work + "-away")
        await next.search(next.folders)
        precondition(next.findings[work]?.error != nil && next.repos.count == 2)
        try FileManager.default.moveItem(atPath: work + "-away", toPath: work)

        // Earlier versions kept two lists. What was ignored inside a chosen
        // folder comes back; automatic sharing is asked for again when it would
        // reach folders it was not accepted for.
        let old = preferences()
        old.set([work], forKey: "copyFolders")
        old.set([one, three], forKey: "repositories")
        old.set([one + "/.git", "/elsewhere/.git"], forKey: "ignoredDiscoveries")
        old.set(true, forKey: "autoShareDependencies")
        let migrated = Store(native: native, defaults: old)
        precondition(migrated.folders == [work, three] && old.stringArray(forKey: "folders") == migrated.folders)
        precondition(migrated.ignored == ["/elsewhere/.git"] && !migrated.autoShare && old.object(forKey: "copyFolders") == nil)
        // One the search would skip keeps its own place.
        let hidden = preferences()
        hidden.set([work], forKey: "copyFolders")
        hidden.set([one, work + "/.trees/five"], forKey: "repositories")
        precondition(Store(native: native, defaults: hidden).folders == [work, work + "/.trees/five"])
        let same = preferences()
        same.set([work], forKey: "copyFolders")
        same.set(true, forKey: "autoShareDependencies")
        let kept = Store(native: native, defaults: same)
        precondition(kept.folders == [work] && kept.autoShare)
        kept.setAutoShare(false)
        // An emptied list stays empty.
        kept.removeFolder(work)
        precondition(Store(native: native, defaults: same).folders.isEmpty)

        // The kept numbers describe exactly what was measured: a repository
        // whose worktrees changed while the app was closed waits to be analyzed.
        let late = dir.appendingPathComponent("late").path, linked = dir.appendingPathComponent("linked").path
        let five = try repository("late/five"), six = try repository("late/six"), seven = try repository("apart/seven")
        try git(seven, ["worktree", "add", "-q", "--detach", linked + "/seven-fix"], environment: environment)
        let latest = preferences()
        let before = Store(native: native, defaults: latest)
        before.autoloadSetup = false
        await before.addFolders([late, linked])
        await before.scan()
        precondition(before.repos.count == 3 && before.lastScan.count == 3 && before.errors.isEmpty)
        try git(five, ["worktree", "add", "-q", "--detach", dir.path + "/apart/five-fix"], environment: environment)
        let changed = Store(native: native, defaults: latest)
        changed.autoloadSetup = false
        await changed.start()
        precondition(changed.repos.count == 3 && Set(changed.repos.filter(\.measured).map(\.path)) == [six, seven],
                     "numbers measured with other worktrees were shown")
        precondition(changed.repos.first { $0.path == five }?.trees.count == 2 && changed.findings.isEmpty)
        // Before any search, a repository tied to a folder only by a linked
        // worktree still leaves with that folder, and its numbers with it.
        changed.removeFolder(linked)
        precondition(changed.repos.map(\.path).sorted() == [five, six].sorted() && changed.folders == [late])
        let without = Store(native: native, defaults: latest)
        without.autoloadSetup = false
        await without.start()
        precondition(without.repos.map(\.path).sorted() == [five, six].sorted() && without.lastScan.count == 1)
        // The guide's last step also looks in a folder whose search never ended.
        precondition(without.findings.isEmpty)
        await without.analyzeFound()
        precondition(without.findings[late] != nil && without.lastScan.count == 2 && without.repos.allSatisfy(\.measured))
    }

    // Copies outside Git: the search over several folders, what it keeps when it
    // is cancelled or fails, and the consolidation. A fake CLI answers first, then
    // the real one runs on disposable folders.
    @MainActor static func copyChecks(tool: URL, environment: [String: String]) async throws {
        let dir = try tempDir("mac-apfs-tool-copies-")
        defer { try? FileManager.default.removeItem(at: dir) }
        let suite = suiteName("copies")
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let log = dir.appendingPathComponent("log"), fake = dir.appendingPathComponent("fake")
        let trees = [(path: "/projects/shop", shared: 0, potential: 0),
                     (path: "/projects/tickets/SHOP-101", shared: 0, potential: 780_000_000),
                     (path: "/projects/tickets/SHOP-102", shared: 0, potential: 760_000_000)]
        let done = trees.map { (path: $0.path, shared: $0.potential, potential: 0) }
        func file(_ name: String, _ text: String) throws {
            try text.write(to: dir.appendingPathComponent(name), atomically: true, encoding: .utf8)
        }
        func groups(_ list: [[String]], skipped: Int = 0) -> String {
            "{\"groups\":[" + list.map { "{\"roots\":[" + $0.map { "\"\($0)\"" }.joined(separator: ",") + "]}" }
                .joined(separator: ",") + "],\"skipped\":\(skipped)}"
        }
        try file("find-/projects".replacingOccurrences(of: "/", with: "_"),
                 groups([["/projects/icons-a", "/projects/icons-b"], ["/projects/broken-a", "/projects/broken-b"], trees.map(\.path)]))
        // An overlapping folder reports part of the same group again.
        try file("find-/projects/tickets".replacingOccurrences(of: "/", with: "_"),
                 groups([[trees[1].path, trees[2].path]], skipped: 2))
        try file("shop", copiesJSON(trees, omitted: 1))
        try file("icons", copiesJSON([("/projects/icons-a", 0, 0), ("/projects/icons-b", 0, 0)]))
        // Dependencies found only inside the copies of one project are left to its
        // group; with others outside it, one of the copies stands for them all.
        func deps(_ kind: String, _ projects: [String]) -> String {
            "{\"kind\":\"\(kind)\",\"roots\":[" + projects.map { "{\"path\":\"\($0)/\(kind)\",\"changed\":1}" }.joined(separator: ",") + "]}"
        }
        try file("deps", "{\"groups\":[" + deps("vendor", ["/projects/shop", "/projects/tickets/SHOP-101", "/projects/api"]) + ","
                 + deps("node_modules", ["/projects/shop", "/projects/tickets/SHOP-101"]) + "],\"skipped\":0}")
        try file("partial", copiesJSON([("/projects/partial-a", 0, 0), ("/projects/partial-b", 0, 0)], omitted: 3))
        try file("find-/partial".replacingOccurrences(of: "/", with: "_"),
                 groups([["/projects/partial-a", "/projects/partial-b"]]))
        try file("find-/empty".replacingOccurrences(of: "/", with: "_"), groups([]))
        try file("deduped", copiesJSON(done, replaced: 5))
        try file("repo", repoJSON("atlas-web", trees: ["/projects/atlas-web", "/projects/shop"], potential: 1))
        try script(fake, """
        cd '\(dir.path)'
        echo "$@" >> log
        case "$1 $2 $3" in
        "repo find "*) echo '{"repositories":[],"skipped":0}' ;;
        "copies find "*) cat "find-$(echo "$3" | tr / _)" ;;
        "copies deps "*) cat deps ;;
        "copies scan /projects/shop") test -e hang && { echo ready > hanging; exec sleep 60; }; cat shop ;;
        "copies scan /projects/icons-a"|"copies scan /projects/shop/vendor") cat icons ;;
        "copies scan /projects/partial-a") cat partial ;;
        "repo scan /projects/atlas-web") cat repo ;;
        "copies dedup --offline") test -e fail && { echo "error: stopped" >&2; exit 1; }; cat deduped ;;
        *) echo "error: unreadable copy" >&2; exit 1 ;;
        esac
        """)
        let store = Store(native: Native(tool: fake), defaults: defaults)
        try render(Dashboard(store: store), "copies-empty", NSSize(width: 980, height: 720))
        await store.scan()
        precondition(store.copiesChecked == nil && !FileManager.default.fileExists(atPath: log.path))
        await store.addFolders(["/projects", "/projects/tickets", "/projects"])
        precondition(store.copies.isEmpty && store.findings["/projects"]?.copies.count == 3)
        await store.scan()
        precondition(store.folders == ["/projects", "/projects/tickets"])
        precondition(defaults.stringArray(forKey: "folders") == store.folders)
        // One group: the overlapping one is not repeated, the one without equal
        // files is left out and the unreadable one is an error.
        precondition(store.copies.map(\.roots) == [trees.map(\.path)] && store.copies[0].totals.potential == 1_540_000_000)
        precondition(store.copyErrors["/projects/broken-a"]?.contains("unreadable copy") == true)
        precondition(store.copyErrors["/projects/tickets"] == tr("Some items in this folder couldn't be read, so something may be missing."))
        precondition(store.copyErrors.count == 2 && store.errors.isEmpty && store.busy == nil && store.copiesChecked != nil)
        let requests = try String(contentsOf: log, encoding: .utf8)
        precondition(requests.contains("copies scan /projects/shop/vendor /projects/api/vendor\n") && !requests.contains("node_modules"))
        try render(Dashboard(store: store), "copies-errors", NSSize(width: 980, height: 860))
        store.copyErrors = [:]
        store.repos = [try JSONDecoder.tool.decode(Repo.self, from: Data(repoJSON("atlas-web").utf8))]
        store.lastScan = [store.repos[0].id: Date()]
        try render(Dashboard(store: store), "copies", NSSize(width: 1080, height: 980))
        // Each folder holds what is inside it, the inner one first; a group that
        // spans both belongs to the outer one. Everything counts once.
        var overview = store.overview
        precondition(overview.map(\.folder) == ["/projects", "/projects/tickets"])
        precondition(overview[0].repos.count == 1 && overview[0].copies.count == 1 && overview[0].measured)
        precondition(overview[1].repos.isEmpty && overview[1].copies.isEmpty && !overview[1].measured)
        precondition(overview[0].totals.size == 482_000_000 + 3 * 940_000_000
                     && overview[0].totals.potential == 156_000_000 + 1_540_000_000)
        // A copy inside a worktree is already in the repository's numbers.
        store.repos = [try JSONDecoder.tool.decode(Repo.self, from: Data(repoJSON("atlas-web", trees: ["/projects/atlas-web", "/projects/shop"]).utf8))]
        overview = store.overview
        precondition(overview[0].totals.size == 2 * 482_000_000 + 2 * 940_000_000
                     && overview[0].totals.potential == 2 * 156_000_000 + 1_540_000_000)
        // Two repositories with one copy each: what the second could share
        // with the first is in neither repository's numbers, so it is added.
        store.repos = [try JSONDecoder.tool.decode(Repo.self, from: Data(repoJSON("atlas-web", trees: ["/projects/atlas-web", "/projects/shop"]).utf8)),
                       try JSONDecoder.tool.decode(Repo.self, from: Data(repoJSON("orbit-api", trees: ["/projects/orbit-api", "/projects/tickets/SHOP-101"]).utf8))]
        store.lastScan = [store.repos[0].id: Date(), store.repos[1].id: Date()]
        overview = store.overview
        precondition(overview[0].totals.size == 4 * 482_000_000 + 940_000_000
                     && overview[0].totals.potential == 4 * 156_000_000 + 1_540_000_000)
        // Under one repository only the copy outside it adds.
        store.repos = [try JSONDecoder.tool.decode(Repo.self, from: Data(repoJSON("atlas-web", trees: ["/projects/atlas-web", "/projects/shop", "/projects/tickets/SHOP-101"]).utf8))]
        overview = store.overview
        precondition(overview[0].totals.size == 3 * 482_000_000 + 940_000_000
                     && overview[0].totals.potential == 3 * 156_000_000 + Int64(trees[2].potential))
        // A bar never grows past its length, however small a part is.
        for (values, length) in [([Int64(1), 1_000_000, 1], CGFloat(5)), ([1, 999], 100), ([7], 0.5), ([1, 1, 1], 3)] {
            let widths = ShareBar.widths(values, length: length)
            precondition(widths.allSatisfy { $0 >= 0 } && widths.count == values.count)
            precondition(widths.reduce(0, +) + CGFloat(values.count - 1) * ShareBar.gap <= max(length, CGFloat(values.count - 1) * ShareBar.gap) + 0.001,
                         "\(values) in \(length): \(widths)")
        }
        precondition(ShareBar.widths([1, 999], length: 100) == [2, 96])
        // A repository in none of the folders has a group of its own.
        store.repos = [try JSONDecoder.tool.decode(Repo.self, from: Data(repoJSON("far", trees: ["/elsewhere/far"]).utf8))]
        store.lastScan = [store.repos[0].id: Date()]
        precondition(store.overview.map(\.folder) == ["/projects", "/projects/tickets", nil] && store.overview[2].repos.count == 1)
        try render(Dashboard(store: store), "overview-outside", NSSize(width: 1080, height: 980))
        try render(Confirmation(store: store, copies: store.copies[0]), "copies-confirm", NSSize(width: 560, height: 520))
        store.repos = []

        // The confirmation lists every folder of the group.
        let confirmation = Confirmation(store: store, copies: store.copies[0])
        precondition(confirmation.items.map(\.paths) == [trees.map(\.path)])

        // The inner folder first: its part of the group must not hide the rest.
        // A partial analysis without savings is shown, not called "no copies".
        let suite2 = suiteName("copies")
        let defaults2 = UserDefaults(suiteName: suite2)!
        defer { defaults2.removePersistentDomain(forName: suite2) }
        let reversed = Store(native: Native(tool: fake), defaults: defaults2)
        await reversed.addFolders(["/empty"])
        await reversed.scan()
        precondition(reversed.copies.isEmpty && reversed.searchedEveryFolder)
        await reversed.addFolders(["/projects/tickets", "/projects", "/partial"])
        try file("hang", "")
        let stopped = Task { @MainActor in await reversed.scan() }
        check(await waitFor { FileManager.default.fileExists(atPath: dir.appendingPathComponent("hanging").path) }, "the scan never started")
        reversed.cancelRefresh()
        await stopped.value
        precondition(reversed.copiesChecked != nil && !reversed.searchedEveryFolder, "a folder never searched was called empty")
        try FileManager.default.removeItem(at: dir.appendingPathComponent("hang"))
        try FileManager.default.removeItem(at: dir.appendingPathComponent("hanging"))
        await reversed.scan()
        precondition(reversed.searchedEveryFolder)
        await reversed.search(["/empty"])
        precondition(!reversed.searchedEveryFolder, "searched again but not measured")
        await reversed.scan()
        precondition(reversed.copies.map(\.roots) == [trees.map(\.path), ["/projects/partial-a", "/projects/partial-b"]])
        precondition(reversed.copies[1].omitted == 3)

        // Cancelled while measuring: the child is gone and the results stay.
        try file("hang", "")
        let checked = store.copiesChecked
        let search = Task { @MainActor in await store.scan() }
        check(await waitFor { FileManager.default.fileExists(atPath: dir.appendingPathComponent("hanging").path) }, "the scan never started")
        precondition(store.canCancel && store.busy != nil)
        store.cancelRefresh()
        await search.value
        precondition(store.copies.count == 1 && store.copiesChecked == checked && store.lastActivityCancelled)
        precondition(store.copyErrors.isEmpty && store.busy == nil && !store.canCancel && store.progress == nil)
        try FileManager.default.removeItem(at: dir.appendingPathComponent("hang"))

        // The consolidation names the scope and every folder, in order.
        await confirmation.run()
        let last = try String(contentsOf: log, encoding: .utf8).split(separator: "\n").last
        precondition(last == "copies dedup --offline s1 /projects/shop /projects/tickets/SHOP-101 /projects/tickets/SHOP-102")
        precondition(store.copies[0].totals.potential == 0 && store.copies[0].totals.shared == 1_540_000_000)
        precondition(store.result?.failed == false && store.result?.detail.contains(tr("%lld files replaced", 5)) == true)
        precondition(store.busy == nil && store.activeCopies == nil && !store.deduplicating)
        // A failed one drops the measurements and says where it stopped. A
        // repository with a worktree in those folders is measured again, since
        // its numbers were from before the exchange, and only then kept.
        try file("fail", "")
        store.repos = [try JSONDecoder.tool.decode(Repo.self, from: Data(repoJSON("atlas-web", trees: ["/projects/atlas-web", "/projects/shop"]).utf8)),
                       try JSONDecoder.tool.decode(Repo.self, from: Data(repoJSON("orbit-api").utf8))]
        store.lastScan = [store.repos[0].id: Date(), store.repos[1].id: Date()]
        await store.deduplicateCopies(store.copies[0])
        precondition(store.result?.failedPath == "/projects/shop" && store.result?.detail.contains("stopped") == true)
        precondition(store.copies.isEmpty && store.copyErrors["/projects/shop"] != nil && store.busy == nil)
        let measuredAgain = try String(contentsOf: log, encoding: .utf8).split(separator: "\n").last
        precondition(measuredAgain == "repo scan /projects/atlas-web", "\(measuredAgain ?? "")")
        precondition(store.lastScan.count == 2 && store.repos[0].totals.potential == 2 && store.errors.isEmpty)
        let keptNow = try JSONDecoder().decode(KeptAnalysis.self, from: defaults.data(forKey: "lastAnalysis") ?? Data())
        precondition(Set(keptNow.repos.keys) == Set(store.repos.map(\.id)) && keptNow.repos[store.repos[0].id]?.scope == "scope-atlas-web")
        store.repos = []
        store.lastScan = [:]
        store.errors = [:]
        store.removeFolder("/projects")
        precondition(store.folders == ["/projects/tickets"] && store.copyErrors.isEmpty)
        precondition(Store(native: Native(tool: fake), defaults: defaults).folders == ["/projects/tickets"])

        // The real CLI, end to end.
        let real = dir.appendingPathComponent("real")
        for name in ["shop", "tickets/SHOP-101"] {
            let root = real.appendingPathComponent(name)
            try FileManager.default.createDirectory(at: root.appendingPathComponent(".hg"), withIntermediateDirectories: true)
            for i in 0..<9 { try Data(repeating: UInt8(65 + i), count: 20_000).write(to: root.appendingPathComponent("page\(i).php")) }
        }
        let other = suiteName("copies")
        let fresh = UserDefaults(suiteName: other)!
        defer { fresh.removePersistentDomain(forName: other) }
        let live = Store(native: Native(tool: tool, environment: environment), defaults: fresh)
        await live.addFolders([real.path])
        await live.scan()
        precondition(live.copyErrors.isEmpty, "\(live.copyErrors)")
        precondition(live.copies.count == 1 && live.copies[0].totals.potential == 180_000)
        precondition(live.copies[0].trees.map(\.name) == ["shop", "SHOP-101"])
        await live.deduplicateCopies(live.copies[0])
        precondition(live.result?.failed == false && live.copies[0].replaced == 9)
        precondition(live.copies[0].totals.potential == 0 && live.copies[0].totals.shared == 180_000)
        // The next launch shows these numbers and measures nothing.
        let again = Store(native: Native(tool: tool, environment: environment), defaults: fresh)
        await again.start()
        precondition(again.copies.count == 1 && again.copies[0].totals.shared == 180_000 && again.copies[0].totals.potential == 0)
        precondition(again.copiesChecked == live.copiesChecked && again.searchedEveryFolder && again.overview[0].copies.count == 1)
        // A copy that is another directory now is not shown.
        try FileManager.default.moveItem(at: real.appendingPathComponent("shop"), to: real.appendingPathComponent("shop-before"))
        try FileManager.default.createDirectory(at: real.appendingPathComponent("shop"), withIntermediateDirectories: true)
        let after = Store(native: Native(tool: tool, environment: environment), defaults: fresh)
        await after.start()
        precondition(after.copies.isEmpty && after.copiesChecked != nil && !after.searchedEveryFolder)
    }

    // Dependency folders shared without asking: which ones, when, and what is
    // remembered. The rules first, then the real CLI on disposable folders.
    @MainActor static func dependencyChecks(tool: URL, environment: [String: String]) async throws {
        typealias Group = FoundDependencies.Group
        func group(_ roots: [(String, Int)]) -> Group {
            Group(kind: "vendor", roots: roots.map { .init(path: $0.0, changed: $0.1) })
        }
        let now = 10_000, all = group([("/a", 100), ("/b", 200), ("/c", now - 10)])
        // The first time everything quiet is shared; one still changing waits.
        precondition(DependencyPlan.roots(all, settled: [:], now: now) == ["/a", "/b"])
        precondition(DependencyPlan.waiting([all], settled: [:], now: now))
        // Later only what changed, against a copy already shared.
        precondition(DependencyPlan.roots(all, settled: ["/b": 200], now: now) == ["/b", "/a"])
        precondition(DependencyPlan.roots(all, settled: ["/a": 100, "/b": 200], now: now) == nil)
        precondition(DependencyPlan.roots(all, settled: ["/a": 100, "/b": 200], now: now + 300) == ["/a", "/c"])
        precondition(!DependencyPlan.waiting([all], settled: ["/a": 100, "/b": 200, "/c": now - 10], now: now))
        // One quiet folder alone has nothing to share with.
        precondition(DependencyPlan.roots(group([("/a", 100), ("/c", now)]), settled: [:], now: now) == nil)
        // An edit deep inside a package counts, even with an old `changed`.
        precondition(DependencyPlan.roots(all, settled: ["/b": 200], events: .init(touched: ["/a": now - 5]), now: now) == nil)
        precondition(DependencyPlan.waiting([group([("/a", 100)])], settled: [:], events: .init(touched: ["/a": now - 5]), now: now))
        // Also after it was shared; the folder keeps its place as the reference.
        let shared = ["/b": 200]
        precondition(DependencyPlan.roots(all, settled: shared, events: .init(touched: ["/b": 9_000], dirty: ["/b"]), now: now) == ["/b", "/a"])
        precondition(DependencyPlan.roots(all, settled: shared, events: .init(touched: ["/b": now - 5], dirty: ["/b"]), now: now) == nil)
        // Nothing is quiet until it has been watched for long enough.
        precondition(DependencyPlan.roots(all, settled: [:], events: .init(since: now - 299), now: now) == nil)
        precondition(DependencyPlan.roots(all, settled: [:], events: .init(since: now - 300), now: now) == ["/a", "/b"])
        // Two events in one second are two, and a loss concerns every folder.
        var events = DependencyPlan.Events()
        events.record(["/a"], known: [], at: now)
        let seen = events
        precondition(events.unchanged("/a", since: seen))
        events.record(["/a"], known: [], at: now)
        precondition(!events.unchanged("/a", since: seen) && events.unchanged("/b", since: seen))
        events.record([], known: ["/b"], at: 0)
        precondition(!events.unchanged("/b", since: seen) && events.dirty == ["/a", "/b"])
        precondition(FolderWatch.dependencyRoot("/p/web/node_modules/react/node_modules/x/") == "/p/web/node_modules")
        precondition(FolderWatch.dependencyRoot("/p/api/vendor") == "/p/api/vendor" && FolderWatch.dependencyRoot("/p/web/src") == nil)
        precondition(FolderWatch.dependencyRoot("/p/web/node_modules/.mac-apfs-tool-exchange") == nil)

        let dir = try tempDir("mac-apfs-tool-deps-")
        defer { try? FileManager.default.removeItem(at: dir) }
        let suite = suiteName("deps")
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        func install(_ project: String) throws {
            for i in 0..<9 {
                let package = dir.appendingPathComponent("\(project)/node_modules/package\(i)")
                try FileManager.default.createDirectory(at: package, withIntermediateDirectories: true)
                try Data(repeating: UInt8(65 + i), count: 20_000).write(to: package.appendingPathComponent("index.js"))
            }
        }
        let latency = FolderWatch.latency
        FolderWatch.latency = 0.2
        defer { FolderWatch.latency = latency }
        try install("web")
        try install("admin")
        let store = Store(native: Native(tool: tool, environment: environment), defaults: defaults)
        await store.addFolders([dir.path])
        await store.scan()
        precondition(store.copyErrors.isEmpty, "\(store.copyErrors)")
        precondition(store.copies.map { $0.trees.map(\.name).sorted() } == [["admin/node_modules", "web/node_modules"]])
        precondition(store.copies[0].totals.potential == 180_000)
        func potential() async -> Int64 {
            await store.scan()
            return store.copies.map(\.totals.potential).reduce(0, +)
        }
        // Off by default: nothing is touched.
        let later = Date().addingTimeInterval(600)
        await store.shareDependencies(now: later)
        check(await potential() == 180_000, "shared without the user's consent")
        store.setAutoShare(true)
        // Installed a moment ago: it waits, and looks again soon.
        await store.shareDependencies(now: Date())
        check(await potential() == 180_000, "a folder that just changed was shared")
        precondition(store.nextLook <= Date().addingTimeInterval(TimeInterval(DependencyPlan.quiet)))
        try await Task.sleep(for: .seconds(1))   // late events of the installs above
        // One folder that never stops can't postpone the periodic look.
        for i in 1...20 { store.dependenciesChanged(["/elsewhere/vendor"], at: Date().addingTimeInterval(Double(i) * 240)) }
        precondition(store.nextLook <= Date().addingTimeInterval(1800))
        store.setAutoShare(true)
        // The results on screen are measured again with the folders they show.
        await store.shareDependencies(now: later)
        precondition(store.copyErrors.isEmpty, "\(store.copyErrors)")
        precondition(store.copies.map(\.totals.potential) == [0], "the old potential stayed on screen")
        precondition(store.lastActivity?.contains(bytes(180_000)) == true, "\(store.lastActivity ?? "nothing shared")")
        check(await potential() == 0, "the dependencies were not shared")
        // A third install is noticed by the system's events, then shared alone.
        store.lastActivity = nil
        await store.shareDependencies(now: later.addingTimeInterval(1800))
        precondition(store.lastActivity == nil)
        store.setAutoShare(false)
        store.setAutoShare(true)
        // After a look the next one is far away, until an event brings it closer.
        await store.shareDependencies(now: Date().addingTimeInterval(400))
        precondition(store.lastActivity == nil)
        let before = store.nextLook
        try install("site")
        check(await waitFor(seconds: 25) { store.nextLook < before.addingTimeInterval(-60) }, "the new install was not noticed")
        try await Task.sleep(for: .seconds(1))
        await store.shareDependencies(now: later.addingTimeInterval(4000))
        precondition(store.lastActivity?.contains(bytes(180_000)) == true, "\(store.lastActivity ?? "nothing shared") \(store.copyErrors)")
        check(await potential() == 0, "the new install was not shared")
        // The choice and what was shared survive a restart.
        let again = Store(native: Native(tool: tool, environment: environment), defaults: defaults)
        precondition(again.autoShare && again.folders == store.folders)
        await again.shareDependencies(now: later.addingTimeInterval(4000))
        precondition(again.lastActivity == nil && again.copyErrors.isEmpty)
        // Turned off while it looks: nothing is written.
        try install("extra")
        again.setAutoShare(true)
        try await Task.sleep(for: .seconds(1))
        let running = Task { @MainActor in await again.shareDependencies(now: later.addingTimeInterval(8000)) }
        check(await waitFor { again.busy != nil }, "the look never started")
        again.setAutoShare(false)
        await running.value
        precondition(again.lastActivity == nil && again.busy == nil && !again.deduplicating && again.nextLook == .distantFuture)
        check(await potential() == 180_000, "shared after the switch was turned off")
        // A folder that can't be watched is never shared.
        let watching = again.makeWatch
        again.makeWatch = { _, _ in nil }
        again.setAutoShare(true)
        await again.shareDependencies(now: later.addingTimeInterval(8000))
        again.makeWatch = watching
        again.setAutoShare(false)
        check(await potential() == 180_000, "shared without watching")
        // A write still waiting to be reported is seen before the exchange.
        FolderWatch.latency = 30
        again.setAutoShare(true)
        try await Task.sleep(for: .seconds(1))
        let late = Task { @MainActor in await again.shareDependencies(now: Date().addingTimeInterval(400)) }
        check(await waitFor { again.busy?.contains("node_modules") == true }, "the analysis never started")
        try Data("late".utf8).write(to: dir.appendingPathComponent("extra/node_modules/package0/late.js"))
        await late.value
        precondition(again.lastActivity == nil, "shared a folder being changed")
        again.setAutoShare(false)
        try FileManager.default.removeItem(at: dir.appendingPathComponent("extra/node_modules/package0/late.js"))
        // A change the system already knows of and still holds back is handed
        // over when asked.
        @MainActor final class Told {
            var roots: Set<String> = []
            var calls = 0
        }
        // The answer of a flush, waited for with the main thread held.
        func flush(_ watch: FolderWatch) -> Bool? {
            final class Answer: @unchecked Sendable { var flushed: Bool? }
            let answer = Answer(), done = DispatchSemaphore(value: 0)
            watch.flush {
                answer.flushed = $0
                done.signal()
            }
            return done.wait(timeout: .now() + 5) == .success ? answer.flushed : nil
        }
        let package = dir.appendingPathComponent("extra/node_modules/package0")
        let expected: (String) -> Bool = { $0.hasSuffix("/extra/node_modules") }
        let told = Told()
        guard let pending = FolderWatch([dir.path], changed: {
            told.roots.formUnion($0)
            told.calls += 1
        }) else { preconditionFailure("the folder could not be watched") }
        try await Task.sleep(for: .seconds(1))
        try Data("pending".utf8).write(to: package.appendingPathComponent("pending.js"))
        try await Task.sleep(for: .seconds(1))
        precondition(told.calls == 0, "told before the latency passed")
        // A busy machine can take longer to learn of the write.
        for _ in 0..<5 where !told.roots.contains(where: expected) {
            let answered = await pending.catchUp()
            precondition(answered, "the watch did not answer")
        }
        precondition(told.roots.contains(where: expected), "a pending change was not reported")
        pending.stop()
        precondition(flush(pending) == false, "a stopped watch was flushed")
        let answered = await pending.catchUp()
        precondition(!answered, "a stopped watch answered")
        // Events on their way while the main thread is busy don't hold a
        // flush: with the stream on the main queue it never returned.
        FolderWatch.latency = 0.2
        let busy = Told()
        guard let quick = FolderWatch([dir.path], changed: {
            busy.roots.formUnion($0)
            busy.calls += 1
        }) else { preconditionFailure("the folder could not be watched") }
        try await Task.sleep(for: .seconds(1))
        let earlier = busy.calls
        for name in ["first.js", "second.js"] {
            try Data("busy".utf8).write(to: package.appendingPathComponent(name))
            usleep(600_000)
        }
        precondition(flush(quick) == true, "a flush waited for the main thread")
        precondition(busy.calls == earlier)
        // They were on their way indeed: the main queue gets them now.
        check(await waitFor { busy.calls > earlier && busy.roots.contains(where: expected) }, "the changes were not on their way")
        // A report already waiting on the main queue is dropped by a stop.
        try Data("busy".utf8).write(to: package.appendingPathComponent("third.js"))
        usleep(600_000)
        precondition(flush(quick) == true)
        usleep(300_000)
        let calls = busy.calls
        quick.stop()
        try await Task.sleep(for: .seconds(1))
        precondition(busy.calls == calls, "told after the watch was stopped")
        for name in ["pending.js", "first.js", "second.js", "third.js"] {
            try FileManager.default.removeItem(at: package.appendingPathComponent(name))
        }
        // A watch the system stopped answering shares nothing and is replaced,
        // three times at most.
        FolderWatch.patience = 0
        again.setAutoShare(true)
        for round in 1...3 {
            try await Task.sleep(for: .seconds(1))
            await again.shareDependencies(now: Date().addingTimeInterval(400))
            precondition(again.lastActivity == nil && again.busy == nil, "shared without an answer")
            precondition((again.nextLook == .distantFuture) == (round == 3), "round \(round): \(again.nextLook)")
        }
        FolderWatch.patience = 5
        again.setAutoShare(false)
        FolderWatch.latency = 0.2
        check(await potential() == 180_000, "shared a folder being changed")
        // The chosen folder replaced by a link is not followed.
        let moved = dir.deletingLastPathComponent().appendingPathComponent(dir.lastPathComponent + "-moved")
        defer { try? FileManager.default.removeItem(at: moved) }
        try FileManager.default.moveItem(at: dir, to: moved)
        try FileManager.default.createSymbolicLink(at: dir, withDestinationURL: moved)
        again.setAutoShare(true)
        await again.shareDependencies(now: later.addingTimeInterval(8000))
        precondition(again.lastActivity == nil && again.copyErrors.isEmpty, "a link was followed")
        again.setAutoShare(false)
        store.setAutoShare(false)
        precondition(store.nextLook == .distantFuture)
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
    @MainActor static func waitFor(seconds: Int = 5, _ condition: @MainActor () -> Bool) async -> Bool {
        for _ in 0..<seconds * 100 {
            if condition() { return true }
            try? await Task.sleep(nanoseconds: 10_000_000)
        }
        return false
    }

    @MainActor static func freshStore(dir: URL, tool: URL) throws -> (store: Store, defaults: UserDefaults) {
        let defaults = UserDefaults(suiteName: suiteName("cancel"))!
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
        let dir = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent(suiteName("fake"))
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
        let suite = suiteName("cancel")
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
        precondition(store.lastActivityCancelled && store.lastActivity?.plain.hasPrefix(tr("Analysis canceled · %@ · %@", "atlas-web", "").plain) == true)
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
        precondition(torn.store.lastActivityCancelled && torn.store.lastActivity?.plain.hasPrefix(tr("Analysis canceled · %@ · %@", "atlas-web", "").plain) == true)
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
