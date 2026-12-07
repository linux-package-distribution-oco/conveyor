//! init-repo end to end, with a fake gh (examples/fake_gh.rs, its state a JSON file) and real gpg in
//! throwaway homes: a "test certifier" key stands for the author's primary, and the test certifies
//! the packaging key when the command waits for it, as the author would.

use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;

const REPO: &str = "tester/fixture-arch";

struct World {
    root: PathBuf,
    certifier: String,
    /// The key-mode arguments every run gets: certified (no certify tool) unless changed.
    key: Vec<String>,
}

impl World {
    /// A fresh world under /tmp (short paths: gpg-agent's sockets live in the homes), with gh faked and
    /// a certifier key of its own.
    fn new(name: &str) -> World {
        let root = PathBuf::from(format!("/tmp/conveyor-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["bin", "run", "certifier"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        fs::set_permissions(root.join("certifier"), fs::Permissions::from_mode(0o700)).unwrap();
        let conveyor = PathBuf::from(env!("CARGO_BIN_EXE_conveyor"));
        let fake = conveyor.parent().unwrap().join("examples/fake_gh");
        assert!(fake.exists(), "{} is built by cargo test", fake.display());
        std::os::unix::fs::symlink(&fake, root.join("bin/gh")).unwrap();
        fs::write(root.join("gh.json"), json!({ "repos": {} }).to_string()).unwrap();
        let home = root.join("certifier");
        gpg(
            &home,
            &["--quick-gen-key", "test certifier", "ed25519", "sign", "1y"],
        );
        let listing = String::from_utf8(gpg(&home, &["--with-colons", "--list-keys"])).unwrap();
        let certifier = fpr_of(&listing);
        fs::write(
            root.join("certifier.asc"),
            gpg(&home, &["--armor", "--export", &certifier]),
        )
        .unwrap();
        let key = vec![
            "--key".into(),
            "certified".into(),
            "--certifier".into(),
            certifier.clone(),
            "--certifier-key".into(),
            root.join("certifier.asc").display().to_string(),
        ];
        World {
            root,
            certifier,
            key,
        }
    }

    /// The same world, its runs asking for a standalone key.
    fn standalone(mut self) -> World {
        self.key = vec!["--key".into(), "standalone".into()];
        self
    }

    /// The same world with a certify tool where the runs look for it by default (HOME is the
    /// world's root): an executable file - what it does, the test does at the wait, as the person's
    /// tool would.
    fn with_certify_tool(self) -> World {
        let tool = self.root.join("signing-tools/kernel-signing.sh");
        fs::create_dir_all(tool.parent().unwrap()).unwrap();
        fs::write(&tool, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        self
    }

    fn checkout(&self) -> PathBuf {
        self.root.join("fixture-arch")
    }
    fn key_file(&self) -> PathBuf {
        self.checkout().join("packaging/repo/fixture-arch-repo.asc")
    }
    fn offline(&self) -> PathBuf {
        self.root.join("offline.asc")
    }

    fn state(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(self.root.join("gh.json")).unwrap()).unwrap()
    }
    fn set_state(&self, v: Value) {
        fs::write(self.root.join("gh.json"), v.to_string()).unwrap();
    }

    fn command(&self, extra: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_conveyor"));
        c.args(["init-repo", REPO])
            .args(extra)
            .arg("--checkout")
            .arg(self.checkout())
            .arg("--offline-copy")
            .arg(self.offline())
            .args(&self.key)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.root.join("bin").display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .env("FAKE_GH", self.root.join("gh.json"))
            .env("XDG_RUNTIME_DIR", self.root.join("run"))
            .env("HOME", &self.root)
            .env_remove("GNUPGHOME")
            .env_remove("CONVEYOR_CERTIFIER")
            .env_remove("CONVEYOR_KEY")
            .env_remove("CONVEYOR_CERTIFY_TOOL");
        c
    }

    /// The plan: its exit status and what it printed.
    fn plan(&self) -> (i32, String) {
        let out = self.command(&[]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        (out.status.code().unwrap(), text)
    }

    /// `now`, answering each question the way `answer` says from the line that asks it.
    fn now(&self, mut answer: impl FnMut(&str) -> Option<String>) -> (i32, String) {
        let mut child = self
            .command(&["now"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                tx.send(line.unwrap()).unwrap();
            }
        });
        let mut seen = String::new();
        for line in rx {
            seen.push_str(&line);
            seen.push('\n');
            if let Some(reply) = answer(&line) {
                writeln!(stdin, "{reply}").unwrap();
            }
        }
        (child.wait().unwrap().code().unwrap(), seen)
    }

    /// What the author does when the command waits: certify the key file with the certifier, in place.
    fn certify(&self) {
        let home = self.root.join("certifier");
        let file = self.key_file();
        let fpr = fpr_of(
            &String::from_utf8(gpg(
                &home,
                &["--with-colons", "--show-keys", file.to_str().unwrap()],
            ))
            .unwrap(),
        );
        gpg(&home, &["--import", file.to_str().unwrap()]);
        gpg(
            &home,
            &["--local-user", &self.certifier, "--quick-sign-key", &fpr],
        );
        fs::write(&file, gpg(&home, &["--armor", "--export", &fpr])).unwrap();
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = Command::new("gpgconf")
            .arg("--homedir")
            .arg(self.root.join("certifier"))
            .args(["--kill", "all"])
            .status();
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn gpg(home: &Path, args: &[&str]) -> Vec<u8> {
    let out = Command::new("gpg")
        .arg("--homedir")
        .arg(home)
        .args([
            "--batch",
            "--no-tty",
            "--pinentry-mode",
            "loopback",
            "--passphrase",
            "",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "gpg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn fpr_of(listing: &str) -> String {
    listing
        .lines()
        .find_map(|l| l.strip_prefix("fpr:::::::::"))
        .unwrap()
        .trim_end_matches(':')
        .to_string()
}

/// The fingerprints of the keys in an armoured block, read with gpg in a home of its own.
fn keys_in(block: &[u8], scratch: &Path) -> Vec<String> {
    fs::create_dir_all(scratch).unwrap();
    fs::set_permissions(scratch, fs::Permissions::from_mode(0o700)).unwrap();
    let f = scratch.join("block.asc");
    fs::write(&f, block).unwrap();
    let listing = String::from_utf8(gpg(
        scratch,
        &["--with-colons", "--show-keys", f.to_str().unwrap()],
    ))
    .unwrap();
    listing
        .lines()
        .filter_map(|l| l.strip_prefix("fpr:::::::::"))
        .map(|f| f.trim_end_matches(':').to_string())
        .collect()
}

#[test]
fn a_new_repository_is_set_up_end_to_end_and_reads_back_done() {
    let w = World::new("new");

    // the plan changes nothing
    let (code, plan) = w.plan();
    assert_eq!(code, 0, "{plan}");
    assert!(
        plan.contains("to do    repository   create tester/fixture-arch, public"),
        "{plan}"
    );
    assert_eq!(w.state(), json!({ "repos": {} }));
    assert!(!w.checkout().exists());

    // now: a yes for the repository; at the wait, Enter before certifying is refused, then certified
    let mut certified = false;
    let (code, out) = w.now(|line| {
        if line.contains("Type yes") {
            Some("yes".into())
        } else if line.contains("Then press Enter") {
            Some(String::new())
        } else if line.contains("no certification by") && !certified {
            certified = true;
            w.certify();
            Some(String::new())
        } else {
            None
        }
    });
    assert_eq!(code, 0, "{out}");
    assert!(
        certified,
        "the first Enter, before certifying, was taken as certified:\n{out}"
    );

    // GitHub: the repository, Pages from Actions, Actions may make PRs, the secret
    let r = &w.state()["repos"][REPO];
    assert_eq!(r["private"], json!(false));
    assert_eq!(r["pages"], json!("workflow"));
    assert_eq!(r["prs"], json!(true));
    let secret = r["secrets"]["REPO_SIGNING_KEY"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        secret.starts_with("-----BEGIN PGP PRIVATE KEY BLOCK-----"),
        "the secret is not an armoured private key"
    );

    // the files: the declaration names the committed key, which is the secret's and the offline copy's
    let committed = keys_in(&fs::read(w.key_file()).unwrap(), &w.root.join("s1"));
    assert_eq!(committed.len(), 1);
    assert_eq!(keys_in(secret.as_bytes(), &w.root.join("s2")), committed);
    assert_eq!(
        keys_in(&fs::read(w.offline()).unwrap(), &w.root.join("s3")),
        committed
    );
    assert_eq!(
        fs::metadata(w.offline()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let declaration = fs::read_to_string(w.checkout().join("packaging/conveyor.toml")).unwrap();
    assert!(
        declaration.contains(&format!("fingerprint = \"{}\"", committed[0])),
        "{declaration}"
    );
    assert!(
        declaration.contains("key = \"packaging/repo/fixture-arch-repo.asc\""),
        "{declaration}"
    );
    assert!(w.checkout().join(".github/workflows/repos.yml").exists());
    assert!(
        out.contains(&committed[0]),
        "the closing names the fingerprint:\n{out}"
    );

    // nothing of the key is left behind: the throwaway home is gone
    assert_eq!(fs::read_dir(w.root.join("run")).unwrap().count(), 0);

    // and a second look finds every step done, the certification verified
    let (code, again) = w.plan();
    assert_eq!(code, 0, "{again}");
    assert_eq!(again.matches("  done ").count(), 7, "{again}");
    assert!(
        again.contains(&format!("certified by {}", w.certifier)),
        "{again}"
    );
}

#[test]
fn stop_at_the_certification_drops_the_key_and_sets_nothing() {
    let w = World::new("stop");
    w.set_state(json!({ "repos": { REPO: { "private": false, "empty": false, "pages": "workflow", "prs": true, "secrets": {} } } }));
    let (code, out) = w.now(|line| {
        line.contains("Then press Enter")
            .then(|| "stop".to_string())
    });
    assert_eq!(code, 1, "{out}");
    assert!(
        !w.key_file().exists(),
        "the uncertified public half is left at the key's path"
    );
    assert!(!w.offline().exists());
    assert_eq!(w.state()["repos"][REPO]["secrets"], json!({}));
    assert_eq!(fs::read_dir(w.root.join("run")).unwrap().count(), 0);
    // what was done before the key stays done, and the run can be taken up again
    assert!(w.checkout().join(".github/workflows/repos.yml").exists());
    assert_eq!(w.plan().0, 0);
}

#[test]
fn a_secret_without_its_public_half_is_refused_and_nothing_is_changed() {
    let w = World::new("refuse");
    let before = json!({ "repos": { REPO: { "private": false, "empty": false, "secrets": { "REPO_SIGNING_KEY": "x" } } } });
    w.set_state(before.clone());
    let (code, out) = w.now(|_| None);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("refused  key          REPO_SIGNING_KEY is set but no public half"),
        "{out}"
    );
    assert_eq!(w.state(), before);
    assert!(!w.checkout().exists());
}

#[test]
fn a_repository_of_the_other_visibility_is_refused() {
    let w = World::new("private");
    w.set_state(json!({ "repos": { REPO: { "private": true, "empty": false, "secrets": {} } } }));
    let (code, out) = w.plan();
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("tester/fixture-arch is private, not public as asked"),
        "{out}"
    );
}

/// A repository that is there and set, but for its key and declaration.
fn ready(w: &World) {
    w.set_state(json!({ "repos": { REPO: { "private": false, "empty": false, "pages": "workflow", "prs": true, "secrets": {} } } }));
}

/// After a run that ended early: no key file, no offline copy, no secret, no throwaway home.
fn nothing_of_the_key_is_left(w: &World) {
    assert!(
        !w.key_file().exists(),
        "the public half is left at the key's path"
    );
    assert!(!w.offline().exists(), "the offline copy is left");
    assert_eq!(w.state()["repos"][REPO]["secrets"], json!({}));
    assert_eq!(
        fs::read_dir(w.root.join("run")).unwrap().count(),
        0,
        "a throwaway home is left"
    );
}

#[test]
fn input_ending_at_the_certification_stops_and_leaves_nothing() {
    let w = World::new("eof");
    ready(&w);
    let out = w.command(&["now"]).stdin(Stdio::null()).output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(text.contains("the input ended before an answer"), "{text}");
    nothing_of_the_key_is_left(&w);
}

#[test]
fn a_signal_at_the_certification_leaves_nothing() {
    let w = World::new("signal");
    ready(&w);
    let mut child = w
        .command(&["now"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let _stdin = child.stdin.take().unwrap();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        if line.unwrap().contains("Then press Enter") {
            assert!(w.key_file().exists());
            Command::new("kill")
                .args(["-TERM", &child.id().to_string()])
                .status()
                .unwrap();
            break;
        }
    }
    assert_eq!(child.wait().unwrap().code(), Some(128 + 15));
    nothing_of_the_key_is_left(&w);
}

#[test]
fn a_certification_by_another_key_is_not_taken() {
    let w = World::new("other");
    ready(&w);
    // another key certifies the packaging key, the way the author would with the wrong key
    let other = w.root.join("other");
    fs::create_dir_all(&other).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700)).unwrap();
    gpg(
        &other,
        &["--quick-gen-key", "someone else", "ed25519", "sign", "1y"],
    );
    let mut asked = 0;
    let (code, out) = w.now(|line| {
        if line.contains("Then press Enter") {
            let file = w.key_file();
            let fpr = fpr_of(
                &String::from_utf8(gpg(
                    &other,
                    &["--with-colons", "--show-keys", file.to_str().unwrap()],
                ))
                .unwrap(),
            );
            gpg(&other, &["--import", file.to_str().unwrap()]);
            gpg(&other, &["--quick-sign-key", &fpr]);
            fs::write(&file, gpg(&other, &["--armor", "--export", &fpr])).unwrap();
            Some(String::new())
        } else if line.contains("no certification by") {
            asked += 1;
            Some("stop".into())
        } else {
            None
        }
    });
    let _ = Command::new("gpgconf")
        .arg("--homedir")
        .arg(&other)
        .args(["--kill", "all"])
        .status();
    assert_eq!(asked, 1, "{out}");
    assert_eq!(code, 1, "{out}");
    nothing_of_the_key_is_left(&w);
}

#[test]
fn a_secret_that_cannot_be_set_takes_the_key_away_again() {
    let w = World::new("secretfails");
    ready(&w);
    let mut child = w
        .command(&["now"])
        .env("FAKE_GH_SECRET_FAILS", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        if line.unwrap().contains("Then press Enter") {
            w.certify();
            writeln!(stdin,).unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.contains("REPO_SIGNING_KEY was not set"), "{err}");
    nothing_of_the_key_is_left(&w);
}

#[test]
fn an_offline_copy_inside_the_checkout_is_refused() {
    let w = World::new("inside");
    ready(&w);
    fs::create_dir_all(w.checkout()).unwrap();
    Command::new("git")
        .args(["init", "-q"])
        .arg(w.checkout())
        .status()
        .unwrap();
    Command::new("git")
        .arg("-C")
        .arg(w.checkout())
        .args([
            "remote",
            "add",
            "origin",
            "git@github.com:tester/fixture-arch.git",
        ])
        .status()
        .unwrap();
    let out = w
        .command(&[])
        .arg("--offline-copy")
        .arg(w.checkout().join("secret.asc"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("is inside the checkout, where it could be committed"),
        "{text}"
    );
}

#[test]
fn a_certifier_file_holding_another_key_is_refused() {
    let w = World::new("wrongcert");
    ready(&w);
    let other = w.root.join("other");
    fs::create_dir_all(&other).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700)).unwrap();
    gpg(
        &other,
        &["--quick-gen-key", "someone else", "ed25519", "sign", "1y"],
    );
    let fpr = fpr_of(&String::from_utf8(gpg(&other, &["--with-colons", "--list-keys"])).unwrap());
    fs::write(
        w.root.join("certifier.asc"),
        gpg(&other, &["--armor", "--export", &fpr]),
    )
    .unwrap();
    let _ = Command::new("gpgconf")
        .arg("--homedir")
        .arg(&other)
        .args(["--kill", "all"])
        .status();
    let (code, out) = w.plan();
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains(&format!(
            "the certifier's public key given is not {}",
            w.certifier
        )),
        "{out}"
    );
}

#[test]
fn a_standalone_key_is_made_without_waiting_and_reads_back_done() {
    let w = World::new("standalone").standalone();
    ready(&w);
    let (code, plan) = w.plan();
    assert_eq!(code, 0, "{plan}");
    assert!(
        plan.contains("conveyor init-repo tester/fixture-arch, key standalone"),
        "{plan}"
    );
    assert!(plan.contains("make a standalone packaging key"), "{plan}");
    // nothing is asked: the run goes through with no input at all
    let out = w.command(&["now"]).stdin(Stdio::null()).output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(!text.contains("Certify it"), "{text}");
    assert!(
        text.contains("Every step is done (key standalone)"),
        "{text}"
    );
    let committed = keys_in(&fs::read(w.key_file()).unwrap(), &w.root.join("s1"));
    assert_eq!(committed.len(), 1);
    let secret = w.state()["repos"][REPO]["secrets"]["REPO_SIGNING_KEY"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(keys_in(secret.as_bytes(), &w.root.join("s2")), committed);
    assert_eq!(
        keys_in(&fs::read(w.offline()).unwrap(), &w.root.join("s3")),
        committed
    );
    let declaration = fs::read_to_string(w.checkout().join("packaging/conveyor.toml")).unwrap();
    assert!(
        declaration.contains(&format!("fingerprint = \"{}\"", committed[0])),
        "{declaration}"
    );
    assert_eq!(fs::read_dir(w.root.join("run")).unwrap().count(), 0);
    let (code, again) = w.plan();
    assert_eq!(code, 0, "{again}");
    assert_eq!(again.matches("  done ").count(), 7, "{again}");
    assert!(
        again.contains("a standalone run asks no certification"),
        "{again}"
    );
}

#[test]
fn with_a_certify_tool_the_wait_names_it_and_still_checks_the_certification() {
    let w = World::new("tool").with_certify_tool();
    ready(&w);
    let tool = w
        .root
        .join("signing-tools/kernel-signing.sh")
        .display()
        .to_string();
    let (_, plan) = w.plan();
    assert!(
        plan.contains(&format!("(with {tool}; the command waits)")),
        "{plan}"
    );
    let mut named = false;
    let mut refused = false;
    let (code, out) = w.now(|line| {
        if line.trim_start().starts_with(&format!("bash {tool} ")) {
            // the one certify line, in the signing helper's form: bash TOOL certify FPR FILE
            let file = w.key_file().display().to_string();
            let parts: Vec<&str> = line.split_whitespace().collect();
            assert_eq!(parts.len(), 5, "{line}");
            assert_eq!(parts[2], "certify", "{line}");
            assert_eq!(parts[3].len(), 40, "{line}");
            assert_eq!(parts[4], file, "{line}");
            named = true;
            None
        } else if line.contains("Then press Enter") {
            Some(String::new())
        } else if line.contains("refused:") && line.contains("no certification by") && !refused {
            refused = true;
            w.certify();
            Some(String::new())
        } else {
            None
        }
    });
    assert_eq!(code, 0, "{out}");
    assert!(named, "the wait did not name the certify tool:\n{out}");
    assert!(
        refused,
        "Enter before the certification was not refused:\n{out}"
    );
    assert!(
        !out.contains("gpg --quick-sign-key") && !out.contains("--local-user"),
        "{out}"
    );
    assert!(out.contains("Every step is done (key certified)"), "{out}");
}

#[test]
fn a_certifier_without_certified_and_certified_without_a_certifier_are_refused() {
    let w = World::new("args");
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_conveyor"))
            .args(["init-repo", REPO])
            .args(args)
            .env_remove("CONVEYOR_KEY")
            .env_remove("CONVEYOR_CERTIFIER")
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let (code, err) = run(&["--key", "certified"]);
    assert_eq!(code, Some(2), "{err}");
    assert!(
        err.contains("--key certified needs --certifier FPR"),
        "{err}"
    );
    let (code, err) = run(&["--certifier", &w.certifier]);
    assert_eq!(code, Some(2), "{err}");
    assert!(
        err.contains("--certifier (CONVEYOR_CERTIFIER) is for --key certified"),
        "{err}"
    );
}

#[test]
fn a_dry_run_changes_nothing_in_either_mode() {
    for (name, standalone) in [("dry-standalone", true), ("dry-certified", false)] {
        let w = World::new(name);
        let w = if standalone { w.standalone() } else { w };
        ready(&w);
        let before = w.state();
        let (code, plan) = w.plan();
        assert_eq!(code, 0, "{plan}");
        let mode = if standalone {
            "standalone"
        } else {
            "certified"
        };
        assert!(
            plan.contains(&format!("key {mode} (a plan: nothing is changed")),
            "{plan}"
        );
        assert_eq!(w.state(), before, "{plan}");
        assert!(!w.checkout().exists(), "{plan}");
        assert!(!w.offline().exists());
        assert_eq!(fs::read_dir(w.root.join("run")).unwrap().count(), 0);
    }
}

#[test]
fn a_certify_tool_named_but_not_there_is_refused() {
    let w = World::new("notool");
    ready(&w);
    let o = w
        .command(&[])
        .arg("--certify-tool")
        .arg(w.root.join("nowhere/certify.sh"))
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("nowhere/certify.sh is not a file"), "{out}");
}

#[test]
fn a_certified_key_stands_in_a_standalone_run_and_a_standalone_key_is_refused_in_a_certified_one() {
    // a certified run made the key: a standalone run takes it as it is
    let w = World::new("cross1");
    ready(&w);
    let (code, out) = w.now(|line| {
        if line.contains("Then press Enter") {
            w.certify();
            Some(String::new())
        } else {
            None
        }
    });
    assert_eq!(code, 0, "{out}");
    let w = w.standalone();
    let (code, plan) = w.plan();
    assert_eq!(code, 0, "{plan}");
    assert_eq!(plan.matches("  done ").count(), 7, "{plan}");

    // a standalone run made the key: a certified run refuses it and says how to go on
    let mut w = World::new("cross2");
    let certified = w.key.clone();
    w = w.standalone();
    ready(&w);
    let out = w.command(&["now"]).stdin(Stdio::null()).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    w.key = certified;
    let (code, plan) = w.plan();
    assert_eq!(code, 1, "{plan}");
    assert!(plan.contains("carries no certification by"), "{plan}");
    assert!(
        plan.contains("then run again - or run with --key standalone"),
        "{plan}"
    );
}

#[test]
fn every_option_of_a_certified_key_is_refused_with_a_standalone_one() {
    for args in [
        &["--certify-tool", "/x"][..],
        &["--certifier-key", "/x"][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_conveyor"))
            .args(["init-repo", REPO])
            .args(args)
            .env_remove("CONVEYOR_KEY")
            .env_remove("CONVEYOR_CERTIFIER")
            .env_remove("CONVEYOR_CERTIFY_TOOL")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{err}");
        assert!(err.contains("is for --key certified"), "{err}");
    }
}

#[test]
fn a_shared_repository_is_set_up_end_to_end_with_its_section_and_no_package() {
    let w = World::new("shared").standalone();
    ready(&w);
    let (code, plan) = {
        let out = w.command(&["--shared", "fixtrepo"]).output().unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).to_string()
                + &String::from_utf8_lossy(&out.stderr),
        )
    };
    assert_eq!(code, 0, "{plan}");
    assert!(plan.contains("for the shared section [fixtrepo]"), "{plan}");
    assert!(
        plan.contains("through the conveyor's arch-repository.yml@v1"),
        "{plan}"
    );
    let out = w
        .command(&["--shared", "fixtrepo", "now"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains("a [[take]] per package") && text.contains("snippet:repo-pacman"),
        "the closing says what a shared repository still needs:\n{text}"
    );
    let committed = keys_in(&fs::read(w.key_file()).unwrap(), &w.root.join("s1"));
    assert_eq!(committed.len(), 1);
    // the declaration: the section, the key and its fingerprint under [repository]; no package of its own
    let declaration = fs::read_to_string(w.checkout().join("packaging/conveyor.toml")).unwrap();
    let doc: toml_edit::DocumentMut = declaration.parse().unwrap();
    assert_eq!(
        doc["repository"]["name"].as_str(),
        Some("fixtrepo"),
        "{declaration}"
    );
    assert_eq!(
        doc["repository"]["fingerprint"].as_str(),
        Some(committed[0].as_str()),
        "{declaration}"
    );
    assert_eq!(
        doc["repository"]["key"].as_str(),
        Some("packaging/repo/fixture-arch-repo.asc")
    );
    assert!(doc.get("package").is_none(), "{declaration}");
    // the workflow calls arch-repository.yml with the key, one run at a time
    let workflow = fs::read_to_string(w.checkout().join(".github/workflows/repos.yml")).unwrap();
    assert!(
        workflow.contains(
            "uses: linux-package-distribution-oco/conveyor/.github/workflows/arch-repository.yml@v1"
        ),
        "{workflow}"
    );
    assert!(!workflow.contains("publish.yml"), "{workflow}");
    // a second look finds every step done
    let out = w.command(&["--shared", "fixtrepo"]).output().unwrap();
    let again = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(0), "{again}");
    assert_eq!(again.matches("  done ").count(), 7, "{again}");
    // and the same checkout, asked as a repository of one package, is refused: its workflow is not that
    let out = w.command(&[]).output().unwrap();
    let other = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(1), "{other}");
    assert!(
        other.contains("does not call the conveyor's publish.yml"),
        "{other}"
    );
}

#[test]
fn shared_with_a_package_or_a_section_that_is_not_one_is_refused() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_conveyor"))
            .args(["init-repo", REPO])
            .args(args)
            .env_remove("CONVEYOR_KEY")
            .env_remove("CONVEYOR_CERTIFIER")
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let (code, err) = run(&["--shared", "grenudi", "--package", "osctrl"]);
    assert_eq!(code, Some(2), "{err}");
    assert!(
        err.contains("a shared one (--shared) has none of its own"),
        "{err}"
    );
    for bad in [
        "Grenudi",
        "-x",
        "a b",
        "a/b",
        "[grenudi]",
        "options",
        "core",
        "extra",
        "multilib",
        "core-testing",
    ] {
        let (code, err) = run(&["--shared", bad]);
        assert_eq!(code, Some(2), "--shared {bad}: {err}");
        assert!(err.contains("is not a section of ours"), "{err}");
    }
}
