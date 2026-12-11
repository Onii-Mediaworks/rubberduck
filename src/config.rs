//! Settings: which clones to learn from, which languages to teach, where the
//! learner's own data lives. Read from a TOML file the learner writes.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const APP: &str = "rubberduck";

#[derive(Debug, Deserialize, Clone)]
pub struct Config {
    /// Folder for the database and practice worktrees. Defaults to the
    /// platform data folder, for example ~/.local/share/rubberduck.
    pub data_dir: Option<PathBuf>,
    /// Languages to teach: any of "rust", "c", "cpp".
    #[serde(default = "default_languages")]
    pub languages: Vec<String>,
    /// Lessons from fixes in git history (the first lesson source).
    #[serde(default)]
    pub history: HistorySource,
    #[serde(default, rename = "repo")]
    pub repos: Vec<Repo>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Repo {
    /// A short name the learner uses in commands.
    pub name: String,
    /// The learner's own clone.
    pub path: PathBuf,
    /// Optional command run in a practice worktree to check a fix,
    /// for example "cargo test -p core".
    pub test_command: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct HistorySource {
    /// Changes bigger than this (in taught languages) are skipped.
    #[serde(default = "default_max_lines")]
    pub max_changed_lines: usize,
    /// Words in a commit message that suggest a fix.
    #[serde(default = "default_keywords")]
    pub keywords: Vec<String>,
}

impl Default for HistorySource {
    fn default() -> Self {
        HistorySource {
            max_changed_lines: default_max_lines(),
            keywords: default_keywords(),
        }
    }
}

fn default_languages() -> Vec<String> {
    vec!["rust".into(), "c".into(), "cpp".into()]
}

fn default_max_lines() -> usize {
    150
}

fn default_keywords() -> Vec<String> {
    [
        "fix",
        "bug",
        "crash",
        "leak",
        "race",
        "overflow",
        "panic",
        "deadlock",
        "hang",
        "segfault",
        "off-by",
        "use after free",
        "double free",
        "null",
        "bound",
        "stale",
        "cancel",
        "poison",
        "reject",
        "refuse",
        "keep",
        "stop",
        "close",
        "release",
        "balance",
        "clippy",
        "lint",
        "warning",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

impl Config {
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(APP)
            .join("config.toml")
    }

    pub fn load(path: &Path) -> Result<Config> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading {} (run `{APP} init` to make one)", path.display()))?;
        let config: Config = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        for lang in &config.languages {
            if language_extensions(lang).is_empty() {
                anyhow::bail!("unknown language {lang:?}; use rust, c or cpp");
            }
        }
        Ok(config)
    }

    pub fn data_dir(&self) -> PathBuf {
        self.data_dir
            .clone()
            .unwrap_or_else(|| dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join(APP))
    }

    pub fn repo(&self, name: &str) -> Result<&Repo> {
        self.repos
            .iter()
            .find(|r| r.name == name)
            .with_context(|| format!("no repo named {name:?} in the config"))
    }

    /// The taught language of a path, if any.
    pub fn language_of(&self, path: &str) -> Option<String> {
        let ext = path.rsplit_once('.')?.1;
        self.languages
            .iter()
            .find(|l| language_extensions(l).contains(&ext))
            .cloned()
    }
}

pub fn language_extensions(lang: &str) -> &'static [&'static str] {
    match lang {
        "rust" => &["rs"],
        "c" => &["c", "h"],
        "cpp" => &["cc", "cpp", "cxx", "hpp", "hh", "hxx"],
        _ => &[],
    }
}

pub const EXAMPLE: &str = r#"# rubberduck settings. Everything this tool learns about you stays in data_dir.

# data_dir = "/home/you/.local/share/rubberduck"

# Languages to teach: rust, c, cpp. Files in other languages are never scanned.
languages = ["rust", "c", "cpp"]

# Lessons from fixes in your git history.
[history]
# Changes bigger than this are skipped as lessons.
max_changed_lines = 150

# One block per clone you want to learn from.
[[repo]]
name = "example"
path = "/home/you/src/example"
# test_command = "cargo test"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_parses() {
        let c: Config = toml::from_str(EXAMPLE).unwrap();
        assert_eq!(c.repos.len(), 1);
        assert_eq!(c.history.max_changed_lines, 150);
    }

    #[test]
    fn languages_map_extensions() {
        let c: Config = toml::from_str("languages = [\"rust\", \"c\"]").unwrap();
        assert_eq!(c.language_of("src/a.rs").as_deref(), Some("rust"));
        assert_eq!(c.language_of("x/y.h").as_deref(), Some("c"));
        assert_eq!(c.language_of("App.kt"), None);
        assert_eq!(c.language_of("a.cpp"), None);
    }
}
