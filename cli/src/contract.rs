//! The conveyor command's invocation surface, declared once with argenv: its commands, their
//! arguments and the environment it reads. The parser and `--help` come from this.
//!
//! ```text
//!   conveyor init-repo OWNER/NAME [now] [--checkout DIR] [--package NAME | --shared SECTION] [--description TEXT] [--private]
//!                      [--offline-copy FILE] [--key standalone|certified] [--certifier FPR] [--certify-tool FILE] [--certifier-key FILE] [--uid TEXT] [--expires WHEN] [--json]
//!   conveyor arch repositories --into DIR      (REPOSITORIES from the environment)
//!   conveyor arch artifact TAG
//!   conveyor --help | --version
//! ```

use argenv_resolve::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
pub enum Command {
    #[serde(rename = "init-repo")]
    InitRepo,
    #[serde(rename = "arch")]
    Arch,
}

impl Command {
    pub const TOKENS: &'static [&'static str] = &["init-repo", "arch"];
}

impl FromRaw for Command {
    fn from_raw(s: &str) -> Option<Command> {
        match s.trim() {
            "init-repo" => Some(Command::InitRepo),
            "arch" => Some(Command::Arch),
            _ => None,
        }
    }
}

/// A step of an Arch workflow, run by `conveyor arch STEP` (arch.rs).
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArchStep {
    /// arch-release.yml: the repositories a package's depends come from, checked and their keys fetched.
    Repositories,
    /// arch-release.yml: the artifact name for a release, from its tag.
    Artifact,
}

impl ArchStep {
    pub const TOKENS: &'static [&'static str] = &["repositories", "artifact"];
}

impl FromRaw for ArchStep {
    fn from_raw(s: &str) -> Option<ArchStep> {
        match s.trim() {
            "repositories" => Some(ArchStep::Repositories),
            "artifact" => Some(ArchStep::Artifact),
            _ => None,
        }
    }
}

/// What the packaging key's trust rests on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyMode {
    /// A plain key: its trust root is the fingerprint the project publishes. Nothing waits on a person.
    Standalone,
    /// A key certified by the person's own key (--certifier): the command waits for the certification.
    Certified,
}

impl KeyMode {
    pub const TOKENS: &'static [&'static str] = &["standalone", "certified"];

    /// The mode's one name, as it is written on the command line and shown.
    pub fn as_str(self) -> &'static str {
        match self {
            KeyMode::Standalone => Self::TOKENS[0],
            KeyMode::Certified => Self::TOKENS[1],
        }
    }
}

impl FromRaw for KeyMode {
    fn from_raw(s: &str) -> Option<KeyMode> {
        [KeyMode::Standalone, KeyMode::Certified]
            .into_iter()
            .find(|m| m.as_str() == s.trim())
    }
}

/// Where the person's certify tool is looked for, under their home, when --certify-tool is not given.
pub const CERTIFY_TOOL_IN_HOME: &str = "signing-tools/kernel-signing.sh";

contract! {
    COMMAND: Command = Input {
        key: "command",
        ty: Type::Enum,
        allowed: Command::TOKENS,
        arg: Some(Arg::positional(0)),
        summary: "What to do: init-repo sets up a package repository that calls the conveyor; arch runs a step of an Arch workflow.",
        ..Input::EMPTY
    };

    ARCH_STEP: ArchStep, Command = Input {
        key: "arch_step",
        ty: Type::Enum,
        allowed: ArchStep::TOKENS,
        subcommands: &[Command::Arch],
        arg: Some(Arg { value_name: "STEP", ..Arg::positional(0) }),
        summary: "The step of an Arch workflow: repositories (arch-release.yml: the repositories a package's depends come from, checked, their keys fetched into --into) or artifact (arch-release.yml: the artifact name for TAG).",
        ..Input::EMPTY
    };

    TAG: String, Command = Input {
        key: "tag",
        ty: Type::String,
        subcommands: &[Command::Arch],
        arg: Some(Arg { value_name: "TAG", ..Arg::positional(1) }),
        summary: "arch artifact: the release tag the artifact is named after.",
        ..Input::EMPTY
    };

    INTO: String, Command = Input {
        key: "into",
        ty: Type::String,
        subcommands: &[Command::Arch],
        arg: Some(Arg { value_name: "DIR", ..Arg::long("into") }),
        summary: "arch repositories: the folder each key, fingerprints and pacman.conf are written into (made if it is not there; left empty when no repository is declared).",
        ..Input::EMPTY
    };

    REPOSITORIES: String, Command = Input {
        key: "repositories",
        ty: Type::String,
        subcommands: &[Command::Arch],
        env: Some(Env::new("REPOSITORIES")),
        summary: "arch repositories: the pacman repositories a package's depends come from beside Arch's own, as TOML - one [[repository]] each with name, server, fingerprint and key (arch-release.yml's input). Blank or unset: none.",
        ..Input::EMPTY
    };

    REPOSITORY: String, Command = Input {
        key: "repository",
        ty: Type::String,
        subcommands: &[Command::InitRepo],
        arg: Some(Arg { value_name: "OWNER/NAME", ..Arg::positional(0) }),
        summary: "The GitHub repository to set up, as OWNER/NAME.",
        ..Input::EMPTY
    };

    NOW: String, Command = Input {
        key: "now",
        ty: Type::Enum,
        allowed: &["now"],
        subcommands: &[Command::InitRepo],
        arg: Some(Arg { value_name: "now", ..Arg::positional(1) }),
        summary: "Do it now: without it every step is checked and shown, and nothing is changed.",
        ..Input::EMPTY
    };

    CHECKOUT: String, Command = Input {
        key: "checkout",
        ty: Type::String,
        subcommands: &[Command::InitRepo],
        arg: Some(Arg { value_name: "DIR", ..Arg::long("checkout") }),
        summary: "The repository's clone the files are written into (./NAME when none is given; cloned there if it is not yet).",
        ..Input::EMPTY
    };

    PACKAGE: String, Command = Input {
        key: "package",
        ty: Type::String,
        subcommands: &[Command::InitRepo],
        arg: Some(Arg { value_name: "NAME", ..Arg::long("package") }),
        summary: "The package's name in a new declaration (the repository's NAME when none is given).",
        ..Input::EMPTY
    };

    SHARED: String, Command = Input {
        key: "shared",
        ty: Type::String,
        subcommands: &[Command::InitRepo],
        arg: Some(Arg { value_name: "SECTION", ..Arg::long("shared") }),
        summary: "A shared Arch repository, with no package of its own: it takes the packages projects attach to their releases (arch-release.yml), signs and serves them under the pacman section SECTION (arch-repository.yml@v1). Not with --package.",
        ..Input::EMPTY
    };

    DESCRIPTION: String, Command = Input {
        key: "description",
        ty: Type::String,
        subcommands: &[Command::InitRepo],
        arg: Some(Arg { value_name: "TEXT", ..Arg::long("description") }),
        summary: "A new repository's description on GitHub.",
        ..Input::EMPTY
    };

    PRIVATE: bool, Command = Input {
        key: "private",
        ty: Type::Bool,
        default: Some(false),
        subcommands: &[Command::InitRepo],
        arg: Some(Arg::long("private")),
        summary: "The repository is private (public when not given); an existing one must already be so.",
        ..Input::EMPTY
    };

    OFFLINE_COPY: String, Command = Input {
        key: "offline_copy",
        ty: Type::String,
        subcommands: &[Command::InitRepo],
        arg: Some(Arg { value_name: "FILE", ..Arg::long("offline-copy") }),
        summary: "Where the packaging key's private half is kept offline, written mode 600; must not exist, nor be inside the checkout. Needed when a key is made.",
        ..Input::EMPTY
    };

    KEY: KeyMode, Command = Input {
        key: "key",
        ty: Type::Enum,
        allowed: KeyMode::TOKENS,
        default: Some(KeyMode::Standalone),
        subcommands: &[Command::InitRepo],
        env: Some(Env::new("CONVEYOR_KEY")),
        arg: Some(Arg { value_name: "MODE", ..Arg::long("key") }),
        summary: "The packaging key: standalone (a plain key, its trust the published fingerprint; nothing waits) or certified (certified by your own key, --certifier; the command waits for it). standalone when none is given.",
        ..Input::EMPTY
    };

    CERTIFIER: String, Command = Input {
        key: "certifier",
        ty: Type::String,
        subcommands: &[Command::InitRepo],
        env: Some(Env::new("CONVEYOR_CERTIFIER")),
        arg: Some(Arg { value_name: "FPR", ..Arg::long("certifier") }),
        summary: "--key certified: the fingerprint of your key that certifies the packaging key (needed; only its public half is read).",
        ..Input::EMPTY
    };

    CERTIFIER_KEY: String, Command = Input {
        key: "certifier_key",
        ty: Type::String,
        subcommands: &[Command::InitRepo],
        arg: Some(Arg { value_name: "FILE", ..Arg::long("certifier-key") }),
        summary: "A file holding the certifier's public key (taken from the gpg keyring of GNUPGHOME when none is given).",
        ..Input::EMPTY
    };

    CERTIFY_TOOL: String, Command = Input {
        key: "certify_tool",
        ty: Type::String,
        subcommands: &[Command::InitRepo],
        env: Some(Env::new("CONVEYOR_CERTIFY_TOOL")),
        arg: Some(Arg { value_name: "FILE", ..Arg::long("certify-tool") }),
        summary: "--key certified: the script that certifies a key with your offline key, run as `bash FILE certify FPR KEYFILE` and writing the certified key back over KEYFILE (~/signing-tools/kernel-signing.sh when none is given). When it is there, the wait names it; otherwise the wait prints plain gpg lines, for a key held in gpg.",
        ..Input::EMPTY
    };

    HOME: String = Input {
        key: "home",
        ty: Type::String,
        env: Some(Env::new("HOME")),
        summary: "Your home: where the certify tool is looked for when --certify-tool is not given.",
        ..Input::EMPTY
    };

    GNUPGHOME: String = Input {
        key: "gnupghome",
        ty: Type::String,
        env: Some(Env::new("GNUPGHOME")),
        summary: "The person's gpg home, read only for the certifier's public key; the packaging key is made in a throwaway home of its own.",
        ..Input::EMPTY
    };

    UID: String, Command = Input {
        key: "uid",
        ty: Type::String,
        subcommands: &[Command::InitRepo],
        arg: Some(Arg { value_name: "TEXT", ..Arg::long("uid") }),
        summary: "The packaging key's user id (\"OWNER/NAME package repository\" when none is given).",
        ..Input::EMPTY
    };

    EXPIRES: String, Command = Input {
        key: "expires",
        ty: Type::String,
        default: Some(String::new()),
        subcommands: &[Command::InitRepo],
        arg: Some(Arg { value_name: "WHEN", ..Arg::long("expires") }),
        summary: "When the packaging key expires, as gpg reads it (2y when none is given).",
        ..Input::EMPTY
    };

    RUNTIME_DIR: String = Input {
        key: "runtime_dir",
        ty: Type::String,
        env: Some(Env::new("XDG_RUNTIME_DIR")),
        summary: "Where the throwaway gpg home is made (memory-backed on most systems; the system's temporary folder when unset).",
        ..Input::EMPTY
    };

    JSON: bool, Command = Input {
        key: "json",
        ty: Type::Bool,
        default: Some(false),
        subcommands: &[Command::InitRepo],
        arg: Some(Arg::long("json")),
        summary: "Print the plan as JSON: every step with its state and what it says.",
        ..Input::EMPTY
    };

    HELP: bool = Input {
        key: "help",
        ty: Type::Bool,
        default: Some(false),
        arg: Some(Arg { short: Some('h'), ..Arg::long("help") }),
        summary: "Print this usage and stop.",
        ..Input::EMPTY
    };

    VERSION: bool = Input {
        key: "version",
        ty: Type::Bool,
        default: Some(false),
        arg: Some(Arg { short: Some('V'), ..Arg::long("version") }),
        summary: "Print the version and stop.",
        ..Input::EMPTY
    };
}

/// The usage `--help` prints, read from the declaration above.
pub fn usage(about: &str) -> String {
    let mut out = format!(
        "Usage: conveyor init-repo OWNER/NAME [now] [OPTIONS]\n       conveyor arch repositories --into DIR\n       conveyor arch artifact TAG\n\n{about}\n"
    );
    let mut args = String::new();
    let mut envs = String::new();
    for r in &Contract::records() {
        let summary = r.summary.clone().unwrap_or_default();
        let sig = r.usage();
        if !sig.is_empty() {
            args.push_str(&format!("  {sig:<22} {summary}\n"));
        }
        for e in r.env_names() {
            envs.push_str(&format!("  {e:<22} {summary}\n"));
        }
    }
    out.push_str(&format!("\nArguments:\n{args}\nEnvironment:\n{envs}"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn resolve(args: &[&str], env: &[(&str, &str)]) -> Resolution {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let env: BTreeMap<String, String> = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Invocation {
            args: &args,
            env: &env,
        }
        .resolve(&Contract::records())
    }

    #[test]
    fn the_declaration_holds() {
        assert!(
            Contract::problems().is_empty(),
            "{:#?}",
            Contract::problems()
        );
    }

    #[test]
    fn init_repo_reads_its_repository_now_and_flags() {
        let r = resolve(
            &[
                "init-repo",
                "grenudi/osctrl-arch",
                "now",
                "--checkout",
                "/c",
                "--private",
            ],
            &[("CONVEYOR_CERTIFIER", "ABCD")],
        );
        assert_eq!(Contract::COMMAND.get_from(&r), Some(Command::InitRepo));
        assert_eq!(
            Contract::REPOSITORY.get_from(&r).as_deref(),
            Some("grenudi/osctrl-arch")
        );
        assert_eq!(Contract::NOW.get_from(&r).as_deref(), Some("now"));
        assert_eq!(Contract::CHECKOUT.get_from(&r).as_deref(), Some("/c"));
        assert_eq!(Contract::PRIVATE.get_from(&r), Some(true));
        assert_eq!(Contract::CERTIFIER.get_from(&r).as_deref(), Some("ABCD"));
    }

    #[test]
    fn the_key_is_standalone_unless_certified_is_asked() {
        let r = resolve(&["init-repo", "grenudi/x"], &[]);
        assert_eq!(Contract::KEY.get_from(&r), Some(KeyMode::Standalone));
        let r = resolve(&["init-repo", "grenudi/x", "--key", "certified"], &[]);
        assert_eq!(Contract::KEY.get_from(&r), Some(KeyMode::Certified));
        let r = resolve(
            &["init-repo", "grenudi/x"],
            &[("CONVEYOR_KEY", "certified")],
        );
        assert_eq!(Contract::KEY.get_from(&r), Some(KeyMode::Certified));
    }

    #[test]
    fn arch_reads_its_step_tag_folder_and_repositories() {
        let r = resolve(
            &["arch", "repositories", "--into", "/r"],
            &[("REPOSITORIES", "[[repository]]")],
        );
        assert_eq!(Contract::COMMAND.get_from(&r), Some(Command::Arch));
        assert_eq!(
            Contract::ARCH_STEP.get_from(&r),
            Some(ArchStep::Repositories)
        );
        assert_eq!(Contract::INTO.get_from(&r).as_deref(), Some("/r"));
        assert_eq!(
            Contract::REPOSITORIES.get_from(&r).as_deref(),
            Some("[[repository]]")
        );
        let r = resolve(&["arch", "artifact", "nil-v1"], &[]);
        assert_eq!(Contract::ARCH_STEP.get_from(&r), Some(ArchStep::Artifact));
        assert_eq!(Contract::TAG.get_from(&r).as_deref(), Some("nil-v1"));
    }

    #[test]
    fn without_now_it_is_a_plan() {
        let r = resolve(&["init-repo", "grenudi/x"], &[]);
        assert_eq!(Contract::NOW.get_from(&r), None);
    }
}
