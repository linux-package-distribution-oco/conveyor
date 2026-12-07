//! The two files a project keeps to call the conveyor: its declaration (packaging/conveyor.toml) and
//! the workflow that calls publish.yml@v1. Written when absent; when present, read and checked -
//! never rewritten, but for the one field init-repo owns, the key's fingerprint.

use std::fs;
use std::path::Path;

pub const DECLARATION: &str = "packaging/conveyor.toml";
pub const WORKFLOWS: &str = ".github/workflows";
pub const WORKFLOW: &str = ".github/workflows/repos.yml";
pub const CONVEYOR_WORKFLOWS: &str = "linux-package-distribution-oco/conveyor/.github/workflows/";

/// The conveyor's workflow the repository calls: publish.yml for a project's own package,
/// arch-repository.yml for a shared repository.
pub fn called(shared: bool) -> &'static str {
    if shared {
        "arch-repository.yml"
    } else {
        "publish.yml"
    }
}

/// The declaration's table that holds the key: [package], or [repository] in a shared one.
pub fn table(shared: bool) -> &'static str {
    if shared {
        "repository"
    } else {
        "package"
    }
}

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

/// The declaration's key and fingerprint, as its TABLE ([package] or [repository]) says them.
pub fn read_declaration(checkout: &Path, table: &str) -> Result<Declared, String> {
    let path = checkout.join(DECLARATION);
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(Declared::Absent);
    };
    let doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("{DECLARATION} is not TOML: {e}"))?;
    let field = |k: &str| {
        doc.get(table)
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

/// A new shared repository's declaration: its section, its key and its page's title, and how a package
/// is taken - none yet: each is added by hand, by its project and release.
pub fn new_shared_declaration(section: &str, repo_name: &str, fingerprint: &str) -> String {
    format!(
        "# What {repo_name} serves: read by the package conveyor
# (https://github.com/linux-package-distribution-oco/conveyor, arch-repository.yml). Each project builds
# and tests its own packages and attaches them, unsigned, to its release (arch-release.yml); this
# repository takes the ones listed below, checks them, signs them with its one key and serves them.
[repository]
name = \"{section}\"   # the pacman section and its database: apart from every package name
fingerprint = \"{fingerprint}\"
key = \"{key}\"
title = \"[{section}] packages\"

# One [[take]] per package: its name, the project that releases it, and which release (\"latest\", the
# newest, or a tag). A name core or extra has is refused.
# [[take]]
# package = \"NAME\"
# project = \"OWNER/REPOSITORY\"
# release = \"latest\"
",
        key = key_path(repo_name)
    )
}

/// The declaration with TABLE.fingerprint set, every other byte kept.
pub fn set_fingerprint(checkout: &Path, table: &str, fingerprint: &str) -> Result<(), String> {
    let path = checkout.join(DECLARATION);
    let text = fs::read_to_string(&path).map_err(|e| format!("cannot read {DECLARATION}: {e}"))?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("{DECLARATION} is not TOML: {e}"))?;
    let package = doc
        .get_mut(table)
        .and_then(|p| p.as_table_like_mut())
        .ok_or_else(|| format!("{DECLARATION} has no [{table}]"))?;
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

/// Which workflow calls the conveyor's publish.yml (or, shared, arch-repository.yml), passing it
/// REPO_SIGNING_KEY.
#[derive(Debug, PartialEq, Eq)]
pub enum Caller {
    /// No workflow does, and repos.yml is free to write.
    None,
    /// This workflow does, at this ref.
    Calls { file: String, at: String },
    /// repos.yml is there and does not call it: not overwritten.
    Other,
}

pub fn find_caller(checkout: &Path, shared: bool) -> Result<Caller, String> {
    let prefix = format!("{CONVEYOR_WORKFLOWS}{}@", called(shared));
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
            if let (Some(at), true) = (uses.strip_prefix(prefix.as_str()), passes_key) {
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

/// The workflow that publishes every release through the conveyor (the one osctrl-arch was set up
/// with), or, shared, the one that takes, signs and serves the declared packages.
pub fn new_workflow(shared: bool) -> &'static str {
    if shared {
        include_str!("repos-shared.yml")
    } else {
        include_str!("repos.yml")
    }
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
            read_declaration(&d, "package").unwrap(),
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
        set_fingerprint(&d, "package", "4D4F75FA87457361EE702A57DE8BB64A85AB8880").unwrap();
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
        assert_eq!(find_caller(&d, false).unwrap(), Caller::None);
        write_new(&d, WORKFLOW, new_workflow(false)).unwrap();
        assert_eq!(
            find_caller(&d, false).unwrap(),
            Caller::Calls {
                file: WORKFLOW.into(),
                at: "v1".into()
            }
        );
        fs::write(d.join(WORKFLOW), "name: x\non: push\njobs: {}\n").unwrap();
        assert_eq!(find_caller(&d, false).unwrap(), Caller::Other);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_shared_declaration_holds_its_key_in_repository_and_takes_nothing_yet() {
        let d = dir("shared");
        write_new(
            &d,
            DECLARATION,
            &new_shared_declaration("grenudi", "arch-repository", "AB"),
        )
        .unwrap();
        assert_eq!(
            read_declaration(&d, "repository").unwrap(),
            Declared::Present {
                key: Some("packaging/repo/arch-repository-repo.asc".into()),
                fingerprint: Some("AB".into())
            }
        );
        let doc: toml_edit::DocumentMut = fs::read_to_string(d.join(DECLARATION))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(doc["repository"]["name"].as_str(), Some("grenudi"));
        assert!(doc.get("take").is_none() && doc.get("package").is_none());
        set_fingerprint(&d, "repository", "CD").unwrap();
        assert_eq!(
            read_declaration(&d, "repository").unwrap(),
            Declared::Present {
                key: Some("packaging/repo/arch-repository-repo.asc".into()),
                fingerprint: Some("CD".into())
            }
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_shared_workflow_calls_arch_repository_and_is_not_taken_for_publish() {
        let d = dir("wf-shared");
        write_new(&d, WORKFLOW, new_workflow(true)).unwrap();
        assert_eq!(
            find_caller(&d, true).unwrap(),
            Caller::Calls {
                file: WORKFLOW.into(),
                at: "v1".into()
            }
        );
        // a shared repository's workflow is no caller of publish.yml, and the other way round
        assert_eq!(find_caller(&d, false).unwrap(), Caller::Other);
        fs::write(d.join(WORKFLOW), new_workflow(false)).unwrap();
        assert_eq!(find_caller(&d, true).unwrap(), Caller::Other);
        fs::remove_dir_all(&d).unwrap();
    }
}
