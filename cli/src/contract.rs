//! The conveyor command's invocation surface, declared once with argenv: its commands, their
//! arguments and the environment it reads. The parser and `--help` come from this.
//!
//! ```text
//!   conveyor init-repo OWNER/NAME [now] [--checkout DIR] [--package NAME] [--description TEXT] [--private]
//!                      [--offline-copy FILE] [--certifier FPR] [--certifier-key FILE] [--uid TEXT] [--expires WHEN] [--json]
//!   conveyor --help | --version
//! ```

use argenv_resolve::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
pub enum Command {
    #[serde(rename = "init-repo")]
    InitRepo,
}

impl Command {
    pub const TOKENS: &'static [&'static str] = &["init-repo"];
}

impl FromRaw for Command {
    fn from_raw(s: &str) -> Option<Command> {
        match s.trim() {
            "init-repo" => Some(Command::InitRepo),
            _ => None,
        }
    }
}

/// The author's primary key: the one that certifies every packaging key unless another is named.
pub const AUTHOR_PRIMARY: &str = "BE108B810C249539A73700B0B81624403236590D";

contract! {
    COMMAND: Command = Input {
        key: "command",
        ty: Type::Enum,
        allowed: Command::TOKENS,
        arg: Some(Arg::positional(0)),
        summary: "What to do: init-repo sets up a package repository that calls the conveyor.",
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

    CERTIFIER: String, Command = Input {
        key: "certifier",
        ty: Type::String,
        default: Some(String::new()),
        subcommands: &[Command::InitRepo],
        env: Some(Env::new("CONVEYOR_CERTIFIER")),
        arg: Some(Arg { value_name: "FPR", ..Arg::long("certifier") }),
        summary: "The fingerprint of the key that certifies the packaging key (the author's primary, BE10 8B81 0C24 9539 A737 00B0 B816 2440 3236 590D, when none is given). Only its public half is read.",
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
    let mut out = format!("Usage: conveyor init-repo OWNER/NAME [now] [OPTIONS]\n\n{about}\n");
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
    fn without_now_it_is_a_plan() {
        let r = resolve(&["init-repo", "grenudi/x"], &[]);
        assert_eq!(Contract::NOW.get_from(&r), None);
    }
}
