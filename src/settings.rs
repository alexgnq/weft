//! settings.json in mission control's folder (~/.config/rex/orchestrator). Every key is optional.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A coding agent mission control can start. `command` is its argv; `{model}` and `{prompt}` are
/// filled in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub label: String,
    pub models: Vec<String>,
    pub command: Vec<String>,
}

impl Profile {
    pub fn argv(&self, model: &str, prompt: &str) -> Vec<String> {
        self.command.iter().map(|a| a.replace("{model}", model).replace("{prompt}", prompt)).collect()
    }
}

/// The model family a model comes from: a review is worth most from another family than the author's.
pub fn family(model: &str) -> &'static str {
    let m = model.to_lowercase();
    if m.contains("claude") || m.contains("opus") || m.contains("sonnet") || m.contains("haiku") || m.contains("fable") {
        "anthropic"
    } else if m.contains("gpt") || m.starts_with('o') && m.chars().nth(1).is_some_and(|c| c.is_ascii_digit()) {
        "openai"
    } else if m.contains("gemini") {
        "google"
    } else {
        "other"
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

pub fn default_profiles() -> Vec<Profile> {
    vec![
        Profile {
            id: "claude".into(),
            label: "Claude Code".into(),
            models: s(&["opus", "sonnet"]),
            command: s(&["claude", "--model", "{model}", "{prompt}"]),
        },
        Profile {
            id: "codex".into(),
            label: "Codex".into(),
            models: s(&["gpt-6.2-sol", "gpt-6.1-sol"]),
            command: s(&[
                "codex", "-m", "{model}", "-c", "model_reasoning_effort=high", "-s", "workspace-write", "-c",
                "sandbox_workspace_write.network_access=true", "-a", "on-request", "{prompt}",
            ]),
        },
        Profile {
            id: "copilot".into(),
            label: "Copilot CLI".into(),
            models: s(&["claude-opus-5.5", "gpt-6.2-sol", "claude-sonnet-5.5", "gemini-4-neon"]),
            command: s(&["copilot", "--model", "{model}", "-i", "{prompt}"]),
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// The gh account to use, when it isn't gh's active one.
    pub github_user: Option<String>,
    /// Where mission worktrees go: <worktrees>/<repo>/<branch>.
    pub worktrees: String,
    /// Where clones are looked for: <dir>/<repo name>, with a matching origin.
    pub code_dirs: Vec<String>,
    /// Clones by "owner/name", for those that aren't in a code dir.
    pub repos: BTreeMap<String, String>,
    pub agents: Vec<Profile>,
    /// The implementer and reviewer a new mission starts with: "profile:model".
    pub implementer: String,
    pub reviewer: String,
    /// GitHub searches for the Triage view.
    pub triage: Vec<String>,
    /// Start the reviewer when the implementer has opened its PR, and again after each round.
    pub auto_review: bool,
    /// Rounds after which mission control asks you before reviewing again.
    pub max_rounds: u32,
    pub editor: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            github_user: None,
            worktrees: "~/.worktrees".into(),
            code_dirs: vec!["~/code".into()],
            repos: BTreeMap::new(),
            agents: default_profiles(),
            implementer: "claude:opus".into(),
            reviewer: "codex:gpt-6.2-sol".into(),
            triage: vec!["is:open is:issue assignee:@me archived:false sort:updated-desc".into()],
            auto_review: true,
            max_rounds: 4,
            editor: None,
        }
    }
}

pub fn home() -> PathBuf {
    std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/"))
}

/// "~/x" -> "$HOME/x".
pub fn expand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None if p == "~" => home(),
        None => PathBuf::from(p),
    }
}

pub fn dir() -> PathBuf {
    std::env::var("REXO_DIR").map(PathBuf::from).unwrap_or_else(|_| home().join(".config/rex/orchestrator"))
}

impl Settings {
    pub fn load(dir: &Path) -> (Settings, Option<String>) {
        match std::fs::read_to_string(dir.join("settings.json")) {
            Err(_) => (Settings::default(), None),
            Ok(text) => match serde_json::from_str(&text) {
                Ok(s) => (s, None),
                Err(e) => (Settings::default(), Some(format!("settings.json: {e}"))),
            },
        }
    }

    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.agents.iter().find(|p| p.id == id)
    }

    /// Every "profile:model" there is to choose from.
    pub fn choices(&self) -> Vec<String> {
        self.agents.iter().flat_map(|p| p.models.iter().map(move |m| format!("{}:{m}", p.id))).collect()
    }

    /// The reviewer for an implementer: the configured one when it is of another family, else the
    /// first choice that is.
    pub fn reviewer_for(&self, implementer: &str) -> String {
        let fam = |c: &str| family(c.split_once(':').map_or(c, |x| x.1));
        if fam(&self.reviewer) != fam(implementer) {
            return self.reviewer.clone();
        }
        self.choices().into_iter().find(|c| fam(c) != fam(implementer)).unwrap_or_else(|| self.reviewer.clone())
    }

    pub fn editor(&self) -> String {
        self.editor
            .clone()
            .or_else(|| std::env::var("VISUAL").ok())
            .or_else(|| std::env::var("EDITOR").ok())
            .filter(|e| !e.trim().is_empty())
            .unwrap_or_else(|| "vi".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families() {
        assert_eq!(family("opus"), "anthropic");
        assert_eq!(family("claude-sonnet-5.5"), "anthropic");
        assert_eq!(family("gpt-6.2-sol"), "openai");
        assert_eq!(family("gemini-4-neon"), "google");
    }

    #[test]
    fn the_reviewer_comes_from_another_family() {
        let s = Settings::default();
        assert_eq!(s.reviewer_for("claude:opus"), "codex:gpt-6.2-sol");
        assert_eq!(s.reviewer_for("codex:gpt-6.2-sol"), "claude:opus");
        assert_eq!(s.reviewer_for("copilot:gemini-4-neon"), "codex:gpt-6.2-sol");
    }

    #[test]
    fn argv_fills_in_model_and_prompt() {
        let p = &default_profiles()[0];
        assert_eq!(p.argv("opus", "Read b.md"), vec!["claude", "--model", "opus", "Read b.md"]);
    }

    #[test]
    fn partial_settings_keep_defaults() {
        let s: Settings = serde_json::from_str(r#"{"githubUser":"octo","maxRounds":2}"#).unwrap();
        assert_eq!(s.github_user.as_deref(), Some("octo"));
        assert_eq!(s.max_rounds, 2);
        assert_eq!(s.agents.len(), 3);
    }
}
