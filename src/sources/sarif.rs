//! Lessons from analyzer findings. SARIF is the shared JSON format that
//! clippy (through clippy-sarif), clang-tidy (through converters), cppcheck
//! and many others can write, so one reader covers them all.
//!
//! A finding is not proof of a bug. Each one becomes a `triage` lesson: the
//! learner decides whether it is real, and why.

use crate::concepts::Library;
use crate::config::{Config, Repo};
use crate::db::{FileRef, NewLesson};
use crate::git;
use anyhow::{Context, Result};
use serde_json::Value;
use std::path::Path;

/// Rule prefixes skipped by default because they flag ordinary, correct code
/// far more often than real problems.
pub const NOISY_RULES: &[&str] = &[
    "clang-analyzer-security.insecureAPI",
    "bugprone-easily-swappable-parameters",
    "bugprone-reserved-identifier",
];

pub struct Finding {
    pub rule: String,
    pub message: String,
    pub path: String,
    pub line: u32,
}

pub fn read(text: &str, repo_root: &Path) -> Result<Vec<Finding>> {
    let doc: Value = serde_json::from_str(text).context("not valid SARIF JSON")?;
    let mut out = Vec::new();
    let root = repo_root.to_string_lossy().trim_end_matches('/').to_string();
    for run in doc["runs"].as_array().into_iter().flatten() {
        for result in run["results"].as_array().into_iter().flatten() {
            let rule = result["ruleId"].as_str().unwrap_or("unknown").to_string();
            let message = result["message"]["text"].as_str().unwrap_or("").to_string();
            let loc = &result["locations"][0]["physicalLocation"];
            let Some(uri) = loc["artifactLocation"]["uri"].as_str() else {
                continue;
            };
            let line = loc["region"]["startLine"].as_u64().unwrap_or(1) as u32;
            let mut path = uri.trim_start_matches("file://").to_string();
            if let Some(rest) = path.strip_prefix(&format!("{root}/")) {
                path = rest.to_string();
            }
            out.push(Finding {
                rule,
                message,
                path,
                line,
            });
        }
    }
    Ok(out)
}

pub fn lessons(config: &Config, repo: &Repo, sarif_text: &str, lib: &Library) -> Result<Vec<NewLesson>> {
    let head = git::head(&repo.path)?;
    let mut out = Vec::new();
    for f in read(sarif_text, &repo.path)? {
        if NOISY_RULES.iter().any(|p| f.rule.starts_with(p)) {
            continue;
        }
        let Some(language) = config.language_of(&f.path) else {
            continue;
        };
        let line_text = git::show_file(&repo.path, &head, &f.path)
            .and_then(|t| {
                t.lines()
                    .nth(f.line.saturating_sub(1) as usize)
                    .map(|l| l.trim().to_string())
            })
            .unwrap_or_default();
        let mut concepts = vec!["analyzer-triage".to_string()];
        concepts.extend(lib.tag(&format!("{} {} {}", f.rule, f.message, line_text), &language, 2));
        concepts.dedup();
        let level = lib.level(&concepts, 0);
        out.push(NewLesson {
            fingerprint: super::fingerprint(&["analyzer", &repo.name, &f.rule, &f.path, &line_text]),
            source: "analyzer".into(),
            kind: "triage".into(),
            repo: repo.name.clone(),
            commit_id: head.clone(),
            base_commit: head.clone(),
            language,
            files: vec![FileRef {
                path: f.path.clone(),
                ranges: vec![(f.line, f.line)],
            }],
            title: f.message.lines().next().unwrap_or(&f.rule).to_string(),
            rule: Some(f.rule),
            level,
            concepts,
            added_by: "scan".into(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_results_and_strips_repo_root() {
        let text = r#"{"version":"2.1.0","runs":[{"results":[
          {"ruleId":"clang-analyzer-core.NullDereference","message":{"text":"Access to field results in a dereference of a null pointer"},
           "locations":[{"physicalLocation":{"artifactLocation":{"uri":"file:///work/proj/src/a.c"},"region":{"startLine":42}}}]}
        ]}]}"#;
        let f = read(text, Path::new("/work/proj")).unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].path, "src/a.c");
        assert_eq!(f[0].line, 42);
    }
}
