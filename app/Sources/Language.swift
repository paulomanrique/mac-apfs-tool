import AppKit
import SwiftUI

// The language the app shows. "System default" follows the macOS language list;
// the other two pin the app's own `AppleLanguages`, which the bundle reads at
// launch, so a change applies after a restart.
enum LanguageChoice: String, CaseIterable, Identifiable {
    case system, english, portuguese
    var id: String { rawValue }

    // The `AppleLanguages` value; nil removes the key (follow the system).
    var languages: [String]? {
        switch self {
        case .system: nil
        case .english: ["en"]
        case .portuguese: ["pt-BR"]
        }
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
    // answer with the global domain's language list.
    var choice: LanguageChoice {
        guard let first = (defaults.persistentDomain(forName: domain)?[Self.key] as? [String])?.first else {
            return .system
        }
        if first == "en" || first.hasPrefix("en-") { return .english }
        if first == "pt-BR" { return .portuguese }
        return .system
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

    var needsRestart: Bool { choice != launched }

    init(setting: LanguageSetting = LanguageSetting()) {
        self.setting = setting
        launched = setting.choice
        choice = launched
    }
}

enum Relaunch {
    // A second instance of this app, started before the running one quits.
    static var configuration: NSWorkspace.OpenConfiguration {
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.createsNewApplicationInstance = true
        return configuration
    }

    // The store stays busy from the click until the app quits, so no
    // deduplication can start while the new instance launches. A failed launch
    // keeps the running app and frees it again.
    @MainActor
    static func now(_ store: Store) {
        guard store.busy == nil else { return }
        store.busy = String(localized: "Restarting…")
        NSWorkspace.shared.openApplication(at: Bundle.main.bundleURL, configuration: configuration) { _, error in
            Task { @MainActor in
                guard error == nil else { store.busy = nil; return }
                NSApplication.shared.terminate(nil)
            }
        }
    }
}

struct LanguageSettings: View {
    @ObservedObject var language: LanguageModel
    // A running deduplication must not be cut short by a restart.
    @ObservedObject var store: Store

    var body: some View {
        Form {
            Picker("Language", selection: $language.choice) {
                Text("System default").tag(LanguageChoice.system)
                Text(verbatim: "English").tag(LanguageChoice.english)
                Text(verbatim: "Português (Brasil)").tag(LanguageChoice.portuguese)
            }
            if language.needsRestart {
                VStack(alignment: .leading, spacing: 8) {
                    Text("The new language applies after the app restarts.")
                        .foregroundStyle(.secondary)
                    Button("Restart now") { Relaunch.now(store) }
                        .disabled(store.busy != nil)
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 440)
        .fixedSize(horizontal: false, vertical: true)
    }
}
