//! `conveyor init-repo OWNER/NAME [now]`: set up a package repository that calls the conveyor.
//!
//! Every step is checked first, and the whole plan shown; a step whose check refuses stops it all
//! before anything is changed. Without `now` that is the end: nothing is changed. With `now` each
//! step still to do is done, in order, and checked again - a step that does not read back done stops
//! the run.

use crate::contract::KeyMode;
use crate::files::{self, Caller, Declared};
use crate::gh::{Gh, Pages};
use crate::gpg::{self, Throwaway};
use crate::held::Held;
use serde::Serialize;
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// What the person asked, already decided.
pub struct Ask {
    pub owner: String,
    pub name: String,
    pub now: bool,
    pub checkout: PathBuf,
    pub serves: Serves,
    pub description: String,
    pub private: bool,
    pub offline_copy: Option<PathBuf>,
    pub key: Key,
    pub certifier_key: Option<PathBuf>,
    pub gnupghome: Option<PathBuf>,
    pub uid: String,
    pub expires: String,
    pub runtime_dir: PathBuf,
    pub json: bool,
}

impl Ask {
    fn repo(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
    fn key_file(&self) -> PathBuf {
        self.checkout.join(files::key_path(&self.name))
    }
}

/// What the repository serves: the one package of its project (publish.yml), or, shared, the packages
/// it takes from projects' releases under one pacman section (arch-repository.yml).
pub enum Serves {
    Package(String),
    Shared { section: String },
}

impl Serves {
    fn shared(&self) -> bool {
        matches!(self, Serves::Shared { .. })
    }
}

/// A pacman section name, as the database and pacman.conf take it - and none of pacman.conf's own
/// section or Arch's repositories (arch-repository.yml refuses the same).
pub fn is_section(s: &str) -> bool {
    let arch_own = matches!(
        s,
        "options" | "core" | "extra" | "multilib" | "community" | "testing" | "staging"
    ) || s.ends_with("-testing")
        || s.ends_with("-staging");
    !arch_own
        && s.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || ".-_".contains(c))
}

/// The packaging key asked for (contract::KeyMode, decided): standalone, or certified by the key
/// named, with the person's certify tool when it is there.
pub enum Key {
    Standalone,
    Certified {
        certifier: String,
        tool: Option<CertifyTool>,
    },
}

/// Where the certify tool is: named with --certify-tool (it must be there), or looked for under the
/// home (used when it is there).
pub enum CertifyTool {
    Named(PathBuf),
    Default(PathBuf),
}

impl Key {
    pub fn mode(&self) -> &'static str {
        match self {
            Key::Standalone => KeyMode::Standalone.as_str(),
            Key::Certified { .. } => KeyMode::Certified.as_str(),
        }
    }
}

pub const SECRET: &str = "REPO_SIGNING_KEY";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    Repository,
    Checkout,
    Pages,
    ActionsPrs,
    Workflow,
    Key,
    Declaration,
}

/// The steps in the order they are done: the key before the declaration, which names its fingerprint.
pub const STEPS: [Step; 7] = [
    Step::Repository,
    Step::Checkout,
    Step::Pages,
    Step::ActionsPrs,
    Step::Workflow,
    Step::Key,
    Step::Declaration,
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "says", rename_all = "kebab-case")]
pub enum State {
    Done(String),
    ToDo(String),
    Refused(String),
}

#[derive(Serialize)]
pub struct Checked {
    pub step: Step,
    #[serde(flatten)]
    pub state: State,
}

#[derive(Serialize)]
pub struct Plan {
    pub repository: String,
    /// The key mode the run uses: standalone or certified.
    pub key: &'static str,
    pub now: bool,
    pub steps: Vec<Checked>,
}

/// The run, as the procedure reads: check every step, show the plan, stop on a refusal or without
/// `now`, then do each step still to do and check it again. Ok(true) when every step is done (or,
/// without now, none is refused).
pub fn run(ask: &Ask) -> Result<bool, String> {
    let gh = Gh;
    let plan = check_all(&gh, ask)?;
    show(&plan, ask)?;
    if plan
        .steps
        .iter()
        .any(|c| matches!(c.state, State::Refused(_)))
    {
        return Ok(false);
    }
    if !ask.now {
        return Ok(true);
    }
    let mut stdin = std::io::stdin().lock();
    for checked in plan
        .steps
        .iter()
        .filter(|c| matches!(c.state, State::ToDo(_)))
    {
        say(&format!("-- {}", label(checked.step)));
        if !act(&gh, ask, checked.step, &mut stdin)? {
            say("stopped: nothing more is changed");
            return Ok(false);
        }
        match check(&gh, ask, checked.step)? {
            State::Done(says) => say(&format!("   done: {says}")),
            other => {
                return Err(format!(
                    "{} did not read back done: {other:?}",
                    label(checked.step)
                ))
            }
        }
    }
    say(&closing(ask)?);
    Ok(true)
}

fn say(line: &str) {
    println!("{line}");
}

fn label(step: Step) -> &'static str {
    match step {
        Step::Repository => "repository",
        Step::Checkout => "checkout",
        Step::Pages => "pages",
        Step::ActionsPrs => "actions-prs",
        Step::Workflow => "workflow",
        Step::Key => "key",
        Step::Declaration => "declaration",
    }
}

pub fn check_all(gh: &Gh, ask: &Ask) -> Result<Plan, String> {
    let mut steps = Vec::new();
    for step in STEPS {
        steps.push(Checked {
            step,
            state: check(gh, ask, step)?,
        });
    }
    Ok(Plan {
        repository: ask.repo(),
        key: ask.key.mode(),
        now: ask.now,
        steps,
    })
}

fn show(plan: &Plan, ask: &Ask) -> Result<(), String> {
    if ask.json {
        say(&serde_json::to_string_pretty(plan).map_err(|e| e.to_string())?);
        return Ok(());
    }
    let mode = if ask.now {
        "now"
    } else {
        "a plan: nothing is changed; add now to do it"
    };
    say(&format!(
        "conveyor init-repo {}, key {} ({mode})",
        plan.repository, plan.key
    ));
    for c in &plan.steps {
        let (state, says) = match &c.state {
            State::Done(s) => ("done", s),
            State::ToDo(s) => ("to do", s),
            State::Refused(s) => ("refused", s),
        };
        say(&format!("  {state:<8} {:<12} {says}", label(c.step)));
    }
    Ok(())
}

pub fn check(gh: &Gh, ask: &Ask, step: Step) -> Result<State, String> {
    match step {
        Step::Repository => check_repository(gh, ask),
        Step::Checkout => check_checkout(ask),
        Step::Pages => check_pages(gh, ask),
        Step::ActionsPrs => check_actions_prs(gh, ask),
        Step::Workflow => check_workflow(ask),
        Step::Key => check_key(gh, ask),
        Step::Declaration => check_declaration(ask),
    }
}

fn act(gh: &Gh, ask: &Ask, step: Step, stdin: &mut impl BufRead) -> Result<bool, String> {
    match step {
        Step::Repository => create_repository(gh, ask, stdin),
        Step::Checkout => gh.clone_into(&ask.repo(), &ask.checkout).map(|()| true),
        Step::Pages => {
            let exists = gh.pages(&ask.repo())? != Pages::None;
            gh.pages_from_actions(&ask.repo(), exists).map(|()| true)
        }
        Step::ActionsPrs => gh.let_actions_make_prs(&ask.repo()).map(|()| true),
        Step::Workflow => files::write_new(
            &ask.checkout,
            files::WORKFLOW,
            files::new_workflow(ask.serves.shared()),
        )
        .map(|()| true),
        Step::Key => make_key(gh, ask, stdin),
        Step::Declaration => write_declaration(ask).map(|()| true),
    }
}

// --- the repository and its settings

fn visibility(private: bool) -> &'static str {
    if private {
        "private"
    } else {
        "public"
    }
}

fn check_repository(gh: &Gh, ask: &Ask) -> Result<State, String> {
    let repo = ask.repo();
    Ok(match gh.repo(&repo)? {
        None => State::ToDo(format!(
            "create {repo}, {}, its first commit a README (asks for a yes first)",
            visibility(ask.private)
        )),
        Some(r) if r.private != ask.private => State::Refused(format!(
            "{repo} is {}, not {} as asked",
            visibility(r.private),
            visibility(ask.private)
        )),
        Some(r) if r.empty => State::Refused(format!(
            "{repo} has no commit: give its main a first commit, so branches have a base"
        )),
        Some(r) => State::Done(format!("{repo}, {}, has commits", visibility(r.private))),
    })
}

fn create_repository(gh: &Gh, ask: &Ask, stdin: &mut impl BufRead) -> Result<bool, String> {
    say(&format!(
        "   Create {}, {}, described \"{}\"? Type yes to create it:",
        ask.repo(),
        visibility(ask.private),
        ask.description
    ));
    if read_line(stdin)? != "yes" {
        say("   not created");
        return Ok(false);
    }
    gh.create_repo(&ask.repo(), ask.private, &ask.description)?;
    Ok(true)
}

fn read_line(stdin: &mut impl BufRead) -> Result<String, String> {
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    let read = stdin
        .read_line(&mut line)
        .map_err(|e| format!("cannot read the answer: {e}"))?;
    if read == 0 {
        return Err("the input ended before an answer: nothing more is changed".into());
    }
    Ok(line.trim().to_string())
}

/// Whether a git remote's URL is the GitHub repository OWNER/NAME (https or ssh, with or without .git).
pub fn is_github_url(url: &str, repo: &str) -> bool {
    let path = url
        .trim()
        .strip_prefix("https://github.com/")
        .or_else(|| url.trim().strip_prefix("git@github.com:"))
        .or_else(|| url.trim().strip_prefix("ssh://git@github.com/"))
        .unwrap_or("");
    let path = path.strip_suffix(".git").unwrap_or(path);
    path.eq_ignore_ascii_case(repo)
}

fn check_checkout(ask: &Ask) -> Result<State, String> {
    let dir = &ask.checkout;
    if !dir.exists() {
        return Ok(State::ToDo(format!(
            "clone {} into {}",
            ask.repo(),
            dir.display()
        )));
    }
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["remote", "get-url", "origin"])
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let url = String::from_utf8_lossy(&out.stdout);
    Ok(
        if out.status.success() && is_github_url(&url, &ask.repo()) {
            State::Done(format!("{} is its clone", dir.display()))
        } else {
            State::Refused(format!(
            "{} is there and is not a clone of {} (its origin: {}): name the clone with --checkout",
            dir.display(),
            ask.repo(),
            if url.trim().is_empty() { "none" } else { url.trim() }
        ))
        },
    )
}

fn check_pages(gh: &Gh, ask: &Ask) -> Result<State, String> {
    if gh.repo(&ask.repo())?.is_none() {
        return Ok(State::ToDo(
            "turn on GitHub Pages, built by GitHub Actions".into(),
        ));
    }
    Ok(match gh.pages(&ask.repo())? {
        Pages::Built(b) if b == "workflow" => {
            State::Done("GitHub Pages, built by GitHub Actions".into())
        }
        Pages::Built(b) => State::ToDo(format!(
            "switch GitHub Pages from {b} building to GitHub Actions"
        )),
        Pages::None => State::ToDo("turn on GitHub Pages, built by GitHub Actions".into()),
    })
}

fn check_actions_prs(gh: &Gh, ask: &Ask) -> Result<State, String> {
    let todo =
        State::ToDo("let GitHub Actions create pull requests (for the upstream watch)".into());
    if gh.repo(&ask.repo())?.is_none() {
        return Ok(todo);
    }
    Ok(match gh.actions_make_prs(&ask.repo())? {
        Some(true) => State::Done("GitHub Actions may create pull requests".into()),
        _ => todo,
    })
}

// --- the files in the checkout

fn check_workflow(ask: &Ask) -> Result<State, String> {
    let shared = ask.serves.shared();
    let called = files::called(shared);
    Ok(match files::find_caller(&ask.checkout, shared)? {
        Caller::Calls { file, at } => State::Done(format!(
            "{file} calls the conveyor's {called}@{at} with {SECRET}"
        )),
        Caller::None => State::ToDo(format!(
            "write {}: {}, through the conveyor's {called}@v1",
            files::WORKFLOW,
            if shared {
                "every six hours, on a change and by hand, take the packages it declares, sign and serve them"
            } else {
                "after each release, publish it"
            }
        )),
        Caller::Other => State::Refused(format!(
            "{} is there and does not call the conveyor's {called} with {SECRET}: not overwritten",
            files::WORKFLOW
        )),
    })
}

/// The fingerprint of the key committed at the key's path, if it is there and holds exactly one key.
fn committed_key(ask: &Ask) -> Result<Option<String>, String> {
    let file = ask.key_file();
    if !file.exists() {
        return Ok(None);
    }
    match Throwaway::new(&ask.runtime_dir)?
        .keys_in_file(&file)?
        .as_slice()
    {
        [one] => Ok(Some(one.fingerprint.clone())),
        many => Err(format!(
            "{} holds {} keys, not one",
            file.display(),
            many.len()
        )),
    }
}

fn check_declaration(ask: &Ask) -> Result<State, String> {
    let key = files::key_path(&ask.name);
    let fingerprint = committed_key(ask)?;
    let new_key = fingerprint
        .clone()
        .unwrap_or_else(|| "the new key's".into());
    let table = files::table(ask.serves.shared());
    Ok(match files::read_declaration(&ask.checkout, table)? {
        Declared::Absent => State::ToDo(format!(
            "write {} for {}: key {key}, fingerprint {new_key}",
            files::DECLARATION,
            match &ask.serves {
                Serves::Package(package) => format!("package {package}"),
                Serves::Shared { section } => format!("the shared section [{section}]"),
            }
        )),
        Declared::Present { key: Some(k), .. } if k != key => State::Refused(format!(
            "{} names the key {k}; init-repo keeps it at {key}",
            files::DECLARATION
        )),
        Declared::Present { key: None, .. } => {
            State::Refused(format!("{} names no {table}.key", files::DECLARATION))
        }
        Declared::Present {
            fingerprint: Some(f),
            ..
        } if Some(&f) == fingerprint.as_ref() => {
            State::Done(format!("{} names the key {key}, {f}", files::DECLARATION))
        }
        Declared::Present {
            fingerprint: Some(f),
            ..
        } if gpg::is_fingerprint(&f) => State::Refused(format!(
            "{} names the fingerprint {f}, and the committed key is {}",
            files::DECLARATION,
            fingerprint.unwrap_or_else(|| "not there yet".into())
        )),
        Declared::Present { .. } => State::ToDo(format!(
            "set the fingerprint in {} to {new_key} (it holds none yet)",
            files::DECLARATION
        )),
    })
}

fn write_declaration(ask: &Ask) -> Result<(), String> {
    let fingerprint = committed_key(ask)?.ok_or("the key is not committed yet")?;
    let table = files::table(ask.serves.shared());
    match files::read_declaration(&ask.checkout, table)? {
        Declared::Absent => {
            let text = match &ask.serves {
                Serves::Package(package) => {
                    files::new_declaration(package, &ask.name, &fingerprint)
                }
                Serves::Shared { section } => {
                    files::new_shared_declaration(section, &ask.name, &fingerprint)
                }
            };
            files::write_new(&ask.checkout, files::DECLARATION, &text)
        }
        Declared::Present { .. } => files::set_fingerprint(&ask.checkout, table, &fingerprint),
    }
}

// --- the packaging key

/// What the key's state is: whether its public half is committed, and whether the secret is set.
fn check_key(gh: &Gh, ask: &Ask) -> Result<State, String> {
    let relative = files::key_path(&ask.name);
    let secret = gh.repo(&ask.repo())?.is_some()
        && gh.secret_names(&ask.repo())?.iter().any(|s| s == SECRET);
    // a certified key's certifier and certify tool must be at hand, and usable, before anything is made
    let certifying = match &ask.key {
        Key::Standalone => None,
        Key::Certified { certifier, tool } => {
            let home = Throwaway::new(&ask.runtime_dir)?;
            if let Err(e) = certifier_at_hand(&home, ask, certifier) {
                return Ok(State::Refused(e));
            }
            let tool = match usable_tool(tool.as_ref()) {
                Ok(t) => t,
                Err(e) => return Ok(State::Refused(e)),
            };
            Some((home, certifier, tool))
        }
    };
    let fingerprint = committed_key(ask)?;
    Ok(match (fingerprint, secret, certifying) {
        (Some(f), true, None) => State::Done(format!(
            "{relative} is {f}; {SECRET} is set (a standalone run asks no certification: the key's trust is its published fingerprint)"
        )),
        (Some(f), true, Some((home, certifier, tool))) => {
            let file = ask.key_file();
            home.import(&fs::read(&file).map_err(|e| format!("cannot read {relative}: {e}"))?)?;
            if certified(&home, &f, certifier)? {
                State::Done(format!("{relative} is {f}, certified by {certifier}; {SECRET} is set"))
            } else {
                State::Refused(format!(
                    "{relative} is {f} and carries no certification by {certifier} that verifies: certify it ({}) and commit it, then run again - or run with --key standalone",
                    certify_how(tool)
                ))
            }
        }
        (None, false, certifying) => match offline_copy_refusal(ask) {
            Some(why) => State::Refused(why),
            None => State::ToDo(format!(
                "make a {} packaging key ({}, ed25519, expires {}) in a throwaway gpg home; {}; its private half into the secret {SECRET} and to {}, mode 600; its public half to {relative}",
                ask.key.mode(),
                ask.uid,
                ask.expires,
                match certifying {
                    None => "no one certifies it: its trust is the fingerprint you publish".to_string(),
                    Some((_, certifier, tool)) => format!(
                        "you certify it with {certifier} ({}; the command waits)",
                        certify_how(tool)
                    ),
                },
                ask.offline_copy.as_deref().map(Path::display).map(|d| d.to_string()).unwrap_or_default()
            )),
        },
        (Some(f), false, _) => State::Refused(format!(
            "{relative} holds {f} but {SECRET} is not set: its private half is not here; take the file away to make a new key"
        )),
        (None, true, _) => State::Refused(format!(
            "{SECRET} is set but no public half is at {relative}: put the public half there, or delete the secret to make a new key"
        )),
    })
}

/// The certify tool to name at the wait: one named with --certify-tool must be a file (refused
/// otherwise; it is run with bash, so it need not be executable); the one looked for under the home
/// is used when it is there, and gpg when not.
fn usable_tool(tool: Option<&CertifyTool>) -> Result<Option<&Path>, String> {
    match tool {
        Some(CertifyTool::Named(p)) if p.is_file() => Ok(Some(p)),
        Some(CertifyTool::Named(p)) => Err(format!("--certify-tool {} is not a file", p.display())),
        Some(CertifyTool::Default(p)) if p.is_file() => Ok(Some(p)),
        Some(CertifyTool::Default(_)) | None => Ok(None),
    }
}

/// How a certified key will be certified: with the person's certify tool when it is there, else with gpg.
fn certify_how(tool: Option<&Path>) -> String {
    match tool {
        Some(t) => format!("with {}", t.display()),
        None => "with gpg, where your key lives".to_string(),
    }
}

/// A path as one shell word: as it is when it holds only plain characters, else in single quotes.
pub fn shell_word(s: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_./-+:=@%,".contains(c);
    if !s.is_empty() && s.chars().all(plain) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

fn offline_copy_refusal(ask: &Ask) -> Option<String> {
    let Some(copy) = ask.offline_copy.as_deref() else {
        return Some(
            "a key is to be made: name where its private half is kept offline, --offline-copy FILE"
                .into(),
        );
    };
    if copy.exists() {
        return Some(format!(
            "{} is there already: name a new file for the offline copy",
            copy.display()
        ));
    }
    let parent = copy
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !parent.is_dir() {
        return Some(format!(
            "the offline copy's folder {} is not there",
            parent.display()
        ));
    }
    let inside = |p: &Path| fs::canonicalize(p).ok();
    if let (Some(folder), Some(checkout)) = (inside(parent), inside(&ask.checkout)) {
        if folder.starts_with(&checkout) {
            return Some(format!(
                "{} is inside the checkout, where it could be committed: keep it elsewhere",
                copy.display()
            ));
        }
    }
    None
}

/// The certifier's public half, imported into `home`: it must be the certifier, and usable.
fn certifier_at_hand(home: &Throwaway, ask: &Ask, certifier: &str) -> Result<(), String> {
    home.import(&gpg::certifier_public(
        certifier,
        ask.certifier_key.as_deref(),
        ask.gnupghome.as_deref(),
    )?)?;
    home.usable_certifier(certifier)
}

/// Whether the key carries a live certification by the certifier, matched by its whole fingerprint.
fn certified(home: &Throwaway, fingerprint: &str, certifier: &str) -> Result<bool, String> {
    Ok(home
        .checked(fingerprint)?
        .iter()
        .any(|k| k.fingerprint == fingerprint && k.certified_by.iter().any(|c| c == certifier)))
}

/// Make the key, have it certified if it is to be, and hand its private half on: the offline copy,
/// then the secret.
fn make_key(gh: &Gh, ask: &Ask, stdin: &mut impl BufRead) -> Result<bool, String> {
    let file = ask.key_file();
    let relative = files::key_path(&ask.name);
    let copy = ask.offline_copy.as_deref().ok_or("no --offline-copy")?;
    let home = Throwaway::new(&ask.runtime_dir)?;
    if let Key::Certified { certifier, .. } = &ask.key {
        certifier_at_hand(&home, ask, certifier)?;
    }
    let fingerprint = home.make_key(&ask.uid, &ask.expires)?;
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    }
    // held: taken away again unless the key is made whole and its private half handed on
    let public = Held::new(file.clone());
    home.export_public(&fingerprint, &file)?;
    say(&format!(
        "   made {fingerprint} ({}, {}); its public half is at {relative}",
        ask.uid,
        ask.key.mode()
    ));
    if let Key::Certified { certifier, tool } = &ask.key {
        let tool = usable_tool(tool.as_ref())?;
        if !wait_for_certification(ask, &home, &fingerprint, certifier, tool, stdin)? {
            drop(public);
            say(&format!(
                "   {relative} taken away again; the key is dropped with the throwaway home"
            ));
            return Ok(false);
        }
    }
    let offline = write_offline_copy(&home, &fingerprint, copy)?;
    say(&format!("   offline copy: {}, mode 600", copy.display()));
    set_secret(gh, &home, &fingerprint, &ask.repo())?;
    say(&format!("   {SECRET} set on {}", ask.repo()));
    offline.keep();
    public.keep();
    Ok(true)
}

/// The lines that certify the key: the person's certify tool when it is there - it holds the offline
/// key, so plain gpg cannot - else plain gpg, for a key held in gpg.
fn certify_lines(tool: Option<&Path>, certifier: &str, fingerprint: &str, file: &Path) -> String {
    let shown = shell_word(&file.display().to_string());
    match tool {
        Some(t) => format!(
            // the signing helper's form (2026-12-07): bash, as the author's login shell is fish
            "       bash {} certify {fingerprint} {shown}",
            shell_word(&t.display().to_string())
        ),
        None => format!(
            "       gpg --import {shown}
       gpg --local-user {certifier} --quick-sign-key {fingerprint}
       gpg --armor --export {fingerprint} > {shown}"
        ),
    }
}

fn wait_for_certification(
    ask: &Ask,
    home: &Throwaway,
    fingerprint: &str,
    certifier: &str,
    tool: Option<&Path>,
    stdin: &mut impl BufRead,
) -> Result<bool, String> {
    let file = ask.key_file();
    let shown = file.display();
    say(&format!(
        "   Certify it with your key {certifier} (carry the file there and back if that is another machine):
{}
   Then press Enter here (or type stop to drop the key):",
        certify_lines(tool, certifier, fingerprint, &file)
    ));
    loop {
        if read_line(stdin)? == "stop" {
            return Ok(false);
        }
        let keys = home.keys_in_file(&file)?;
        if keys.len() != 1 || keys[0].fingerprint != fingerprint {
            say(&format!("   refused: {shown} must hold the one key {fingerprint}: press Enter to check again, or type stop:"));
            continue;
        }
        home.import(&fs::read(&file).map_err(|e| format!("cannot read {shown}: {e}"))?)?;
        if certified(home, fingerprint, certifier)? {
            say(&format!("   certified by {certifier}: verified"));
            return Ok(true);
        }
        say(&format!(
            "   refused: {shown} carries no certification by {certifier} that verifies: press Enter to check again, or type stop:"
        ));
    }
}

/// The offline copy, held: removed again if the secret is not set after it.
fn write_offline_copy(home: &Throwaway, fingerprint: &str, copy: &Path) -> Result<Held, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(copy)
        .map_err(|e| format!("cannot make {}: {e}", copy.display()))?;
    let held = Held::new(copy.to_path_buf());
    let status = home
        .export_private_to(fingerprint, Stdio::from(out))?
        .wait()
        .map_err(|e| format!("gpg: {e}"))?;
    let written = fs::metadata(copy).map(|m| m.len()).unwrap_or(0);
    if status.success() && written > 0 {
        Ok(held)
    } else {
        Err(format!(
            "the offline copy {} was not written",
            copy.display()
        ))
    }
}

/// gpg's output straight into gh's input: the private half passes between them and nowhere else.
fn set_secret(gh: &Gh, home: &Throwaway, fingerprint: &str, repo: &str) -> Result<(), String> {
    let mut export = home.export_private_to(fingerprint, Stdio::piped())?;
    let pipe = export.stdout.take().ok_or("gpg gave no output")?;
    let mut set = gh.set_secret_from(repo, SECRET, Stdio::from(pipe))?;
    let exported = export.wait().map_err(|e| format!("gpg: {e}"))?;
    let stored = set.wait().map_err(|e| format!("gh: {e}"))?;
    if exported.success() && stored.success() {
        Ok(())
    } else {
        Err(format!(
            "{SECRET} was not set (gpg: {exported}, gh: {stored}); the key is dropped, its files taken away. If {SECRET} now shows in gh secret list -R {repo}, it may hold part of the key: delete it before running again"
        ))
    }
}

/// What the person does next: commit the files, and where the fingerprint goes.
fn closing(ask: &Ask) -> Result<String, String> {
    let fingerprint = committed_key(ask)?.unwrap_or_default();
    let shared = match &ask.serves {
        Serves::Shared { section } => format!(
            "
Before its first run takes anything, add to {}: a [[take]] per package (package, project, release), and to README.md the install lines for [{section}] under <!-- snippet:repo-pacman -->.",
            files::DECLARATION
        ),
        Serves::Package(_) => String::new(),
    };
    Ok(format!(
        "Every step is done (key {}). In {}, commit and land through a pull request: {}, {}, {}.
The repository's key fingerprint, for its README's install lines: {fingerprint}{shared}",
        ask.key.mode(),
        ask.checkout.display(),
        files::DECLARATION,
        files::key_path(&ask.name),
        files::WORKFLOW
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_one_shell_word() {
        assert_eq!(
            shell_word("/home/me/signing-tools/certify-key.sh"),
            "/home/me/signing-tools/certify-key.sh"
        );
        assert_eq!(
            shell_word("/home/me/my keys/a.asc"),
            "'/home/me/my keys/a.asc'"
        );
        assert_eq!(shell_word("it's"), "'it'\\''s'");
    }

    #[test]
    fn a_clone_is_known_by_its_origin_in_every_spelling_github_gives() {
        for url in [
            "https://github.com/grenudi/osctrl-arch.git",
            "https://github.com/grenudi/osctrl-arch",
            "git@github.com:grenudi/osctrl-arch.git\n",
            "ssh://git@github.com/grenudi/osctrl-arch.git",
        ] {
            assert!(is_github_url(url, "grenudi/osctrl-arch"), "{url}");
        }
        assert!(!is_github_url(
            "https://github.com/grenudi/osctrl",
            "grenudi/osctrl-arch"
        ));
        assert!(!is_github_url(
            "https://gitlab.com/grenudi/osctrl-arch",
            "grenudi/osctrl-arch"
        ));
    }
}
