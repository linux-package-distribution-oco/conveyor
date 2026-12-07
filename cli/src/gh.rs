//! GitHub, asked and changed through gh, whose sign-in is the person's: the conveyor keeps no token of
//! its own. The only place the command runs gh.

use std::path::Path;
use std::process::{Child, Command, Stdio};

/// gh, never prompting.
pub struct Gh;

/// What GitHub says of the repository.
pub struct RepoInfo {
    pub private: bool,
    pub empty: bool,
}

/// How the repository's pages are built, when it has pages.
#[derive(PartialEq, Eq, Debug)]
pub enum Pages {
    None,
    Built(String),
}

fn gh() -> Command {
    let mut c = Command::new("gh");
    c.env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1");
    c
}

impl Gh {
    /// gh with these arguments: whether it succeeded, its output and its errors.
    fn run(&self, args: &[&str]) -> Result<(bool, String, String), String> {
        let out = gh()
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run gh: {e}"))?;
        Ok((
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ))
    }

    fn ok(&self, args: &[&str]) -> Result<String, String> {
        match self.run(args)? {
            (true, out, _) => Ok(out),
            (false, _, err) => Err(format!("gh {}: {err}", args.join(" "))),
        }
    }

    /// `gh api PATH`, with None for a 404 (the thing is not there) and an error for anything else.
    fn api_or_absent(&self, path: &str) -> Result<Option<serde_json::Value>, String> {
        match self.run(&["api", path])? {
            (true, out, _) => serde_json::from_str(&out)
                .map(Some)
                .map_err(|e| format!("gh api {path} answered what is not JSON: {e}")),
            (false, _, err) if err.contains("HTTP 404") => Ok(None),
            (false, _, err) => Err(format!("gh api {path}: {err}")),
        }
    }

    pub fn repo(&self, repo: &str) -> Result<Option<RepoInfo>, String> {
        let Some(v) = self.api_or_absent(&format!("repos/{repo}"))? else {
            return Ok(None);
        };
        let private = v["private"]
            .as_bool()
            .ok_or_else(|| format!("GitHub did not say whether {repo} is private"))?;
        let empty = self.ok(&[
            "repo", "view", repo, "--json", "isEmpty", "--jq", ".isEmpty",
        ])? == "true";
        Ok(Some(RepoInfo { private, empty }))
    }

    pub fn create_repo(&self, repo: &str, private: bool, description: &str) -> Result<(), String> {
        let visibility = if private { "--private" } else { "--public" };
        self.ok(&[
            "repo",
            "create",
            repo,
            visibility,
            "--description",
            description,
            "--add-readme",
        ])
        .map(drop)
    }

    pub fn clone_into(&self, repo: &str, dir: &Path) -> Result<(), String> {
        let dir = dir.to_str().ok_or("the checkout's path is not UTF-8")?;
        self.ok(&["repo", "clone", repo, dir]).map(drop)
    }

    pub fn pages(&self, repo: &str) -> Result<Pages, String> {
        Ok(match self.api_or_absent(&format!("repos/{repo}/pages"))? {
            None => Pages::None,
            Some(v) => Pages::Built(v["build_type"].as_str().unwrap_or("legacy").to_string()),
        })
    }

    /// Pages built by GitHub Actions: made so, or switched to it.
    pub fn pages_from_actions(&self, repo: &str, exists: bool) -> Result<(), String> {
        let method = if exists { "PUT" } else { "POST" };
        self.ok(&[
            "api",
            "-X",
            method,
            &format!("repos/{repo}/pages"),
            "-f",
            "build_type=workflow",
        ])
        .map(drop)
    }

    /// Whether GitHub Actions may create (and approve) pull requests in the repository.
    pub fn actions_make_prs(&self, repo: &str) -> Result<Option<bool>, String> {
        Ok(self
            .api_or_absent(&format!("repos/{repo}/actions/permissions/workflow"))?
            .map(|v| v["can_approve_pull_request_reviews"].as_bool() == Some(true)))
    }

    pub fn let_actions_make_prs(&self, repo: &str) -> Result<(), String> {
        let path = format!("repos/{repo}/actions/permissions/workflow");
        let now = self.ok(&["api", &path, "--jq", ".default_workflow_permissions"])?;
        let keep = format!("default_workflow_permissions={now}");
        self.ok(&[
            "api",
            "-X",
            "PUT",
            &path,
            "-f",
            &keep,
            "-F",
            "can_approve_pull_request_reviews=true",
        ])
        .map(drop)
    }

    /// The names of the repository's Actions secrets (never their values: GitHub gives none).
    pub fn secret_names(&self, repo: &str) -> Result<Vec<String>, String> {
        let out = self.ok(&[
            "secret", "list", "-R", repo, "--json", "name", "--jq", ".[].name",
        ])?;
        Ok(out.lines().map(str::to_string).collect())
    }

    /// `gh secret set NAME -R REPO` reading the value from `from` (another program's output): the
    /// value passes from that program to gh and is never held here.
    pub fn set_secret_from(&self, repo: &str, name: &str, from: Stdio) -> Result<Child, String> {
        gh().args(["secret", "set", name, "-R", repo])
            .stdin(from)
            .stdout(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot run gh: {e}"))
    }
}
