//! User-facing text in English (the default) and Brazilian Portuguese.
//!
//! `MAC_APFS_TOOL_LANG` picks the language: a value that starts with `pt`
//! (case-insensitive, so `pt`, `pt-BR`, `pt_BR`) selects Portuguese, anything
//! else or nothing selects English. `LANG` and `LC_*` are never read, so a
//! terminal's locale does not change what a script sees.
//!
//! Only human prose goes through here: error messages and the `reasons` text in
//! JSON. JSON keys, state and coverage values, and the progress stream's fields
//! are identifiers and stay as they are. Every message is a variant of `Msg`
//! declared with both texts, so none can exist in one language only.
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lang {
    En,
    Pt,
}

impl Lang {
    /// The language a `MAC_APFS_TOOL_LANG` value selects.
    pub(crate) fn parse(value: &OsStr) -> Lang {
        let value = value.as_encoded_bytes();
        if value.len() >= 2 && value[..2].eq_ignore_ascii_case(b"pt") {
            Lang::Pt
        } else {
            Lang::En
        }
    }
}

/// The language of this process, read once.
pub(crate) fn lang() -> Lang {
    static LANG: OnceLock<Lang> = OnceLock::new();
    *LANG.get_or_init(|| {
        std::env::var_os("MAC_APFS_TOOL_LANG").map_or(Lang::En, |v| Lang::parse(&v))
    })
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
    message(e).map_or_else(|| e.to_string(), |m| m.text_in(Lang::En))
}

/// A path as `Display` prints it, for the messages that do not quote it.
pub(crate) fn shown(path: &Path) -> String {
    path.display().to_string()
}

/// Sample values for the test that every message carries its values in both
/// languages.
#[cfg(test)]
trait Sample {
    fn sample(tag: &str) -> Self;
    fn marker(&self) -> String;
}

#[cfg(test)]
impl Sample for String {
    fn sample(tag: &str) -> Self {
        format!("s-{tag}")
    }
    fn marker(&self) -> String {
        self.clone()
    }
}

#[cfg(test)]
impl Sample for PathBuf {
    fn sample(tag: &str) -> Self {
        PathBuf::from(format!("/p-{tag}"))
    }
    fn marker(&self) -> String {
        self.display().to_string()
    }
}

#[cfg(test)]
impl Sample for usize {
    fn sample(tag: &str) -> Self {
        tag.bytes()
            .fold(7usize, |acc, b| (acc * 31 + usize::from(b)) % 90_000)
            + 10_000
    }
    fn marker(&self) -> String {
        self.to_string()
    }
}

// Each entry is `Name { field: Type, ... } => "English", "Português";`. Both
// texts are format strings over the fields, and a field that either text leaves
// out is an unused variable, which the build rejects.
macro_rules! messages {
    ($(
        $name:ident $({ $($field:ident : $ty:ty),+ $(,)? })? =>
            $en:literal, $pt:literal;
    )+) => {
        #[derive(Debug)]
        pub(crate) enum Msg {
            $( $name $({ $($field: $ty),+ })?, )+
        }

        impl Msg {
            /// The text in one language.
            pub(crate) fn text_in(&self, lang: Lang) -> String {
                match lang {
                    Lang::En => match self {
                        $( Msg::$name $({ $($field),+ })? => format!($en), )+
                    },
                    Lang::Pt => match self {
                        $( Msg::$name $({ $($field),+ })? => format!($pt), )+
                    },
                }
            }
        }

        /// Every message with sample values and the text of each value.
        #[cfg(test)]
        pub(crate) fn all_samples() -> Vec<(Msg, Vec<String>)> {
            vec![$({
                $( $( let $field = <$ty as Sample>::sample(stringify!($field)); )+ )?
                let values: Vec<String> = vec![$( $( Sample::marker(&$field) ),+ )?];
                (Msg::$name $({ $($field),+ })?, values)
            },)+]
        }
    };
}

messages! {
    // ---------------------------------------------------------------- repo.rs
    SelectRepositoryRoot =>
        "Select the root of the repository or of a worktree.",
        "Selecione a raiz do repositório ou de uma worktree.";
    InvalidWorktreeRecord =>
        "Invalid Git worktree record",
        "Registro de worktree do Git inválido";
    BareUnsupported =>
        "Bare repositories are not supported.",
        "Repositórios bare não são suportados.";
    InvalidWorktree { path: PathBuf } =>
        "Invalid worktree: {path:?}",
        "Worktree inválida: {path:?}";
    HooksPathCheckFailed =>
        "Could not check core.hooksPath",
        "Falha ao verificar core.hooksPath";
    WorktreeNotRegistered =>
        "Worktree is not registered.",
        "Worktree não registrada.";
    HooksPreserved =>
        "Custom or existing hooks were preserved. Nothing was changed.",
        "Hooks personalizados ou existentes preservados. Nenhuma alteração.";
    RemoveStaleHooks =>
        "Remove the old hooks before reinstalling.",
        "Remova os hooks antigos antes de reinstalar.";
    InvalidExecutablePath =>
        "Invalid executable path",
        "Caminho do executável inválido";
    UnexpectedMarker =>
        "Unexpected mac-apfs-tool marker",
        "Marcador inesperado do mac-apfs-tool";
    NotADirectory { path: PathBuf } =>
        "Not a directory: {path:?}",
        "Não é uma pasta: {path:?}";
    WorktreesChanged =>
        "The worktrees changed. Refresh the analysis before confirming.",
        "As worktrees mudaram. Atualize a análise antes de confirmar.";

    // ------------------------------------------------------------- copies.rs
    CopiesNeedRoots =>
        "Choose at least two copy roots.",
        "Escolha pelo menos duas raízes de cópias.";
    CopiesCanonicalRoot { path: PathBuf } =>
        "Use an absolute, canonical UTF-8 path for the copy root: {path:?}",
        "Use um caminho absoluto, canônico e em UTF-8 para a raiz da cópia: {path:?}";
    CopiesGitRoot { path: PathBuf } =>
        "The copy root contains a .git entry: {path:?}",
        "A raiz da cópia contém uma entrada .git: {path:?}";
    CopiesStoreRoot { path: PathBuf } =>
        "Choose a copy root outside version-control storage: {path:?}",
        "Escolha uma raiz de cópia fora do armazenamento de controle de versão: {path:?}";
    CopiesOverlap { path: PathBuf, other: PathBuf } =>
        "Copy roots must be distinct and cannot contain one another: {path:?}, {other:?}",
        "As raízes das cópias devem ser distintas e não podem conter umas às outras: {path:?}, {other:?}";
    CopiesChanged =>
        "The copy roots or their order changed. Run copies scan again before confirming.",
        "As raízes das cópias ou sua ordem mudaram. Execute copies scan novamente antes de confirmar.";

    // ------------------------------------------------------------ worktree.rs
    CommandFailed { command: String, status: String } =>
        "{command} returned {status}",
        "{command} retornou {status}";
    ExpectedDirectoryName =>
        "Expected a new directory name",
        "Informe o nome de um novo diretório";
    ChooseUnusedPath =>
        "Choose an unused path outside the source worktree",
        "Escolha um caminho não utilizado fora da worktree de origem";
    SameVolume =>
        "Source and destination must be on the same APFS volume",
        "A origem e o destino devem estar no mesmo volume APFS";
    RepoMustBeRoot =>
        "REPO must be a working tree root",
        "REPO deve ser a raiz de uma worktree";
    SparseCheckoutUnsupported =>
        "Sparse checkout is unsupported",
        "Sparse checkout não é suportado";
    WorktreeRetained { cause: String, path: PathBuf } =>
        "{cause}. Worktree retained at {path:?}. Inspect it with git worktree list before cleanup.",
        "{cause}. Worktree mantida em {path:?}. Inspecione-a com git worktree list antes de limpar.";

    // --------------------------------------------------------------- apfs.rs
    NotLocalFile { path: PathBuf } =>
        "Not a local regular file: {path:?}",
        "Não é um arquivo local comum: {path:?}";
    CloneIdsUnavailable =>
        "APFS clone IDs unavailable",
        "IDs de clone APFS indisponíveis";

    // ---------------------------------------------------------------- scan.rs
    FileChangedDuringScan { path: PathBuf } =>
        "File changed during scan: {path:?}",
        "Arquivo mudou durante a análise: {path:?}";
    ByteComparisonDisagrees =>
        "Byte comparison disagrees with hash",
        "A comparação de bytes diverge do hash";
    CloneChanged =>
        "Clone content or metadata changed",
        "O conteúdo ou os metadados do clone mudaram";
    TargetChangedBeforeExchange =>
        "Target changed before exchange",
        "O alvo mudou antes da troca";
    UnexpectedProcessInfo =>
        "Unexpected process information from macOS",
        "O macOS retornou informações inesperadas sobre os processos";
    CannotCheckWriters { cause: String } =>
        "Could not check for writers ({cause})",
        "Não foi possível verificar se há processos com acesso de escrita ({cause})";
    CannotSettleExchange =>
        "A file changed or is still held for writing. Both versions were kept",
        "Um arquivo mudou ou ainda está aberto para escrita. As duas versões foram mantidas";
    MoreUnsettled { first: String, pairs: usize, stages: String } =>
        "{first} {pairs} more files are in the same state. Their versions are in {stages}",
        "{first} Outros {pairs} arquivos estão na mesma situação. As versões deles estão em {stages}";
    StoppedOnRequest =>
        "Stopped on request. The exchanges already made were finished",
        "Interrompido a pedido. As trocas já feitas foram concluídas";
    ExchangeErrors { first: String, second: String } =>
        "{first} An additional exchange failed. {second}",
        "{first} Outra troca falhou. {second}";
    ExpectedDirectoryNotSymlink =>
        "Expected a directory, not a symlink",
        "Esperava um diretório, não um link simbólico";
    ChooseInactiveDirectory =>
        "Choose a specific inactive data directory",
        "Escolha um diretório de dados específico e inativo";
    InspectPreviousExchange { path: PathBuf } =>
        "Inspect the previous exchange at {path:?} before continuing",
        "Inspecione a troca anterior em {path:?} antes de continuar";
    StoppedAt { cause: String, path: PathBuf, stage: PathBuf } =>
        "{cause}. Stopped at {path:?}. Inspect both the target and {stage:?} before continuing.",
        "{cause}. Interrompido em {path:?}. Inspecione o alvo e {stage:?} antes de continuar.";
    Scanning { root: PathBuf } =>
        "Scanning {root:?} (read-only)",
        "Analisando {root:?} (somente leitura)";
    ScanComplete { secs: String } =>
        "Scan complete in {secs}s",
        "Análise concluída em {secs}s";
    InventoryComplete { files: usize, skipped: usize } =>
        "Inventory complete  files={files} skipped={skipped}  Grouping by size",
        "Inventário concluído  files={files} skipped={skipped}  Agrupando por tamanho";
    ComparingStarted { candidates: usize } =>
        "Checking APFS clones and comparing contents  same_size_files={candidates}",
        "Verificando clones APFS e comparando o conteúdo  same_size_files={candidates}";
    TreeChangedRetrying { cause: String } =>
        "Tree changed during scan, retrying next interval ({cause})",
        "A árvore mudou durante a análise, tentando de novo no próximo intervalo ({cause})";

    // -------------------------------------------------------------- global.rs
    HomeNotSet =>
        "HOME is not set",
        "HOME não está definido";
    DataDirNotAbsolute =>
        "The data directory must be an absolute path",
        "O diretório de dados deve ser um caminho absoluto";
    DataDirNotOwned =>
        "The data directory is not owned by you",
        "O diretório de dados não é um diretório seu";
    UnsafeFileType { path: PathBuf } =>
        "Unsafe file type: {path:?}",
        "Tipo de arquivo inseguro: {path:?}";
    FileTooLarge { path: PathBuf } =>
        "File is larger than expected: {path:?}",
        "Arquivo maior que o esperado: {path:?}";
    OtherOperation =>
        "Another operation is in progress",
        "Outra operação está em andamento";
    InvalidHookIdFile =>
        "The hook id file is not valid",
        "O arquivo do id do hook não é válido";
    GitConfigFailed { detail: String } =>
        "git config failed: {detail}",
        "git config falhou: {detail}";
    GitConfigTargetNotRegular { path: PathBuf } =>
        "The Git config target is not a regular file: {path:?}. Nothing was changed.",
        "O alvo da configuração do Git não é um arquivo comum: {path:?}. Nenhuma alteração.";
    DestinationChanged { expected: PathBuf, now: PathBuf } =>
        "The Git config destination changed: expected {expected:?}, now {now:?}. Nothing was changed.",
        "O destino da configuração do Git mudou: esperado {expected:?}, agora {now:?}. Nenhuma alteração.";
    TargetChanged { expected: PathBuf, now: PathBuf } =>
        "The Git config target changed: expected {expected:?}, now {now:?}. Nothing was changed.",
        "O alvo da configuração do Git mudou: esperado {expected:?}, agora {now:?}. Nenhuma alteração.";
    TargetChangedDuringOperation { expected: PathBuf, now: PathBuf } =>
        "The Git config target changed during the operation: expected {expected:?}, now {now:?}. No change can be relied on.",
        "O alvo da configuração do Git mudou durante a operação: esperado {expected:?}, agora {now:?}. Nenhuma alteração confiável.";
    ConfigFileReplacedDuringOperation { path: PathBuf } =>
        "The Git config file was replaced during the operation: {path:?}. No change can be relied on.",
        "O arquivo de configuração do Git foi substituído durante a operação: {path:?}. Nenhuma alteração confiável.";
    InvalidFileName =>
        "Invalid file name",
        "Nome de arquivo inválido";
    TargetNoLongerRegular =>
        "The Git config target is no longer a regular file. No change can be relied on.",
        "O alvo da configuração do Git deixou de ser um arquivo comum. Nenhuma alteração confiável.";
    ConfigFileReplaced =>
        "The Git config file was replaced during the operation. Nothing was changed.",
        "O arquivo de configuração do Git foi substituído durante a operação. Nenhuma alteração.";
    InvalidConfigPath { path: PathBuf } =>
        "Invalid config path: {path:?}",
        "Caminho de configuração inválido: {path:?}";
    ConfigDropsKeys =>
        "The new Git config does not preserve the existing keys. Nothing was changed.",
        "A nova configuração do Git não preserva as chaves existentes. Nenhuma alteração.";
    ConfigLockHeld { lock: String, file: PathBuf } =>
        "Another operation is in progress: {lock} exists, Git may be editing {file:?}. Nothing was changed.",
        "Outra operação está em andamento: {lock} existe, o Git pode estar editando {file:?}. Nenhuma alteração.";
    ConfigTooLarge { file: PathBuf } =>
        "Config file is larger than expected: {file:?}",
        "Arquivo de configuração maior que o esperado: {file:?}";
    ConfigLockHeldOnUndo { lock: String, file: PathBuf } =>
        "Another operation is in progress: {lock} exists, Git may be editing {file:?}.",
        "Outra operação está em andamento: {lock} existe, o Git pode estar editando {file:?}.";
    ChangedAfterOurEdit { file: PathBuf } =>
        "The file {file:?} changed after our edit and was left as it is.",
        "O arquivo {file:?} mudou depois da nossa alteração e foi deixado como está.";
    AliasIsFragment =>
        "The Git config destination is the hook fragment or is inside the mac-apfs-tool data directory",
        "O destino da configuração do Git é o fragmento do hook ou está no diretório de dados do mac-apfs-tool";
    AliasLinksFragment =>
        "The Git config destination is a link to the hook fragment",
        "O destino da configuração do Git é um link para o fragmento do hook";
    Unchanged { reason: String } =>
        "{reason}. Nothing was changed.",
        "{reason}. Nenhuma alteração.";
    ForeignNotRegular =>
        "it is not a regular file with a single link",
        "não é um arquivo comum com um único link";
    ForeignUnreadable =>
        "it cannot be read safely",
        "não pode ser lido com segurança";
    ForeignNotOurs =>
        "it was not written by mac-apfs-tool",
        "não foi escrito pelo mac-apfs-tool";
    FragmentForeignRefused { why: String } =>
        "The fragment path holds a file that mac-apfs-tool did not write ({why}). Nothing was changed.",
        "O caminho do fragmento contém um arquivo que o mac-apfs-tool não escreveu ({why}). Nenhuma alteração.";
    FragmentForeignConflict { why: String } =>
        "The fragment path holds a file that mac-apfs-tool did not write ({why})",
        "O caminho do fragmento contém um arquivo que o mac-apfs-tool não escreveu ({why})";
    IncludeAppearsTwice =>
        "The fragment include appears more than once",
        "O include do fragmento aparece mais de uma vez";
    OtherIncludeEntry { target: String } =>
        "Another include or includeIf entry in {target} points to the fragment. Remove it manually",
        "Outra entrada include ou includeIf em {target} aponta para o fragmento. Remova-a manualmente";
    FragmentReachedUnreadable =>
        "The fragment is reached through another included file and Git cannot read it",
        "O fragmento é alcançado por outro arquivo incluído e o Git não consegue lê-lo";
    GitCannotReadFragment { detail: String } =>
        "Git cannot read the fragment: {detail}",
        "O Git não consegue ler o fragmento: {detail}";
    GitCannotReadGlobal { detail: String } =>
        "Git cannot read the global config: {detail}",
        "O Git não consegue ler a configuração global: {detail}";
    LegacyHook { name: String, origin: String, key: String } =>
        "A hook named {name}, from an earlier version, is configured in {origin} ({key})",
        "Um hook chamado {name}, de uma versão anterior, está configurado em {origin} ({key})";
    ForeignKey { key: String, origin: String } =>
        "Third-party key {key} in {origin}",
        "Chave de terceiros {key} em {origin}";
    FragmentIncludedByManyRoutes =>
        "The fragment is included more than once, through more than one path",
        "O fragmento é incluído mais de uma vez, por mais de um caminho";
    FragmentReachedByOther =>
        "The fragment is reached through another included file",
        "O fragmento é alcançado por outro arquivo incluído";
    FragmentStale =>
        "The fragment is missing or differs from what this executable writes",
        "O fragmento está ausente ou difere do que este executável escreve";
    GitRejectsNamedHooks =>
        "Git does not accept named hooks in the config",
        "o git não aceita hooks nomeados na configuração";
    GitSkipsNamedHooks =>
        "Git does not run named hooks from the config",
        "o git não executa hooks nomeados da configuração";
    GitUnusable { detail: String } =>
        "Could not use git: {detail}",
        "não foi possível usar o git: {detail}";
    CannotCreateHookId =>
        "Could not create the hook id",
        "Não foi possível criar o id do hook";
    CannotInstall { state: String, reasons: String } =>
        "Cannot install the global hook ({state}): {reasons}. Nothing was changed.",
        "Não é possível instalar o hook global ({state}): {reasons}. Nenhuma alteração.";
    HookStateAfterInstall { state: String, reasons: String } =>
        "The global hook is {state} after installation: {reasons}",
        "O hook global está {state} após a instalação: {reasons}";
    UndoFailed { failure: String, target: String, cause: String } =>
        "{failure} Could not undo the change in {target}: {cause}",
        "{failure} Não foi possível desfazer a alteração em {target}: {cause}";
    FragmentReachedRemoveManually =>
        "The fragment is reached through another included file. Remove that include manually.",
        "O fragmento é alcançado por outro arquivo incluído. Remova esse include manualmente.";
    IncludeNotOurBlock { target: String } =>
        "The fragment include in {target} is not the block written by mac-apfs-tool (conflict). Remove the include manually. Nothing was changed.",
        "O include do fragmento em {target} não é o bloco escrito pelo mac-apfs-tool (conflict). Remova o include manualmente. Nenhuma alteração.";
    IncludeStillPresent =>
        "The fragment include is still present",
        "O include do fragmento ainda está presente";
    HookFileKept =>
        "The hook file does not belong to the app and was kept.",
        "O arquivo do hook não é do app e foi mantido.";
    NotInstalledUnchanged =>
        "The global hook is not installed. Nothing was changed.",
        "O hook global não está instalado. Nenhuma alteração.";
    NotInstalledNothingRegistered =>
        "The global hook is not installed. Nothing was registered.",
        "O hook global não está instalado. Nada foi registrado.";
    ExclusionFileNotOurs { path: PathBuf } =>
        "The exclusion file {path:?} was not written by mac-apfs-tool (conflict). Nothing was changed.",
        "O arquivo de exclusão {path:?} não foi escrito pelo mac-apfs-tool (conflict). Nenhuma alteração.";
    LocalConfigChanged =>
        "The repository's local config changed during the operation. Nothing was changed.",
        "A configuração local do repositório mudou durante a operação. Nenhuma alteração.";
    LocalSettingKeepsHook =>
        "A local setting keeps the hook active in this repository. Nothing was changed.",
        "Uma configuração local mantém o hook ativo neste repositório. Nenhuma alteração.";
    ExclusionUnverified =>
        "Could not confirm that the exclusion applies to this repository. Nothing was changed.",
        "Não foi possível confirmar que a exclusão vale neste repositório. Nenhuma alteração.";
    ExcludeUndoFailed { message: String, cause: String } =>
        "{message} Could not undo the include: {cause}",
        "{message} Não foi possível desfazer o include: {cause}";
    ExclusionNotRemovable { path: String, config: String } =>
        "The exclusion include could not be removed completely. Remove the include of {path} from {config} manually. Nothing was changed.",
        "O include de exclusão não pôde ser removido por inteiro. Remova manualmente o include de {path} em {config}. Nenhuma alteração.";
    ExclusionIncludeReturned { config: String, path: String } =>
        "The exclusion include came back in {config} during the operation (another change). Remove the include of {path} manually.",
        "O include de exclusão voltou a {config} durante a operação (outra alteração). Remova manualmente o include de {path}.";
    UnexpectedGitDirFile =>
        "Unexpected Git directory file",
        "Arquivo de diretório Git inesperado";
    UnexpectedDotGit =>
        "Unexpected .git file",
        "Arquivo .git inesperado";
    QueueBusy =>
        "The discovery queue is busy",
        "A fila de descoberta está ocupada";
    QueueTooLarge =>
        "The discovery queue is larger than expected",
        "A fila de descoberta é maior que o esperado";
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

    #[test]
    fn pt_selects_portuguese_in_any_case_and_spelling() {
        for value in ["pt", "PT", "Pt", "pt-BR", "pt_BR", "PT_br", "pt_BR.UTF-8"] {
            assert_eq!(Lang::parse(OsStr::new(value)), Lang::Pt, "{value}");
        }
    }

    #[test]
    fn anything_else_is_english() {
        for value in ["", "en", "en_US", "fr", "p", "xpt", "português", "C"] {
            assert_eq!(Lang::parse(OsStr::new(value)), Lang::En, "{value}");
        }
    }

    #[test]
    fn every_message_carries_the_same_values_in_both_languages() {
        let samples = all_samples();
        assert!(samples.len() > 90, "{} samples", samples.len());
        for (message, values) in &samples {
            for lang in [Lang::En, Lang::Pt] {
                let text = message.text_in(lang);
                assert!(!text.is_empty(), "{message:?}");
                for value in values {
                    assert!(
                        text.contains(value.as_str()),
                        "{lang:?} text of {message:?} lacks {value}: {text}"
                    );
                }
            }
        }
    }

    #[test]
    fn no_message_is_left_untranslated() {
        for (message, _) in all_samples() {
            assert_ne!(
                message.text_in(Lang::En),
                message.text_in(Lang::Pt),
                "{message:?}"
            );
        }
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
