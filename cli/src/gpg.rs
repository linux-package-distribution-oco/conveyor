//! gpg: the packaging key is made, checked and exported in a throwaway home of its own, removed when
//! the command ends. The person's own gpg home is only ever asked for the certifier's public half.
//! The private half leaves the throwaway home only as gpg's output, straight into the file or the
//! program it is given to; it is never read here.

use crate::held::Held;
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// One key as gpg lists it with --with-colons: its fingerprint, its validity (field 2: `r` revoked,
/// `e` expired, `i` invalid) and the fingerprints of the keys whose certification on one of its user
/// ids verifies (`sig:!`, class 10x-13x), has not expired and is not revoked on that user id.
pub struct Listed {
    pub fingerprint: String,
    pub validity: String,
    pub certified_by: Vec<String>,
}

impl Listed {
    /// Revoked, expired or invalid: such a key certifies nothing.
    pub fn unusable(&self) -> bool {
        matches!(self.validity.as_str(), "r" | "e" | "i")
    }
}

/// One user id's signatures, as they are read: the good certifications and the revocations, by issuer.
#[derive(Default)]
struct OnUid {
    certified: Vec<String>,
    revoked: Vec<String>,
}

impl OnUid {
    fn close(&mut self, key: Option<&mut Listed>) {
        let OnUid { certified, revoked } = std::mem::take(self);
        if let Some(key) = key {
            key.certified_by
                .extend(certified.into_iter().filter(|c| !revoked.contains(c)));
        }
    }
}

/// The keys gpg's --with-colons listing names, in order; `now` (seconds since 1970) decides which
/// certifications have expired.
pub fn read_colons(listing: &str, now: u64) -> Vec<Listed> {
    let mut keys: Vec<Listed> = Vec::new();
    let mut validity = String::new();
    let mut want_fpr = false;
    let mut uid: Option<OnUid> = None;
    for line in listing.lines() {
        let f: Vec<&str> = line.split(':').collect();
        let field = |i: usize| f.get(i).copied().unwrap_or("");
        let record = field(0);
        if matches!(record, "pub" | "sec" | "sub" | "ssb" | "uid") {
            if let Some(mut open) = uid.take() {
                open.close(keys.last_mut());
            }
        }
        match record {
            "pub" | "sec" => {
                validity = field(1).to_string();
                want_fpr = true;
            }
            "sub" | "ssb" => want_fpr = false,
            "fpr" if want_fpr => {
                keys.push(Listed {
                    fingerprint: field(9).to_string(),
                    validity: validity.clone(),
                    certified_by: Vec::new(),
                });
                want_fpr = false;
            }
            "uid" => uid = Some(OnUid::default()),
            "sig" | "rev" => {
                let Some(open) = uid.as_mut() else { continue };
                // the issuer's fingerprint (field 13); gpg names it on every signature it can check
                let issuer = field(12).to_string();
                let good = field(1) == "!" && !issuer.is_empty();
                let expires = field(6).parse::<u64>().ok();
                let live = expires.is_none_or(|t| t > now);
                let class = field(10);
                if record == "rev" && good {
                    open.revoked.push(issuer);
                } else if good
                    && live
                    && ["10", "11", "12", "13"]
                        .iter()
                        .any(|c| class.starts_with(c))
                {
                    open.certified.push(issuer);
                }
            }
            _ => {}
        }
    }
    if let Some(mut open) = uid.take() {
        open.close(keys.last_mut());
    }
    keys
}

/// Seconds since 1970, now.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A fingerprint as gpg prints it: forty hexadecimal digits, upper case.
pub fn is_fingerprint(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
}

/// A fingerprint written with spaces or lower case, made the way gpg prints it.
pub fn normal_fingerprint(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase()
}

fn gpg_in(home: Option<&Path>) -> Command {
    let mut c = Command::new("gpg");
    if let Some(h) = home {
        c.arg("--homedir").arg(h);
    }
    c.args(["--batch", "--no-tty"]);
    c
}

fn run(mut c: Command, what: &str) -> Result<Vec<u8>, String> {
    let out = c
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run gpg: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!(
            "gpg {what}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// The certifier's public half, from a file or from the person's gpg home; only public material is
/// asked for. Which key the file holds is checked once it is imported ([`Throwaway::usable_certifier`]).
pub fn certifier_public(
    fingerprint: &str,
    file: Option<&Path>,
    home: Option<&Path>,
) -> Result<Vec<u8>, String> {
    let armoured = match file {
        Some(f) => fs::read(f).map_err(|e| format!("cannot read {}: {e}", f.display()))?,
        None => {
            let mut c = gpg_in(home);
            c.args(["--armor", "--export", fingerprint]);
            run(c, "--export (the certifier's public key)")?
        }
    };
    if armoured.is_empty() {
        return Err(format!(
            "no public key {fingerprint} in the gpg keyring{}: name a file holding it with --certifier-key",
            home.map(|h| format!(" of {}", h.display())).unwrap_or_default()
        ));
    }
    Ok(armoured)
}

/// A gpg home of the command's own, mode 700, removed (and its agent stopped) when dropped - and,
/// held by [`crate::held`], when the run is ended by a signal. A home left by a run that was killed
/// outright is swept by the next run.
pub struct Throwaway {
    home: Held,
}

const PREFIX: &str = "conveyor-key-";

impl Throwaway {
    pub fn new(under: &Path) -> Result<Throwaway, String> {
        use std::os::unix::fs::DirBuilderExt;
        static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        sweep_dead(under);
        let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let home = under.join(format!("{PREFIX}{}-{n}", std::process::id()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&home)
            .map_err(|e| format!("cannot make the throwaway gpg home {}: {e}", home.display()))?;
        Ok(Throwaway {
            home: Held::new(home),
        })
    }

    fn gpg(&self) -> Command {
        let mut c = gpg_in(Some(self.home.path()));
        c.args(["--pinentry-mode", "loopback", "--passphrase", ""]);
        c
    }

    fn listed(&self, args: &[&str], what: &str) -> Result<Vec<Listed>, String> {
        let mut c = self.gpg();
        c.arg("--with-colons").args(args);
        Ok(read_colons(&String::from_utf8_lossy(&run(c, what)?), now()))
    }

    /// The keys in an armoured key file, read without importing it.
    pub fn keys_in_file(&self, file: &Path) -> Result<Vec<Listed>, String> {
        let path = file.to_str().ok_or("the key file's path is not UTF-8")?;
        self.listed(&["--show-keys", path], "--show-keys")
    }

    /// A new ed25519 key that signs (and certifies), no passphrase - the CI imports it unattended -
    /// and no subkey: its fingerprint is the one publish.yml compares. Returns its fingerprint.
    pub fn make_key(&self, uid: &str, expires: &str) -> Result<String, String> {
        let mut c = self.gpg();
        c.args(["--quick-gen-key", uid, "ed25519", "sign", expires]);
        run(c, "--quick-gen-key")?;
        let keys = self.listed(&["--list-secret-keys"], "--list-secret-keys")?;
        match keys.as_slice() {
            [one] => Ok(one.fingerprint.clone()),
            _ => Err(format!(
                "the throwaway home holds {} keys, not the one just made",
                keys.len()
            )),
        }
    }

    /// The public half, armoured, written to `file`.
    pub fn export_public(&self, fingerprint: &str, file: &Path) -> Result<(), String> {
        let mut c = self.gpg();
        c.args(["--armor", "--export", fingerprint]);
        let armoured = run(c, "--export")?;
        fs::write(file, armoured).map_err(|e| format!("cannot write {}: {e}", file.display()))
    }

    pub fn import(&self, armoured: &[u8]) -> Result<(), String> {
        use std::io::Write;
        let mut child = self
            .gpg()
            .args(["--import"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot run gpg: {e}"))?;
        child
            .stdin
            .take()
            .ok_or("gpg --import took no input")?
            .write_all(armoured)
            .map_err(|e| format!("gpg --import: {e}"))?;
        let out = child
            .wait_with_output()
            .map_err(|e| format!("gpg --import: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "gpg --import: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }

    /// The certifier, imported here, is the key asked for and neither revoked nor expired.
    pub fn usable_certifier(&self, fingerprint: &str) -> Result<(), String> {
        let keys = self
            .listed(&["--list-keys", fingerprint], "--list-keys")
            .map_err(|_| format!("the certifier's public key given is not {fingerprint}"))?;
        match keys.iter().find(|k| k.fingerprint == fingerprint) {
            None => Err(format!(
                "the certifier's public key given is not {fingerprint}"
            )),
            Some(k) if k.unusable() => Err(format!(
                "the certifier {fingerprint} is revoked, expired or invalid: it certifies nothing"
            )),
            Some(_) => Ok(()),
        }
    }

    /// The key as this home sees it, with whose certifications on it verify.
    pub fn checked(&self, fingerprint: &str) -> Result<Vec<Listed>, String> {
        self.listed(&["--check-sigs", fingerprint], "--check-sigs")
    }

    /// gpg writing the private half, armoured, to `to`; the caller waits for it.
    pub fn export_private_to(&self, fingerprint: &str, to: Stdio) -> Result<Child, String> {
        self.gpg()
            .args(["--armor", "--export-secret-keys", fingerprint])
            .stdin(Stdio::null())
            .stdout(to)
            .spawn()
            .map_err(|e| format!("cannot run gpg: {e}"))
    }
}

/// Throwaway homes under `under` whose run is gone (killed outright, so it could not remove its own).
fn sweep_dead(under: &Path) {
    let Ok(entries) = fs::read_dir(under) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(pid) = name.strip_prefix(PREFIX).and_then(|r| r.split('-').next()) else {
            continue;
        };
        if pid.parse::<u32>().is_ok() && !Path::new("/proc").join(pid).exists() {
            drop(Held::new(entry.path()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Captured from gpg 2.4.9, 2026-12-07: `gpg --with-colons --check-sigs FPR` of a throwaway packaging key
    // certified by a throwaway "test certifier" key (`--quick-sign-key`), both public halves imported.
    const CHECKED: &str = "\
tru::1:1796604336:1859676336:3:1:5
pub:u:255:22:DE8BB64A85AB8880:1796604336:1859676336::u:::scSC:::::ed25519:::0:
fpr:::::::::4D4F75FA87457361EE702A57DE8BB64A85AB8880:
uid:u::::1796604336::51BB5619B3A8F9376422C5C855550B0CFF586871::grenudi/fixture-arch package repository::::::::::0:
sig:!::22:DE8BB64A85AB8880:1796604336::::grenudi/fixture-arch package repository:13x::4D4F75FA87457361EE702A57DE8BB64A85AB8880:::10:
sig:!::22:8B596F79B1C20730:1796604336::::test certifier:10x::4D4E237E7F8A7A69895DFA7C8B596F79B1C20730:::10:
";

    // Captured from gpg 2.4.9, 2026-12-07, as CHECKED: the certification made with
    // --default-cert-expire seconds=1, listed two seconds later.
    const EXPIRED: &str = "\
pub:-:255:22:FB9C3C349953F1DF:1796604943:1859676943::-:::scSC:::::ed25519:::0:
fpr:::::::::65F70FD60A6CCD8A8141987CFB9C3C349953F1DF:
uid:-::::1796604943::51BB5619B3A8F9376422C5C855550B0CFF586871::grenudi/fixture-arch package repository::::::::::0:
sig:!::22:FB9C3C349953F1DF:1796604943::::grenudi/fixture-arch package repository:13x::65F70FD60A6CCD8A8141987CFB9C3C349953F1DF:::10:
sig:!::22:676B69D0D7178276:1796604943:1796604944:::test certifier:10x::6FBA4F10724314FC525BB0E2676B69D0D7178276:::10:
";

    // Captured from gpg 2.4.9, 2026-12-07, as CHECKED: certified, then --quick-revoke-sig by the certifier.
    const REVOKED: &str = "\
pub:f:255:22:FB9C3C349953F1DF:1796604943:1859676943::-:::scSC:::::ed25519:::0:
fpr:::::::::65F70FD60A6CCD8A8141987CFB9C3C349953F1DF:
uid:f::::1796604943::51BB5619B3A8F9376422C5C855550B0CFF586871::grenudi/fixture-arch package repository::::::::::0:
rev:!::22:676B69D0D7178276:1796604945::::test certifier:30x,00::6FBA4F10724314FC525BB0E2676B69D0D7178276:::10:
sig:!::22:FB9C3C349953F1DF:1796604943::::grenudi/fixture-arch package repository:13x::65F70FD60A6CCD8A8141987CFB9C3C349953F1DF:::10:
sig:!::22:676B69D0D7178276:1796604945::::test certifier:10x::6FBA4F10724314FC525BB0E2676B69D0D7178276:::10:
";

    const SELF_B: &str = "65F70FD60A6CCD8A8141987CFB9C3C349953F1DF";
    const CERTIFIER_B: &str = "6FBA4F10724314FC525BB0E2676B69D0D7178276";

    #[test]
    fn a_good_certification_on_a_user_id_is_read_by_its_issuers_fingerprint() {
        let keys = read_colons(CHECKED, 1796604336);
        assert_eq!(keys.len(), 1);
        assert_eq!(
            keys[0].fingerprint,
            "4D4F75FA87457361EE702A57DE8BB64A85AB8880"
        );
        assert_eq!(
            keys[0].certified_by,
            [
                "4D4F75FA87457361EE702A57DE8BB64A85AB8880",
                "4D4E237E7F8A7A69895DFA7C8B596F79B1C20730"
            ]
        );
        let unchecked = CHECKED.replace("sig:!::22:8B59", "sig:?::22:8B59");
        assert_eq!(
            read_colons(&unchecked, 1796604336)[0].certified_by,
            ["4D4F75FA87457361EE702A57DE8BB64A85AB8880"]
        );
    }

    #[test]
    fn an_expired_certification_counts_only_before_it_expires() {
        assert_eq!(read_colons(EXPIRED, 1796604946)[0].certified_by, [SELF_B]);
        assert_eq!(
            read_colons(EXPIRED, 1796604943)[0].certified_by,
            [SELF_B, CERTIFIER_B]
        );
    }

    #[test]
    fn a_revoked_certification_does_not_count() {
        let keys = read_colons(REVOKED, 1796604946);
        assert_eq!(keys[0].certified_by, [SELF_B]);
        assert_eq!(keys[0].validity, "f");
        assert!(!keys[0].unusable());
    }

    #[test]
    fn fingerprints_are_read_the_way_gpg_prints_them() {
        let spaced = "BE10 8B81 0C24 9539 A737  00B0 B816 2440 3236 590D";
        assert_eq!(
            normal_fingerprint(spaced),
            "BE108B810C249539A73700B0B81624403236590D"
        );
        assert!(is_fingerprint(&normal_fingerprint(spaced)));
        assert!(!is_fingerprint("FINGERPRINT"));
    }
}
