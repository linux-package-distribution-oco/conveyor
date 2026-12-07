//! `conveyor arch ...`: the logic of arch-release.yml, in the conveyor's command (decision
//! 2026-12-07-arch-logic-in-the-command). The workflow orchestrates: it builds this command at its own
//! commit, runs each step, and hands the files it writes to the build container.
//!
//! - `conveyor arch repositories --into DIR`: the pacman repositories a package's depends come from
//!   beside Arch's own (REPOSITORIES, TOML), each checked, its key fetched and refused unless the
//!   fingerprint given is a primary key in it; written as DIR/NAME.asc, DIR/fingerprints (one a line)
//!   and DIR/pacman.conf (the sections, SigLevel = Required). With none, DIR is left empty.
//! - `conveyor arch artifact TAG`: the artifact name for a release, made from its tag.

use crate::gpg::{self, Throwaway};
use crate::init_repo::is_section;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

/// One pacman repository the build trusts beside Arch's own, as REPOSITORIES declares it.
#[derive(Debug, PartialEq, Eq)]
pub struct Repository {
    /// Its pacman.conf section.
    pub name: String,
    /// Its Server line, `$arch` kept for pacman.
    pub server: String,
    /// Its signing key's fingerprint, whole: the only key the build trusts for it.
    pub fingerprint: String,
    /// Where its public key is fetched from.
    pub key: String,
}

/// A URL the build may fetch: http or https, and nothing pacman.conf or a shell would read apart.
fn is_url(s: &str) -> bool {
    (s.starts_with("https://") || s.starts_with("http://"))
        && s.len() > "https://".len()
        && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// The repositories REPOSITORIES declares: one [[repository]] each, every field checked. Blank text
/// declares none.
pub fn read_repositories(text: &str) -> Result<Vec<Repository>, String> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("repositories: not TOML: {e}"))?;
    let unknown: Vec<&str> = doc
        .iter()
        .map(|(k, _)| k)
        .filter(|k| *k != "repository")
        .collect();
    if !unknown.is_empty() {
        return Err(format!(
            "repositories: only [[repository]] is read, not {}",
            unknown.join(", ")
        ));
    }
    let tables = doc
        .get("repository")
        .and_then(|i| i.as_array_of_tables())
        .filter(|t| !t.is_empty())
        .ok_or("repositories: no [[repository]]")?;
    let mut out: Vec<Repository> = Vec::new();
    for t in tables.iter() {
        let field = |k: &str| t.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let extra: Vec<&str> = t
            .iter()
            .map(|(k, _)| k)
            .filter(|k| !["name", "server", "fingerprint", "key"].contains(k))
            .collect();
        let r = match (
            field("name"),
            field("server"),
            field("fingerprint"),
            field("key"),
        ) {
            (Some(name), Some(server), Some(fingerprint), Some(key))
                if extra.is_empty()
                    && is_section(&name)
                    && is_url(&server)
                    && gpg::is_fingerprint(&fingerprint)
                    && is_url(&key) =>
            {
                Repository {
                    name,
                    server,
                    fingerprint,
                    key,
                }
            }
            _ => {
                return Err(format!(
                    "repository {}: needs name (a section, none that pacman or Arch has), server (a URL), fingerprint (the whole 40 hex, upper case) and key (a URL), and nothing else",
                    t.to_string().trim().replace('\n', "; ")
                ))
            }
        };
        if out.iter().any(|o| o.name == r.name) {
            return Err(format!(
                "repositories: a section is named twice: {}",
                r.name
            ));
        }
        out.push(r);
    }
    Ok(out)
}

/// The sections pacman.conf gets, after Arch's own: each signed by its key alone.
pub fn pacman_conf(repos: &[Repository]) -> String {
    repos
        .iter()
        .map(|r| {
            format!(
                "\n[{}]\nServer = {}\nSigLevel = Required\n",
                r.name, r.server
            )
        })
        .collect()
}

/// Each repository's key fetched into DIR/NAME.asc, refused unless its fingerprint is a primary key
/// there; then DIR/fingerprints and DIR/pacman.conf. Nothing is written for a refused one.
pub fn trust(repos: &[Repository], dir: &Path, gpg_home_under: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    if repos.is_empty() {
        println!("no repository beside Arch's own");
        return Ok(());
    }
    let home = Throwaway::new(gpg_home_under)?;
    for r in repos {
        let file = dir.join(format!("{}.asc", r.name));
        fetch(&r.key, &file)?;
        if let Err(why) = key_is(&home.keys_in_file(&file)?, &r.fingerprint) {
            let _ = fs::remove_file(&file);
            return Err(format!(
                "[{}] is not trusted: the key at {} {why}",
                r.name, r.key
            ));
        }
        println!(
            "[{}] trusted by its key {} (from {}), at {}",
            r.name, r.fingerprint, r.key, r.server
        );
    }
    let fingerprints: String = repos
        .iter()
        .map(|r| format!("{}\n", r.fingerprint))
        .collect();
    write(&dir.join("fingerprints"), &fingerprints)?;
    write(&dir.join("pacman.conf"), &pacman_conf(repos))
}

/// Whether the keys a file holds (gpg --show-keys, read) make FINGERPRINT a usable primary key: one of
/// them, not revoked, expired or invalid. A subkey's fingerprint is not a primary's. Err says why not.
pub fn key_is(keys: &[gpg::Listed], fingerprint: &str) -> Result<(), String> {
    match keys.iter().find(|k| k.fingerprint == fingerprint) {
        Some(k) if k.unusable() => Err(format!(
            "holds {fingerprint}, but it is {}",
            match k.validity.as_str() {
                "r" => "revoked",
                "e" => "expired",
                _ => "invalid",
            }
        )),
        Some(_) => Ok(()),
        None if keys.is_empty() => Err(format!("is not {fingerprint}: it holds no key")),
        None => Err(format!(
            "is not {fingerprint}: it holds {}",
            keys.iter()
                .map(|k| k.fingerprint.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}
fn write(file: &Path, text: &str) -> Result<(), String> {
    fs::write(file, text).map_err(|e| format!("cannot write {}: {e}", file.display()))
}

/// One URL into FILE, with curl (three tries); a failure names the URL.
fn fetch(url: &str, file: &Path) -> Result<(), String> {
    let status = Command::new("curl")
        .args(["-fsSL", "--retry", "3", "-o"])
        .arg(file)
        .arg(url)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| format!("cannot run curl: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("cannot fetch {url}"))
    }
}

/// The artifact name for a release: arch-release-packages-TAG, each character an artifact name may
/// not hold (" : < > | * ? \ / and line ends) made -, so two calls in one run never collide.
pub fn artifact_name(tag: &str) -> String {
    let safe: String = tag
        .chars()
        .map(|c| {
            if "\":<>|*?\\/\r\n".contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    format!("arch-release-packages-{safe}")
}

#[cfg(test)]
mod tests {
    use super::*;

    // the README's [grenudi] block, as rust-ide-one passes it (grenudi/arch-repository's README)
    const GRENUDI: &str = r#"
[[repository]]
name = "grenudi"
server = "https://grenudi.github.io/arch-repository/$arch"
fingerprint = "9D20247C632A47A6AEEA6753C388B6405FCCD5BE"
key = "https://grenudi.github.io/arch-repository/key.asc"
"#;

    #[test]
    fn the_readme_block_is_one_repository() {
        let r = read_repositories(GRENUDI).unwrap();
        assert_eq!(
            r,
            vec![Repository {
                name: "grenudi".into(),
                server: "https://grenudi.github.io/arch-repository/$arch".into(),
                fingerprint: "9D20247C632A47A6AEEA6753C388B6405FCCD5BE".into(),
                key: "https://grenudi.github.io/arch-repository/key.asc".into(),
            }]
        );
        assert_eq!(
            pacman_conf(&r),
            "\n[grenudi]\nServer = https://grenudi.github.io/arch-repository/$arch\nSigLevel = Required\n"
        );
    }

    #[test]
    fn blank_is_none() {
        assert_eq!(read_repositories("").unwrap(), vec![]);
        assert_eq!(read_repositories("\n  \n").unwrap(), vec![]);
    }

    fn refused(text: &str, saying: &str) {
        let e = read_repositories(text).unwrap_err();
        assert!(e.contains(saying), "{e:?} does not say {saying:?}");
    }

    #[test]
    fn what_is_not_a_repository_is_refused() {
        refused("name = \"grenudi\"", "only [[repository]]");
        refused("[[repositories]]\nname = \"x\"", "only [[repository]]");
        refused("[repository]\nname = \"x\"", "no [[repository]]");
        refused(&GRENUDI.replace("\"grenudi\"", "\"core\""), "needs name");
        refused(
            &GRENUDI.replace("\"grenudi\"", "\"x-testing\""),
            "needs name",
        );
        refused(&GRENUDI.replace("\"grenudi\"", "\"Grenudi\""), "needs name");
        refused(
            &GRENUDI.replace(
                "9D20247C632A47A6AEEA6753C388B6405FCCD5BE",
                "C388B6405FCCD5BE",
            ),
            "needs name",
        );
        refused(
            &GRENUDI.replace(
                "9D20247C632A47A6AEEA6753C388B6405FCCD5BE",
                "9d20247c632a47a6aeea6753c388b6405fccd5be",
            ),
            "needs name",
        );
        refused(
            &GRENUDI.replace(
                "https://grenudi.github.io/arch-repository/key.asc",
                "key.asc",
            ),
            "needs name",
        );
        refused(
            &GRENUDI.replace("/$arch\"", "/$arch\nSigLevel = Never\""),
            "not TOML",
        );
        refused(
            &GRENUDI.replace("/$arch\"", "/$arch\\nSigLevel = Never\""),
            "needs name",
        );
        refused(&format!("{GRENUDI}siglevel = \"Never\"\n"), "nothing else");
        refused(&format!("{GRENUDI}{GRENUDI}"), "named twice");
    }

    // gpg --show-keys --with-colons, captured from an empty gpg home: one key with an encryption
    // subkey and a second key in one file; and a key that has expired
    const TWO: &str = include_str!("../tests/fixtures/show-keys-two-with-subkey.colons");
    const EXPIRED: &str = include_str!("../tests/fixtures/show-keys-expired.colons");

    #[test]
    fn a_primary_key_of_the_file_is_the_key() {
        let keys = gpg::read_colons(TWO, gpg::now());
        assert_eq!(
            key_is(&keys, "4DC6EEB3698AD50AE20931B39463ABA877754827"),
            Ok(())
        );
        assert_eq!(
            key_is(&keys, "DCE0D6666DC1E5529ED1947ED68E717F38E213D0"),
            Ok(())
        );
    }

    #[test]
    fn a_subkey_another_key_or_none_is_not() {
        let keys = gpg::read_colons(TWO, gpg::now());
        let e = key_is(&keys, "0DC85DABC76DEEEE740F02BA39B303CBAD40058A").unwrap_err();
        assert!(
            e.starts_with("is not 0DC85DABC76DEEEE740F02BA39B303CBAD40058A: it holds 4DC6EEB3698AD50AE20931B39463ABA877754827, DCE0D6666DC1E5529ED1947ED68E717F38E213D0"),
            "{e}"
        );
        assert!(key_is(&keys, "877CD0059F26D36310A839BC47339096244D4189").is_err());
        assert_eq!(
            key_is(&[], "877CD0059F26D36310A839BC47339096244D4189"),
            Err("is not 877CD0059F26D36310A839BC47339096244D4189: it holds no key".into())
        );
    }

    #[test]
    fn an_expired_key_is_not() {
        let keys = gpg::read_colons(EXPIRED, gpg::now());
        assert_eq!(
            key_is(&keys, "877CD0059F26D36310A839BC47339096244D4189"),
            Err("holds 877CD0059F26D36310A839BC47339096244D4189, but it is expired".into())
        );
    }
    #[test]
    fn the_artifact_is_named_after_its_tag() {
        assert_eq!(
            artifact_name("nil-v2026.07.23-1"),
            "arch-release-packages-nil-v2026.07.23-1"
        );
        assert_eq!(
            artifact_name("pkg/v1:\"x\"<>|*?\\"),
            "arch-release-packages-pkg-v1--x-------"
        );
    }
}
