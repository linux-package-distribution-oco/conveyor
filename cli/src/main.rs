//! `conveyor` - the package conveyor's command. `conveyor init-repo OWNER/NAME [now]` sets up a package
//! repository that calls the conveyor: the GitHub repository, its Pages and Actions settings, the
//! workflow and declaration, and its packaging key, certified by the author's own key.
//!
//! The invocation surface is declared once, in `contract.rs` (argenv); this file reads it and runs
//! the command. Exit status: 0 done (or, as a plan, nothing refused); 1 a step refused or stopped;
//! 2 the invocation is wrong or a step failed.

mod arch;
mod contract;
mod files;
mod gh;
mod gpg;
mod held;
mod init_repo;

use argenv_resolve::{lint, InputResolveExt, LintPolicy, Resolution, Severity};
use contract::{ArchStep, Command, Contract, KeyMode};
use std::path::PathBuf;
use std::process::ExitCode;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const ABOUT: &str = "Set up a package repository that calls the package conveyor: the GitHub repository, Pages built by Actions, Actions allowed to make pull requests, the workflow that calls publish.yml@v1 (or, with --shared SECTION, a shared repository with no package of its own: arch-repository.yml@v1), a packaging key (standalone, or certified by your own key), and the declaration naming it. Each step is checked first; without now nothing is changed.";

fn main() -> ExitCode {
    let resolved = resolve();
    if Contract::COMMAND.get_from(&resolved) == Some(Command::Arch)
        && !Contract::HELP.get_from(&resolved).unwrap_or(false)
    {
        let step = match arch_ask(&resolved) {
            Ok(step) => step,
            Err(e) => {
                eprintln!("conveyor: {e}");
                return ExitCode::from(2);
            }
        };
        return match arch_run(step) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("conveyor: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let ask = match request(&resolved) {
        Ok(Some(ask)) => ask,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("conveyor: {e}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = held::on_signals() {
        eprintln!("conveyor: {e}");
        return ExitCode::from(2);
    }
    match init_repo::run(&ask) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("conveyor: {e}");
            ExitCode::from(2)
        }
    }
}

/// One step of an Arch workflow, as `conveyor arch STEP` asked it.
enum ArchAsk {
    Repositories {
        into: PathBuf,
        text: String,
        under: PathBuf,
    },
    Artifact {
        tag: String,
    },
}

/// What `conveyor arch STEP` asks, decided once; an invocation that is not one is status 2.
fn arch_ask(r: &Resolution) -> Result<ArchAsk, String> {
    match Contract::ARCH_STEP.get_from(r) {
        Some(ArchStep::Repositories) => Ok(ArchAsk::Repositories {
            into: some(Contract::INTO.get_from(r))
                .map(PathBuf::from)
                .ok_or("arch repositories needs --into DIR")?,
            text: Contract::REPOSITORIES.get_from(r).unwrap_or_default(),
            under: some(Contract::RUNTIME_DIR.get_from(r))
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir),
        }),
        Some(ArchStep::Artifact) => Ok(ArchAsk::Artifact {
            tag: some(Contract::TAG.get_from(r)).ok_or("arch artifact needs TAG")?,
        }),
        None => Err("arch needs a step: repositories or artifact".into()),
    }
}

/// `conveyor arch STEP` run (arch.rs); what it refuses is status 1.
fn arch_run(step: ArchAsk) -> Result<(), String> {
    match step {
        ArchAsk::Repositories { into, text, under } => {
            arch::trust(&arch::read_repositories(&text)?, &into, &under)
        }
        ArchAsk::Artifact { tag } => {
            println!("{}", arch::artifact_name(&tag));
            Ok(())
        }
    }
}

/// Resolve argv and the environment; a finding that is an error ends the program with status 2.
fn resolve() -> Resolution {
    let records = Contract::records();
    let resolved = argenv_resolve::parse(&records);
    let policy = LintPolicy::default();
    let findings = lint(&records, &resolved);
    for f in &findings {
        let label = if policy.severity(f) == Severity::Error {
            "error"
        } else {
            "warning"
        };
        eprintln!("conveyor: {label}: {f}");
    }
    if findings
        .iter()
        .any(|f| policy.severity(f) == Severity::Error)
    {
        std::process::exit(2);
    }
    resolved
}

fn some(s: Option<String>) -> Option<String> {
    s.filter(|s| !s.is_empty())
}

/// The packaging key asked for: standalone, or certified by the key --certifier names.
fn key(r: &Resolution) -> Result<init_repo::Key, String> {
    let certifier = some(Contract::CERTIFIER.get_from(r)).map(|c| gpg::normal_fingerprint(&c));
    let certify_tool = some(Contract::CERTIFY_TOOL.get_from(r));
    let certifier_key = some(Contract::CERTIFIER_KEY.get_from(r));
    match Contract::KEY.get_from(r).unwrap_or(KeyMode::Standalone) {
        KeyMode::Standalone => {
            // the options of a certified key say the run meant one: refused, never ignored
            let given: Vec<&str> = [
                (certifier.is_some(), "--certifier (CONVEYOR_CERTIFIER)"),
                (
                    certify_tool.is_some(),
                    "--certify-tool (CONVEYOR_CERTIFY_TOOL)",
                ),
                (certifier_key.is_some(), "--certifier-key"),
            ]
            .into_iter()
            .filter_map(|(set, name)| set.then_some(name))
            .collect();
            if given.is_empty() {
                Ok(init_repo::Key::Standalone)
            } else {
                Err(format!(
                    "{} is for --key certified; a standalone key is certified by no one",
                    given.join(", ")
                ))
            }
        }
        KeyMode::Certified => {
            let certifier = certifier.ok_or(
                "--key certified needs --certifier FPR: the fingerprint of your key that certifies it",
            )?;
            if !gpg::is_fingerprint(&certifier) {
                return Err(format!(
                    "--certifier {certifier} is not a fingerprint (forty hexadecimal digits)"
                ));
            }
            let tool = match certify_tool {
                Some(t) => Some(init_repo::CertifyTool::Named(PathBuf::from(t))),
                None => some(Contract::HOME.get_from(r)).map(|h| {
                    init_repo::CertifyTool::Default(
                        PathBuf::from(h).join(contract::CERTIFY_TOOL_IN_HOME),
                    )
                }),
            };
            Ok(init_repo::Key::Certified { certifier, tool })
        }
    }
}

/// What the repository serves: one package (--package, the repository's NAME when none is given), or,
/// shared, the packages it takes under the section --shared names - never both.
fn serves(r: &Resolution, name: &str) -> Result<init_repo::Serves, String> {
    match (
        some(Contract::PACKAGE.get_from(r)),
        some(Contract::SHARED.get_from(r)),
    ) {
        (Some(_), Some(_)) => Err(
            "--package is for a repository of one package; a shared one (--shared) has none of its own"
                .into(),
        ),
        (None, Some(section)) if init_repo::is_section(&section) => {
            Ok(init_repo::Serves::Shared { section })
        }
        (None, Some(section)) => Err(format!(
            "--shared {section} is not a section of ours: lower-case letters, digits, . _ -, and none of pacman's or Arch's own (options, core, extra, multilib, ...)"
        )),
        (package, None) => Ok(init_repo::Serves::Package(
            package.unwrap_or_else(|| name.to_string()),
        )),
    }
}

/// What the person asked, decided once; None when it was --help or --version, already answered.
fn request(r: &Resolution) -> Result<Option<init_repo::Ask>, String> {
    if Contract::VERSION.get_from(r).unwrap_or(false) {
        println!("conveyor {VERSION}");
        return Ok(None);
    }
    if Contract::HELP.get_from(r).unwrap_or(false) || Contract::COMMAND.get_from(r).is_none() {
        print!("{}", contract::usage(ABOUT));
        return Ok(None);
    }
    let Some(Command::InitRepo) = Contract::COMMAND.get_from(r) else {
        return Err("unknown command".into());
    };
    let repository = some(Contract::REPOSITORY.get_from(r)).ok_or("init-repo needs OWNER/NAME")?;
    let (owner, name) = match repository.split_once('/') {
        Some((o, n)) if !o.is_empty() && !n.is_empty() && !n.contains('/') => {
            (o.to_string(), n.to_string())
        }
        _ => return Err(format!("{repository} is not OWNER/NAME")),
    };
    let key = key(r)?;
    let checkout = match some(Contract::CHECKOUT.get_from(r)) {
        Some(d) => PathBuf::from(d),
        None => std::env::current_dir()
            .map_err(|e| format!("cannot read the current folder: {e}"))?
            .join(&name),
    };
    let serves = serves(r, &name)?;
    Ok(Some(init_repo::Ask {
        now: Contract::NOW.get_from(r).as_deref() == Some("now"),
        description: some(Contract::DESCRIPTION.get_from(r)).unwrap_or_else(|| match &serves {
            init_repo::Serves::Package(_) => {
                format!("{name}: an Arch Linux package from a signed pacman repository")
            }
            init_repo::Serves::Shared { section } => format!(
                "[{section}]: a signed pacman repository of packages built and tested by their projects"
            ),
        }),
        serves,
        private: Contract::PRIVATE.get_from(r).unwrap_or(false),
        offline_copy: some(Contract::OFFLINE_COPY.get_from(r)).map(PathBuf::from),
        key,
        certifier_key: some(Contract::CERTIFIER_KEY.get_from(r)).map(PathBuf::from),
        gnupghome: some(Contract::GNUPGHOME.get_from(r)).map(PathBuf::from),
        uid: some(Contract::UID.get_from(r))
            .unwrap_or_else(|| format!("{owner}/{name} package repository")),
        expires: some(Contract::EXPIRES.get_from(r)).unwrap_or_else(|| "2y".into()),
        runtime_dir: some(Contract::RUNTIME_DIR.get_from(r))
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir),
        json: Contract::JSON.get_from(r).unwrap_or(false),
        checkout,
        owner,
        name,
    }))
}
