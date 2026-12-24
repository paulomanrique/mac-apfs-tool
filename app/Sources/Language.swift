import AppKit
import SwiftUI

// The language the app shows. "System default" follows the macOS language list;
// a language pins the app's own `AppleLanguages`, which the bundle reads at
// launch, so a change applies after a restart.
enum LanguageChoice: Hashable {
    case system
    case language(String)

    // The `AppleLanguages` value; nil removes the key (follow the system).
    var languages: [String]? {
        switch self {
        case .system: nil
        case .language(let code): [code]
        }
    }

    // Every language the app has an .lproj folder for, by its own name.
    static let available = choices(Bundle.main.localizations)

    // The bundle lists a language once for its folder and once more for the
    // Info.plist entry: each one is offered once.
    static func choices(_ codes: [String]) -> [(code: String, name: String)] {
        var seen: Set<String> = []
        return codes.filter { $0 != "Base" && seen.insert($0).inserted }
            .map { ($0, name(of: $0)) }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    // A language is named in itself, so its readers can find it in any list.
    static func name(of code: String) -> String {
        let locale = Locale(identifier: code)
        let name = locale.localizedString(forIdentifier: code) ?? code
        return name.prefix(1).uppercased(with: locale) + name.dropFirst()
    }
}

extension View {
    // Lays a window out in the direction of the language the app shows. SwiftUI
    // alone keeps left to right when the Mac itself is in such a language.
    func followsLanguageDirection() -> some View {
        let code = Bundle.main.preferredLocalizations.first ?? "en"
        let rightToLeft = Locale.Language(identifier: code).characterDirection == .rightToLeft
        return environment(\.layoutDirection, rightToLeft ? .rightToLeft : .leftToRight)
    }
}

// Reads and writes the choice in one defaults domain. The app uses its own
// (`.standard` with the bundle identifier); tests pass a suite, so nothing
// touches the real preferences.
struct LanguageSetting {
    static let key = "AppleLanguages"
    var defaults: UserDefaults = .standard
    var domain: String = Bundle.main.bundleIdentifier ?? ""

    // Only an explicit value in this domain counts: `array(forKey:)` would also
    // answer with the global domain's language list. macOS may write a regional
    // or related language (`en-US`, `zh-TW`, `nn-NO`), so the bundle's own
    // matching finds the one the app shows for it.
    var choice: LanguageChoice {
        guard let stored = defaults.persistentDomain(forName: domain)?[Self.key] as? [String],
              let match = Bundle.preferredLocalizations(from: LanguageChoice.available.map(\.code), forPreferences: stored).first
        else { return .system }
        // Without a match the answer is English too, asked for or not.
        if match == "en", !stored.contains(where: { Locale.Language(identifier: $0).languageCode == .english }) {
            return .system
        }
        return .language(match)
    }

    func apply(_ choice: LanguageChoice) {
        if let languages = choice.languages {
            defaults.set(languages, forKey: Self.key)
        } else {
            defaults.removeObject(forKey: Self.key)
        }
    }
}

@MainActor
final class LanguageModel: ObservableObject {
    private let setting: LanguageSetting
    // What the running app was launched with: a new choice needs a restart.
    private let launched: LanguageChoice

    @Published var choice: LanguageChoice {
        didSet { if choice != oldValue { setting.apply(choice) } }
    }
    // Why the last restart did not happen, shown under the button.
    @Published var restartFailure: String?

    var needsRestart: Bool { choice != launched }

    init(setting: LanguageSetting = LanguageSetting()) {
        self.setting = setting
        launched = setting.choice
        choice = launched
    }

    func restart(_ store: Store) async {
        restartFailure = await Relaunch.now(store)
    }
}

enum Relaunch {
    // A second instance of this app, started before the running one quits.
    static var configuration: NSWorkspace.OpenConfiguration {
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.createsNewApplicationInstance = true
        return configuration
    }

    // Starts the app at the URL and answers the launch error, if any.
    typealias Launcher = @MainActor (URL, NSWorkspace.OpenConfiguration) async -> String?

    static let workspace: Launcher = { url, configuration in
        await withCheckedContinuation { done in
            NSWorkspace.shared.openApplication(at: url, configuration: configuration) { _, error in
                done.resume(returning: error?.localizedDescription)
            }
        }
    }

    // The store stays busy from the click until the app quits, so no
    // deduplication can start while the new instance launches. A failed launch
    // keeps the running app, frees it again and answers why.
    @MainActor
    static func now(_ store: Store, launch: Launcher = workspace,
                    quit: @MainActor () -> Void = { NSApplication.shared.terminate(nil) }) async -> String? {
        guard store.busy == nil else { return nil }
        store.busy = String(localized: "Restarting…")
        if let error = await launch(Bundle.main.bundleURL, configuration) {
            store.busy = nil
            return String(localized: "Couldn't restart: \(error)")
        }
        quit()
        return nil
    }
}

// The choices of both pickers: the system's language, then every language of
// the app.
struct LanguageOptions: View {
    var body: some View {
        Text("System default").tag(LanguageChoice.system)
        Divider()
        ForEach(LanguageChoice.available, id: \.code) { language in
            Text(verbatim: language.name).tag(LanguageChoice.language(language.code))
        }
    }
}

// The picker inside the app's own windows: a menu that shows the language in
// use, so it can be found whatever language the app happens to be in.
struct LanguageMenu: View {
    @ObservedObject var language: LanguageModel

    private var current: String {
        switch language.choice {
        case .system: String(localized: "System default")
        case .language(let code): LanguageChoice.name(of: code)
        }
    }

    var body: some View {
        Menu {
            Picker("Language", selection: $language.choice) { LanguageOptions() }
                .pickerStyle(.inline).labelsHidden()
        } label: {
            HStack(spacing: 7) {
                Image(systemName: "globe")
                Text(verbatim: current)
                // The style below replaces the system's own menu arrow.
                Image(systemName: "chevron.up.chevron.down").font(.system(size: 9, weight: .bold))
                    .foregroundStyle(Color.muted)
            }
        }
        .menuStyle(.button).buttonStyle(ActionStyle())
        .fixedSize().help("Language")
    }
}

// Shown under the menu once the choice differs from the language in use.
struct LanguageRestart: View {
    @ObservedObject var language: LanguageModel
    // A running deduplication must not be cut short by a restart.
    @ObservedObject var store: Store

    var body: some View {
        if language.needsRestart {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 10) {
                    Text("The new language applies after the app restarts.")
                        .foregroundStyle(Color.muted).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    Button("Restart now") { Task { await language.restart(store) } }
                        .buttonStyle(ActionStyle()).disabled(store.busy != nil)
                }
                if let failure = language.restartFailure {
                    Text(failure).font(.caption).foregroundStyle(Color.amber)
                        .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                }
            }.padding(.leading, 14).padding(.trailing, 10).padding(.vertical, 10)
                .background(Color.white.opacity(0.055), in: .rect(cornerRadius: 12))
        }
    }
}

struct LanguageSettings: View {
    @ObservedObject var language: LanguageModel
    // A running deduplication must not be cut short by a restart.
    @ObservedObject var store: Store

    var body: some View {
        Form {
            Picker("Language", selection: $language.choice) { LanguageOptions() }
            if language.needsRestart {
                VStack(alignment: .leading, spacing: 8) {
                    Text("The new language applies after the app restarts.")
                        .foregroundStyle(.secondary)
                    Button("Restart now") { Task { await language.restart(store) } }
                        .disabled(store.busy != nil)
                    if let failure = language.restartFailure {
                        Text(failure).font(.caption).foregroundStyle(Color.amber)
                            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 440)
        .fixedSize(horizontal: false, vertical: true)
    }
}
