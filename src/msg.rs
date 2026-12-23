//! User-facing text: English here, every other language in `src/messages`.
//!
//! `MAC_APFS_TOOL_LANG` picks the language with a code such as `pt-BR` or `ja`
//! (see `Lang::parse`); anything unknown, or nothing, selects English. `LANG`
//! and `LC_*` are never read, so a terminal's locale does not change what a
//! script sees.
//!
//! Only human prose goes through here: error messages and the `reasons` text in
//! JSON. JSON keys, state and coverage values, and the progress stream's fields
//! are identifiers and stay as they are. Every message is a variant of `Msg`
//! declared with its English text. `src/messages/<code>.json` maps the variant
//! names to the translated texts, with the same `{placeholders}`; the tests
//! reject a missing, extra or altered one.
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

macro_rules! translations {
    ($($code:literal)+) => {
        /// Language codes and their files, which the program carries inside.
        const TRANSLATIONS: &[(&str, &str)] = &[
            $( ($code, include_str!(concat!("messages/", $code, ".json"))), )+
        ];
    };
}

translations! {
    "am" "ar" "bn" "ca" "cs" "cy" "da" "de" "el" "es" "es-419" "et" "eu" "fa" "fi" "fil" "fr" "ga" "gl" "ha" "he" "hi" "hr" "hu" "id" "is" "it" "ja" "ko" "lt" "lv" "mt" "nb" "nl" "pl" "pt-BR" "pt-PT" "ru" "sk" "sl" "sv" "sw" "tr" "ur" "vi" "zh-Hans" "zh-Hant"
}

/// English, or the index of a language in `TRANSLATIONS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lang(Option<usize>);

impl Lang {
    pub(crate) const EN: Lang = Lang(None);

    /// The language a `MAC_APFS_TOOL_LANG` value selects: `ja`, `pt-BR`,
    /// `zh-Hant`, or a locale such as `de_AT.UTF-8`. Case does not matter, and
    /// a region without its own texts uses the closest ones.
    pub(crate) fn parse(value: &OsStr) -> Lang {
        let value = value.to_string_lossy().to_ascii_lowercase();
        let value = value.split(['.', '@']).next().unwrap_or_default();
        let value = value.replace('_', "-");
        // A single letter starts an extension (`-u-nu-latn`), not a region.
        let mut parts = value.split('-').take_while(|part| part.len() != 1);
        let base = parts.next().unwrap_or_default();
        let has = |wanted: &[&str]| parts.clone().any(|part| wanted.contains(&part));
        let code = match base {
            "zh" if has(&["hant"]) => "zh-Hant",
            "zh" if !has(&["hans"]) && has(&["tw", "hk", "mo"]) => "zh-Hant",
            "zh" => "zh-Hans",
            "pt" if has(&["pt", "ao", "mz", "cv", "gw", "st", "tl"]) => "pt-PT",
            "pt" => "pt-BR",
            // Spain, or no region at all; every other region is American. A region
            // is two letters or three digits; a script has four letters.
            "es" if parts
                .clone()
                .filter(|part| part.len() == 2 || part.len() == 3)
                .all(|part| matches!(part, "es" | "ea" | "ic" | "gq" | "ph")) =>
            {
                "es"
            }
            "es" => "es-419",
            "no" | "nn" => "nb",
            "iw" => "he",
            "in" => "id",
            "tl" => "fil",
            other => other,
        };
        Lang(TRANSLATIONS.iter().position(|(name, _)| *name == code))
    }

    /// The translated texts by message name; none for English.
    fn texts(self) -> Option<&'static HashMap<String, String>> {
        static TEXTS: [OnceLock<HashMap<String, String>>; TRANSLATIONS.len()] =
            [const { OnceLock::new() }; TRANSLATIONS.len()];
        let index = self.0?;
        Some(
            TEXTS[index]
                .get_or_init(|| serde_json::from_str(TRANSLATIONS[index].1).unwrap_or_default()),
        )
    }
}

/// The language of this process, read once.
pub(crate) fn lang() -> Lang {
    static LANG: OnceLock<Lang> = OnceLock::new();
    *LANG.get_or_init(|| {
        std::env::var_os("MAC_APFS_TOOL_LANG").map_or(Lang::EN, |v| Lang::parse(&v))
    })
}

/// A value inside a message: `{name}` shows it, `{name:?}` quotes it.
trait Value: fmt::Debug {
    fn plain(&self) -> String;
}

impl Value for String {
    fn plain(&self) -> String {
        self.clone()
    }
}

impl Value for usize {
    fn plain(&self) -> String {
        self.to_string()
    }
}

impl Value for PathBuf {
    fn plain(&self) -> String {
        shown(self)
    }
}

/// Puts the values in a translated text. The values are not searched for
/// placeholders, so a path with braces stays as it is. None if a placeholder
/// is unknown.
fn fill(text: &str, values: &[(&str, &dyn Value)]) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let end = start + rest[start..].find('}')?;
        let inside = &rest[start + 1..end];
        let name = inside.strip_suffix(":?");
        let (_, value) = values
            .iter()
            .find(|(field, _)| *field == name.unwrap_or(inside))?;
        out.push_str(&rest[..start]);
        if name.is_some() {
            out.push_str(&format!("{value:?}"));
        } else {
            out.push_str(&value.plain());
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// An `io::Error` carrying a message. The message stays reachable by downcast,
/// so callers recognize a failure by what it is, never by its text.
pub(crate) fn err(message: Msg) -> io::Error {
    io::Error::other(message)
}

/// The message inside an error made by `err`, if it is one.
pub(crate) fn message(e: &io::Error) -> Option<&Msg> {
    e.get_ref().and_then(|inner| inner.downcast_ref::<Msg>())
}

/// The English text of an error made by `err`, or its own text otherwise, so
/// unit tests do not depend on the language of the process.
#[cfg(test)]
pub(crate) fn english(e: &io::Error) -> String {
    message(e).map_or_else(|| e.to_string(), |m| m.text_in(Lang::EN))
}

/// A path as `Display` prints it, for the messages that do not quote it.
pub(crate) fn shown(path: &Path) -> String {
    path.display().to_string()
}

/// Sample values for the test that every message carries its values in every
/// language.
#[cfg(test)]
trait Sample {
    fn sample(tag: &str) -> Self;
}

#[cfg(test)]
impl Sample for String {
    fn sample(tag: &str) -> Self {
        format!("s-{tag}")
    }
}

#[cfg(test)]
impl Sample for PathBuf {
    fn sample(tag: &str) -> Self {
        PathBuf::from(format!("/p-{tag}"))
    }
}

#[cfg(test)]
impl Sample for usize {
    fn sample(tag: &str) -> Self {
        tag.bytes()
            .fold(7usize, |acc, b| (acc * 31 + usize::from(b)) % 90_000)
            + 10_000
    }
}

// Each entry is `Name { field: Type, ... } => "English";`. The text is a format
// string over the fields, and a field it leaves out is an unused variable, which
// the build rejects.
macro_rules! messages {
    ($(
        $name:ident $({ $($field:ident : $ty:ty),+ $(,)? })? => $en:literal;
    )+) => {
        #[derive(Debug)]
        pub(crate) enum Msg {
            $( $name $({ $($field: $ty),+ })?, )+
        }

        impl Msg {
            fn english(&self) -> String {
                match self {
                    $( Msg::$name $({ $($field),+ })? => format!($en), )+
                }
            }

            /// The name of the message in the translation files, and its values.
            fn parts(&self) -> (&'static str, Vec<(&'static str, &dyn Value)>) {
                match self {
                    $( Msg::$name $({ $($field),+ })? => (
                        stringify!($name),
                        vec![$( $( (stringify!($field), $field as &dyn Value) ),+ )?],
                    ), )+
                }
            }
        }

        /// Every message with sample values, and its English format string.
        #[cfg(test)]
        fn all_samples() -> Vec<(Msg, &'static str)> {
            vec![$({
                $( $( let $field = <$ty as Sample>::sample(stringify!($field)); )+ )?
                (Msg::$name $({ $($field),+ })?, $en)
            },)+]
        }
    };
}

messages! {
    // ---------------------------------------------------------------- repo.rs
    SelectRepositoryRoot =>
        "Select the root of the repository or of a worktree.";
    InvalidWorktreeRecord =>
        "Invalid Git worktree record";
    BareUnsupported =>
        "Bare repositories are not supported.";
    InvalidWorktree { path: PathBuf } =>
        "Invalid worktree: {path:?}";
    HooksPathCheckFailed =>
        "Could not check core.hooksPath";
    WorktreeNotRegistered =>
        "Worktree is not registered.";
    HooksPreserved =>
        "Custom or existing hooks were preserved. Nothing was changed.";
    RemoveStaleHooks =>
        "Remove the old hooks before reinstalling.";
    InvalidExecutablePath =>
        "Invalid executable path";
    UnexpectedMarker =>
        "Unexpected mac-apfs-tool marker";
    NotADirectory { path: PathBuf } =>
        "Not a directory: {path:?}";
    WorktreesChanged =>
        "The worktrees changed. Refresh the analysis before confirming.";

    // ------------------------------------------------------------- copies.rs
    CopiesNeedRoots =>
        "Choose at least two copy roots.";
    CopiesCanonicalRoot { path: PathBuf } =>
        "Use an absolute, canonical UTF-8 path for the copy root: {path:?}";
    CopiesGitRoot { path: PathBuf } =>
        "The copy root contains a .git entry: {path:?}";
    CopiesStoreRoot { path: PathBuf } =>
        "Choose a copy root outside version-control storage: {path:?}";
    CopiesOverlap { path: PathBuf, other: PathBuf } =>
        "Copy roots must be distinct and cannot contain one another: {path:?}, {other:?}";
    CopiesChanged =>
        "The copy roots or their order changed. Run copies scan again before confirming.";

    // ------------------------------------------------------------ worktree.rs
    CommandFailed { command: String, status: String } =>
        "{command} returned {status}";
    ExpectedDirectoryName =>
        "Expected a new directory name";
    ChooseUnusedPath =>
        "Choose an unused path outside the source worktree";
    SameVolume =>
        "Source and destination must be on the same APFS volume";
    RepoMustBeRoot =>
        "REPO must be a working tree root";
    SparseCheckoutUnsupported =>
        "Sparse checkout is unsupported";
    WorktreeRetained { cause: String, path: PathBuf } =>
        "{cause}. Worktree retained at {path:?}. Inspect it with git worktree list before cleanup.";

    // --------------------------------------------------------------- apfs.rs
    NotLocalFile { path: PathBuf } =>
        "Not a local regular file: {path:?}";
    CloneIdsUnavailable =>
        "APFS clone IDs unavailable";

    // ---------------------------------------------------------------- scan.rs
    FileChangedDuringScan { path: PathBuf } =>
        "File changed during scan: {path:?}";
    ByteComparisonDisagrees =>
        "Byte comparison disagrees with hash";
    CloneChanged =>
        "Clone content or metadata changed";
    TargetChangedBeforeExchange =>
        "Target changed before exchange";
    UnexpectedProcessInfo =>
        "Unexpected process information from macOS";
    CannotCheckWriters { cause: String } =>
        "Could not check for writers ({cause})";
    CannotSettleExchange =>
        "A file changed or is still held for writing. Both versions were kept";
    MoreUnsettled { first: String, pairs: usize, stages: String } =>
        "{first} {pairs} more files are in the same state. Their versions are in {stages}";
    StoppedOnRequest =>
        "Stopped on request. The exchanges already made were finished";
    ExchangeErrors { first: String, second: String } =>
        "{first} An additional exchange failed. {second}";
    ExpectedDirectoryNotSymlink =>
        "Expected a directory, not a symlink";
    ChooseInactiveDirectory =>
        "Choose a specific inactive data directory";
    InspectPreviousExchange { path: PathBuf } =>
        "Inspect the previous exchange at {path:?} before continuing";
    StoppedAt { cause: String, path: PathBuf, stage: PathBuf } =>
        "{cause}. Stopped at {path:?}. Inspect both the target and {stage:?} before continuing.";
    Scanning { root: PathBuf } =>
        "Scanning {root:?} (read-only)";
    ScanComplete { secs: String } =>
        "Scan complete in {secs}s";
    InventoryComplete { files: usize, skipped: usize } =>
        "Inventory complete  files={files} skipped={skipped}  Grouping by size";
    ComparingStarted { candidates: usize } =>
        "Checking APFS clones and comparing contents  same_size_files={candidates}";
    TreeChangedRetrying { cause: String } =>
        "Tree changed during scan, retrying next interval ({cause})";

    // -------------------------------------------------------------- global.rs
    HomeNotSet =>
        "HOME is not set";
    DataDirNotAbsolute =>
        "The data directory must be an absolute path";
    DataDirNotOwned =>
        "The data directory is not owned by you";
    UnsafeFileType { path: PathBuf } =>
        "Unsafe file type: {path:?}";
    FileTooLarge { path: PathBuf } =>
        "File is larger than expected: {path:?}";
    OtherOperation =>
        "Another operation is in progress";
    InvalidHookIdFile =>
        "The hook id file is not valid";
    GitConfigFailed { detail: String } =>
        "git config failed: {detail}";
    GitConfigTargetNotRegular { path: PathBuf } =>
        "The Git config target is not a regular file: {path:?}. Nothing was changed.";
    DestinationChanged { expected: PathBuf, now: PathBuf } =>
        "The Git config destination changed: expected {expected:?}, now {now:?}. Nothing was changed.";
    TargetChanged { expected: PathBuf, now: PathBuf } =>
        "The Git config target changed: expected {expected:?}, now {now:?}. Nothing was changed.";
    TargetChangedDuringOperation { expected: PathBuf, now: PathBuf } =>
        "The Git config target changed during the operation: expected {expected:?}, now {now:?}. No change can be relied on.";
    ConfigFileReplacedDuringOperation { path: PathBuf } =>
        "The Git config file was replaced during the operation: {path:?}. No change can be relied on.";
    InvalidFileName =>
        "Invalid file name";
    TargetNoLongerRegular =>
        "The Git config target is no longer a regular file. No change can be relied on.";
    ConfigFileReplaced =>
        "The Git config file was replaced during the operation. Nothing was changed.";
    InvalidConfigPath { path: PathBuf } =>
        "Invalid config path: {path:?}";
    ConfigDropsKeys =>
        "The new Git config does not preserve the existing keys. Nothing was changed.";
    ConfigLockHeld { lock: String, file: PathBuf } =>
        "Another operation is in progress: {lock} exists, Git may be editing {file:?}. Nothing was changed.";
    ConfigTooLarge { file: PathBuf } =>
        "Config file is larger than expected: {file:?}";
    ConfigLockHeldOnUndo { lock: String, file: PathBuf } =>
        "Another operation is in progress: {lock} exists, Git may be editing {file:?}.";
    ChangedAfterOurEdit { file: PathBuf } =>
        "The file {file:?} changed after our edit and was left as it is.";
    AliasIsFragment =>
        "The Git config destination is the hook fragment or is inside the mac-apfs-tool data directory";
    AliasLinksFragment =>
        "The Git config destination is a link to the hook fragment";
    Unchanged { reason: String } =>
        "{reason}. Nothing was changed.";
    ForeignNotRegular =>
        "it is not a regular file with a single link";
    ForeignUnreadable =>
        "it cannot be read safely";
    ForeignNotOurs =>
        "it was not written by mac-apfs-tool";
    FragmentForeignRefused { why: String } =>
        "The fragment path holds a file that mac-apfs-tool did not write ({why}). Nothing was changed.";
    FragmentForeignConflict { why: String } =>
        "The fragment path holds a file that mac-apfs-tool did not write ({why})";
    IncludeAppearsTwice =>
        "The fragment include appears more than once";
    OtherIncludeEntry { target: String } =>
        "Another include or includeIf entry in {target} points to the fragment. Remove it manually";
    FragmentReachedUnreadable =>
        "The fragment is reached through another included file and Git cannot read it";
    GitCannotReadFragment { detail: String } =>
        "Git cannot read the fragment: {detail}";
    GitCannotReadGlobal { detail: String } =>
        "Git cannot read the global config: {detail}";
    LegacyHook { name: String, origin: String, key: String } =>
        "A hook named {name}, from an earlier version, is configured in {origin} ({key})";
    ForeignKey { key: String, origin: String } =>
        "Third-party key {key} in {origin}";
    FragmentIncludedByManyRoutes =>
        "The fragment is included more than once, through more than one path";
    FragmentReachedByOther =>
        "The fragment is reached through another included file";
    FragmentStale =>
        "The fragment is missing or differs from what this executable writes";
    GitRejectsNamedHooks =>
        "Git does not accept named hooks in the config";
    GitSkipsNamedHooks =>
        "Git does not run named hooks from the config";
    GitUnusable { detail: String } =>
        "Could not use git: {detail}";
    CannotCreateHookId =>
        "Could not create the hook id";
    CannotInstall { state: String, reasons: String } =>
        "Cannot install the global hook ({state}): {reasons}. Nothing was changed.";
    HookStateAfterInstall { state: String, reasons: String } =>
        "The global hook is {state} after installation: {reasons}";
    UndoFailed { failure: String, target: String, cause: String } =>
        "{failure} Could not undo the change in {target}: {cause}";
    FragmentReachedRemoveManually =>
        "The fragment is reached through another included file. Remove that include manually.";
    IncludeNotOurBlock { target: String } =>
        "The fragment include in {target} is not the block written by mac-apfs-tool (conflict). Remove the include manually. Nothing was changed.";
    IncludeStillPresent =>
        "The fragment include is still present";
    HookFileKept =>
        "The hook file does not belong to the app and was kept.";
    NotInstalledUnchanged =>
        "The global hook is not installed. Nothing was changed.";
    NotInstalledNothingRegistered =>
        "The global hook is not installed. Nothing was registered.";
    ExclusionFileNotOurs { path: PathBuf } =>
        "The exclusion file {path:?} was not written by mac-apfs-tool (conflict). Nothing was changed.";
    LocalConfigChanged =>
        "The repository's local config changed during the operation. Nothing was changed.";
    LocalSettingKeepsHook =>
        "A local setting keeps the hook active in this repository. Nothing was changed.";
    ExclusionUnverified =>
        "Could not confirm that the exclusion applies to this repository. Nothing was changed.";
    ExcludeUndoFailed { message: String, cause: String } =>
        "{message} Could not undo the include: {cause}";
    ExclusionNotRemovable { path: String, config: String } =>
        "The exclusion include could not be removed completely. Remove the include of {path} from {config} manually. Nothing was changed.";
    ExclusionIncludeReturned { config: String, path: String } =>
        "The exclusion include came back in {config} during the operation (another change). Remove the include of {path} manually.";
    UnexpectedGitDirFile =>
        "Unexpected Git directory file";
    UnexpectedDotGit =>
        "Unexpected .git file";
    QueueBusy =>
        "The discovery queue is busy";
    QueueTooLarge =>
        "The discovery queue is larger than expected";
}

impl Msg {
    /// The text in one language, in English if it has no translation.
    pub(crate) fn text_in(&self, lang: Lang) -> String {
        lang.texts()
            .and_then(|texts| {
                let (name, values) = self.parts();
                fill(texts.get(name)?, &values)
            })
            .unwrap_or_else(|| self.english())
    }
}

impl fmt::Display for Msg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text_in(lang()))
    }
}

impl std::error::Error for Msg {}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(value: &str) -> &'static str {
        Lang::parse(OsStr::new(value))
            .0
            .map_or("en", |index| TRANSLATIONS[index].0)
    }

    #[test]
    fn a_language_is_found_in_any_case_and_spelling() {
        for (name, _) in TRANSLATIONS {
            assert_eq!(code(name), *name);
            assert_eq!(code(&name.to_uppercase().replace('-', "_")), *name);
        }
        for (value, expected) in [
            ("pt", "pt-BR"),
            ("PT_br.UTF-8", "pt-BR"),
            ("pt_AO", "pt-PT"),
            ("de_AT.UTF-8", "de"),
            ("ca@valencia", "ca"),
            ("es_ES", "es"),
            ("es-MX", "es-419"),
            ("es-Latn-ES", "es"),
            ("es-ES-u-nu-latn", "es"),
            ("es-Latn-MX", "es-419"),
            ("es_419", "es-419"),
            ("zh", "zh-Hans"),
            ("zh_TW", "zh-Hant"),
            ("zh-Hant-HK", "zh-Hant"),
            ("zh-Hans-HK", "zh-Hans"),
            ("nn-NO", "nb"),
            ("no", "nb"),
            ("iw", "he"),
            ("tl", "fil"),
        ] {
            assert_eq!(code(value), expected, "{value}");
        }
    }

    #[test]
    fn anything_else_is_english() {
        for value in [
            "",
            "en",
            "en_US",
            "p",
            "xpt",
            "português",
            "C",
            "POSIX",
            "-",
        ] {
            assert_eq!(code(value), "en", "{value}");
        }
    }

    // The placeholders of a format string, sorted.
    fn placeholders(text: &str) -> Vec<&str> {
        let mut found: Vec<&str> = text
            .split('{')
            .skip(1)
            .map(|part| part.split('}').next().unwrap())
            .collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn every_language_has_every_message_with_its_placeholders() {
        let samples = all_samples();
        assert!(samples.len() > 90, "{} samples", samples.len());
        for (index, (code, json)) in TRANSLATIONS.iter().enumerate() {
            let texts: HashMap<String, String> =
                serde_json::from_str(json).unwrap_or_else(|e| panic!("{code}: {e}"));
            for (message, english) in &samples {
                let (name, values) = message.parts();
                let text = texts
                    .get(name)
                    .unwrap_or_else(|| panic!("{code}: {name} is missing"));
                assert!(!text.trim().is_empty(), "{code}: {name} is empty");
                assert_ne!(text, english, "{code}: {name} is not translated");
                assert_eq!(placeholders(text), placeholders(english), "{code}: {name}");
                let shown = message.text_in(Lang(Some(index)));
                assert_eq!(Some(&shown), fill(text, &values).as_ref(), "{code}: {name}");
                for (_, value) in values {
                    assert!(shown.contains(&value.plain()), "{code}: {name}: {shown}");
                }
            }
            assert_eq!(texts.len(), samples.len(), "{code}: unknown messages");
        }
    }

    #[test]
    fn every_translation_file_is_listed() {
        let mut files: Vec<String> =
            std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/messages"))
                .unwrap()
                .filter_map(|entry| {
                    let name = entry.unwrap().file_name().into_string().unwrap();
                    name.strip_suffix(".json").map(str::to_owned)
                })
                .collect();
        files.sort_unstable();
        let listed: Vec<&str> = TRANSLATIONS.iter().map(|(code, _)| *code).collect();
        assert_eq!(files, listed);
    }

    #[test]
    fn a_value_is_never_read_as_a_placeholder() {
        let path = PathBuf::from("/a {b} {path:?}");
        let name = String::from("{path}");
        let values: [(&str, &dyn Value); 2] = [("path", &path), ("name", &name)];
        assert_eq!(
            fill("{name}: {path:?}, {path}", &values).unwrap(),
            "{path}: \"/a {b} {path:?}\", /a {b} {path:?}"
        );
        assert_eq!(fill("{other}", &values), None);
        assert_eq!(fill("{name", &values), None);
    }

    #[test]
    fn an_error_keeps_its_message_for_the_caller() {
        let e = err(Msg::GitConfigFailed {
            detail: "boom".into(),
        });
        assert!(matches!(message(&e), Some(Msg::GitConfigFailed { .. })));
        assert!(message(&io::Error::other("plain")).is_none());
    }
}
