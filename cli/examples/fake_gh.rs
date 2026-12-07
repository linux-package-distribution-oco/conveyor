//! A stand-in for gh in the tests: it answers the calls init-repo makes from a state file (FAKE_GH, JSON)
//! and records what it is asked to change there, so a test can read it back. It knows only these calls;
//! any other is refused, so a new call init-repo makes fails the tests until it is taught here.
//!
//! The answers' shapes are GitHub's (REST v3: repos, pages, actions/permissions/workflow), trimmed to
//! the fields init-repo reads.

use serde_json::{json, Value};
use std::io::Read;
use std::process::ExitCode;

fn main() -> ExitCode {
    let path = std::env::var("FAKE_GH").expect("FAKE_GH names the state file");
    let mut state: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({ "repos": {} }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let code = answer(&mut state, &a);
    std::fs::write(&path, serde_json::to_string_pretty(&state).unwrap()).unwrap();
    code
}

fn not_found() -> ExitCode {
    eprintln!("gh: Not Found (HTTP 404)");
    ExitCode::FAILURE
}

fn answer(state: &mut Value, a: &[&str]) -> ExitCode {
    let repos = &mut state["repos"];
    match a {
        ["api", path] => {
            let Some((repo, rest)) = split(path) else {
                return not_found();
            };
            let Some(r) = repos.get(&repo) else {
                return not_found();
            };
            match rest.as_str() {
                "" => println!("{}", json!({ "full_name": repo, "private": r["private"] })),
                "pages" if r["pages"].is_string() => {
                    println!("{}", json!({ "build_type": r["pages"] }))
                }
                "actions/permissions/workflow" => println!(
                    "{}",
                    json!({ "default_workflow_permissions": "read", "can_approve_pull_request_reviews": r["prs"] })
                ),
                _ => return not_found(),
            }
        }
        ["api", path, "--jq", ".default_workflow_permissions"] => {
            let Some((repo, _)) = split(path) else {
                return not_found();
            };
            if repos.get(&repo).is_none() {
                return not_found();
            }
            println!("read");
        }
        ["api", "-X", method, path, "-f", "build_type=workflow"] if path.ends_with("/pages") => {
            let Some((repo, _)) = split(path) else {
                return not_found();
            };
            let Some(r) = repos.get_mut(&repo) else {
                return not_found();
            };
            if (*method == "POST") == r["pages"].is_string() {
                eprintln!(
                    "gh: {method} on pages that {} (HTTP 409)",
                    if r["pages"].is_string() {
                        "exist"
                    } else {
                        "do not exist"
                    }
                );
                return ExitCode::FAILURE;
            }
            r["pages"] = json!("workflow");
        }
        ["api", "-X", "PUT", path, "-f", keep, "-F", "can_approve_pull_request_reviews=true"]
            if path.ends_with("/actions/permissions/workflow")
                && keep.starts_with("default_workflow_permissions=") =>
        {
            let Some((repo, _)) = split(path) else {
                return not_found();
            };
            let Some(r) = repos.get_mut(&repo) else {
                return not_found();
            };
            r["prs"] = json!(true);
        }
        ["repo", "view", repo, "--json", "isEmpty", "--jq", ".isEmpty"] => match repos.get(*repo) {
            Some(r) => println!("{}", r["empty"]),
            None => return not_found(),
        },
        ["repo", "create", repo, visibility, "--description", _, "--add-readme"] => {
            if repos.get(*repo).is_some() {
                eprintln!("gh: {repo} already exists");
                return ExitCode::FAILURE;
            }
            repos[*repo] = json!({ "private": *visibility == "--private", "empty": false, "prs": false, "secrets": {} });
        }
        ["repo", "clone", repo, dir] => {
            if repos.get(*repo).is_none() {
                return not_found();
            }
            let url = format!("https://github.com/{repo}.git");
            let ok = std::process::Command::new("git")
                .args(["init", "-q", dir])
                .status()
                .is_ok_and(|s| s.success())
                && std::process::Command::new("git")
                    .args(["-C", dir, "remote", "add", "origin", &url])
                    .status()
                    .is_ok_and(|s| s.success());
            if !ok {
                return ExitCode::FAILURE;
            }
        }
        ["secret", "list", "-R", repo, "--json", "name", "--jq", ".[].name"] => {
            match repos.get(*repo) {
                Some(r) => {
                    for name in r["secrets"].as_object().into_iter().flat_map(|o| o.keys()) {
                        println!("{name}");
                    }
                }
                None => return not_found(),
            }
        }
        ["secret", "set", name, "-R", repo] => {
            let mut value = String::new();
            std::io::stdin().read_to_string(&mut value).unwrap();
            if std::env::var_os("FAKE_GH_SECRET_FAILS").is_some() {
                eprintln!("gh: failed to set secret (HTTP 502)");
                return ExitCode::FAILURE;
            }
            let Some(r) = repos.get_mut(*repo) else {
                return not_found();
            };
            r["secrets"][*name] = json!(value);
        }
        _ => {
            eprintln!("fake gh: not taught to answer: gh {}", a.join(" "));
            return ExitCode::from(3);
        }
    }
    ExitCode::SUCCESS
}

/// `repos/OWNER/NAME/REST` as (OWNER/NAME, REST).
fn split(path: &str) -> Option<(String, String)> {
    let mut parts = path.strip_prefix("repos/")?.splitn(3, '/');
    let repo = format!("{}/{}", parts.next()?, parts.next()?);
    Some((repo, parts.next().unwrap_or("").to_string()))
}
