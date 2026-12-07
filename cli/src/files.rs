//! The two files a project keeps to call the conveyor: its declaration (packaging/conveyor.toml) and
//! the workflow that calls publish.yml@v1. Written when absent; when present, read and checked -
//! never rewritten, but for the one field init-repo owns, the key's fingerprint.

use std::fs;
use std::path::Path;

pub const DECLARATION: &str = "packaging/conveyor.toml";
pub const WORKFLOWS: &str = ".github/workflows";
pub const WORKFLOW: &str = ".github/workflows/repos.yml";
pub const PUBLISH: &str = "linux-package-distribution-oco/conveyor/.github/workflows/publish.yml@";

/// Where the repository's public key is committed.
pub fn key_path(name: &str) -> String {
    format!("packaging/repo/{name}-repo.asc")
}

/// What the declaration says of the key, as far as init-repo is concerned.
#[derive(Debug, PartialEq, Eq)]
pub enum Declared {
    Absent,
    /// The declaration's key path and fingerprint, as written.
    Present {
        key: Option<String>,
        fingerprint: Option<String>,
    },
}

pub fn read_declaration(checkout: &Path) -> Result<Declared, String> {
    let path = checkout.join(DECLARATION);
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(Declared::Absent);
    };
    let doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("{DECLARATION} is not TOML: {e}"))?;
    let field = |k: &str| {
        doc.get("package")
            .and_then(|p| p.get(k))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };
    Ok(Declared::Present {
        key: field("key"),
        fingerprint: field("fingerprint"),
    })
}

/// A new declaration: the package, its key, its PKGBUILD and its page's title.
pub fn new_declaration(package: &str, repo_name: &str, fingerprint: &str) -> String {
    format!(
        "# How {repo_name} is delivered: read by the package conveyor
# (https://github.com/linux-package-distribution-oco/conveyor). The PKGBUILD, the public key and the
# install test stay here; building, signing, checking and publishing live in the conveyor.
[package]
name = \"{package}\"
tag-prefix = \"v\"
fingerprint = \"{fingerprint}\"
key = \"{key}\"

[arch]
pkgbuild = \"packaging/arch/PKGBUILD\"

[site]
title = \"{repo_name} packages\"
# verify = \"packaging/test/repo-snippet.sh\"   # the page's install lines, run against the live repository
",
        key = key_path(repo_name)
    )
}

/// The declaration with `package.fingerprint` set, every other byte kept.
pub fn set_fingerprint(checkout: &Path, fingerprint: &str) -> Result<(), String> {
    let path = checkout.join(DECLARATION);
    let text = fs::read_to_string(&path).map_err(|e| format!("cannot read {DECLARATION}: {e}"))?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("{DECLARATION} is not TOML: {e}"))?;
    let package = doc
        .get_mut("package")
        .and_then(|p| p.as_table_like_mut())
        .ok_or_else(|| format!("{DECLARATION} has no [package]"))?;
    match package
        .get_mut("fingerprint")
        .and_then(|v| v.as_value_mut())
    {
        Some(v) => {
            let decor = v.decor().clone();
            *v = toml_edit::Value::from(fingerprint);
            *v.decor_mut() = decor;
        }
        None => {
            package.insert("fingerprint", toml_edit::value(fingerprint));
        }
    }
    fs::write(&path, doc.to_string()).map_err(|e| format!("cannot write {DECLARATION}: {e}"))
}

pub fn write_new(checkout: &Path, relative: &str, text: &str) -> Result<(), String> {
    let path = checkout.join(relative);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()))
        .map_err(|e| format!("cannot write {relative}: {e}"))
}

/// Which workflow calls the conveyor's publish.yml, passing it REPO_SIGNING_KEY.
#[derive(Debug, PartialEq, Eq)]
pub enum Caller {
    /// No workflow does, and repos.yml is free to write.
    None,
    /// This workflow does, at this ref.
    Calls { file: String, at: String },
    /// repos.yml is there and does not call it: not overwritten.
    Other,
}

pub fn find_caller(checkout: &Path) -> Result<Caller, String> {
    let dir = checkout.join(WORKFLOWS);
    let mut files: Vec<_> = match fs::read_dir(&dir) {
        Ok(entries) => entries.filter_map(|e| e.ok()).map(|e| e.path()).collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    for path in files
        .iter()
        .filter(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("yml" | "yaml")))
    {
        let text =
            fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let doc: serde_yaml::Value = serde_yaml::from_str(&text)
            .map_err(|e| format!("{} is not YAML: {e}", path.display()))?;
        let Some(jobs) = doc.get("jobs").and_then(|j| j.as_mapping()) else {
            continue;
        };
        for job in jobs.values() {
            let uses = job.get("uses").and_then(|u| u.as_str()).unwrap_or("");
            let passes_key = job
                .get("secrets")
                .and_then(|s| s.get("REPO_SIGNING_KEY"))
                .is_some();
            if let (Some(at), true) = (uses.strip_prefix(PUBLISH), passes_key) {
                let file = path
                    .strip_prefix(checkout)
                    .unwrap_or(path)
                    .display()
                    .to_string();
                return Ok(Caller::Calls {
                    file,
                    at: at.to_string(),
                });
            }
        }
    }
    Ok(if checkout.join(WORKFLOW).exists() {
        Caller::Other
    } else {
        Caller::None
    })
}

/// The workflow that publishes every release through the conveyor (the one osctrl-arch was set up with).
pub fn new_workflow() -> &'static str {
    include_str!("repos.yml")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("conveyor-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_new_declaration_reads_back_with_its_key_and_fingerprint() {
        let d = dir("decl");
        write_new(
            &d,
            DECLARATION,
            &new_declaration("osctrl", "osctrl-arch", "AB"),
        )
        .unwrap();
        assert_eq!(
            read_declaration(&d).unwrap(),
            Declared::Present {
                key: Some("packaging/repo/osctrl-arch-repo.asc".into()),
                fingerprint: Some("AB".into())
            }
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn setting_the_fingerprint_keeps_every_other_line() {
        let d = dir("set");
        // osctrl-arch's declaration as committed on its branch first-package (2026-12-07)
        let osctrl = include_str!("../tests/osctrl-arch.conveyor.toml");
        write_new(&d, DECLARATION, osctrl).unwrap();
        set_fingerprint(&d, "4D4F75FA87457361EE702A57DE8BB64A85AB8880").unwrap();
        let after = fs::read_to_string(d.join(DECLARATION)).unwrap();
        assert_eq!(
            after,
            osctrl.replace(
                "fingerprint = \"FINGERPRINT\"",
                "fingerprint = \"4D4F75FA87457361EE702A57DE8BB64A85AB8880\""
            )
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_new_workflow_is_found_as_the_caller() {
        let d = dir("wf");
        assert_eq!(find_caller(&d).unwrap(), Caller::None);
        write_new(&d, WORKFLOW, new_workflow()).unwrap();
        assert_eq!(
            find_caller(&d).unwrap(),
            Caller::Calls {
                file: WORKFLOW.into(),
                at: "v1".into()
            }
        );
        fs::write(d.join(WORKFLOW), "name: x\non: push\njobs: {}\n").unwrap();
        assert_eq!(find_caller(&d).unwrap(), Caller::Other);
        fs::remove_dir_all(&d).unwrap();
    }
}
