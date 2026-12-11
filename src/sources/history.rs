//! Lessons from fixes in git history. A small commit that fixed something
//! in a taught language becomes a lesson: the learner reads the code as it
//! was just before the commit, finds what was wrong, fixes it, and compares.

use crate::concepts::Library;
use crate::config::{Config, Repo};
use crate::db::{FileRef, NewLesson};
use crate::git;
use anyhow::Result;

pub struct Candidate {
    pub commit: String,
    pub parent: String,
    pub subject: String,
    pub body: String,
    /// (path, added + deleted lines) for files in taught languages.
    pub files: Vec<(String, usize)>,
}

const SKIP_SUBJECT: &[&str] = &["format", "merge", "revert", "bump", "release", "version "];
/// Formatter runs, judged from the subject only: a body often mentions a
/// formatter as one of the checks it ran.
const SKIP_IN_SUBJECT: &[&str] = &["rustfmt", "clang-format", "cargo fmt"];
/// Phrases anywhere in the message that say nothing in behaviour changed.
const SKIP_ANYWHERE: &[&str] = &[
    "formatter output",
    "formatting only",
    "no code change",
    "no functional change",
];

/// Reads `git log` for every branch and keeps commits that look like small fixes.
pub fn candidates(config: &Config, repo: &Repo) -> Result<Vec<Candidate>> {
    let log = git::run(
        &repo.path,
        &[
            "log",
            "--all",
            "--no-merges",
            "--no-renames",
            "--numstat",
            "--format=%x1e%H%x1f%P%x1f%s%x1f%b%x1d",
        ],
    )?;
    let mut out = Vec::new();
    for record in log.split('\u{1e}').filter(|r| !r.trim().is_empty()) {
        let Some((head, stats)) = record.split_once('\u{1d}') else {
            continue;
        };
        let fields: Vec<&str> = head.splitn(4, '\u{1f}').collect();
        if fields.len() < 4 {
            continue;
        }
        let parents: Vec<&str> = fields[1].split_whitespace().collect();
        if parents.len() != 1 {
            continue;
        }
        let subject = fields[2].trim().to_string();
        let body = fields[3].trim().to_string();
        if !looks_like_fix(config, &subject, &body) {
            continue;
        }
        let mut files = Vec::new();
        for line in stats.lines() {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() != 3 {
                continue;
            }
            let (Ok(a), Ok(d)) = (cols[0].parse::<usize>(), cols[1].parse::<usize>()) else {
                continue;
            };
            if config.language_of(cols[2]).is_some() {
                files.push((cols[2].to_string(), a + d));
            }
        }
        let total: usize = files.iter().map(|f| f.1).sum();
        if files.is_empty() || total > config.history.max_changed_lines {
            continue;
        }
        out.push(Candidate {
            commit: fields[0].to_string(),
            parent: parents[0].to_string(),
            subject,
            body,
            files,
        });
    }
    Ok(out)
}

pub fn looks_like_fix(config: &Config, subject: &str, body: &str) -> bool {
    let s = subject.to_lowercase();
    let all = format!("{s}\n{}", body.to_lowercase());
    if SKIP_SUBJECT.iter().any(|p| s.starts_with(p))
        || SKIP_IN_SUBJECT.iter().any(|p| s.contains(p))
        || SKIP_ANYWHERE.iter().any(|p| all.contains(p))
    {
        return false;
    }
    config
        .history
        .keywords
        .iter()
        .any(|k| contains_word(&all, &k.to_lowercase()))
}

/// True if `word` appears in `text` starting at a word boundary ("fix" matches
/// "fixes" and "fixed" but not "prefix").
fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word)
        .any(|(i, _)| i == 0 || !text[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric()))
}

/// Turns candidates into lessons, reading each diff to tag concepts and find
/// the lines to point at.
pub fn lessons(config: &Config, repo: &Repo, lib: &Library) -> Result<Vec<NewLesson>> {
    let mut out = Vec::new();
    for c in candidates(config, repo)? {
        let paths: Vec<&str> = c.files.iter().map(|f| f.0.as_str()).collect();
        let mut args = vec!["show", "--format=", "--unified=0", c.commit.as_str(), "--"];
        args.extend(paths.iter().copied());
        let diff = git::run(&repo.path, &args)?;

        let mut files = Vec::new();
        for (path, _) in &c.files {
            // Only files that existed before the fix have code to read.
            if git::show_file(&repo.path, &c.parent, path).is_none() {
                continue;
            }
            let ranges = git::old_hunk_ranges(&repo.path, &c.commit, path)?;
            if !ranges.is_empty() {
                files.push(FileRef {
                    path: path.clone(),
                    ranges,
                });
            }
        }
        if files.is_empty() {
            continue;
        }
        let language = main_language(config, &c.files);
        let changed: usize = c.files.iter().map(|f| f.1).sum();
        let text = format!("{}\n{}\n{}", c.subject, c.body, changed_lines(&diff));
        let concepts = lib.tag(&text, &language, 3);
        let level = lib.level(&concepts, changed);
        out.push(NewLesson {
            fingerprint: super::fingerprint(&["history", &c.commit]),
            source: "history".into(),
            kind: "fix".into(),
            repo: repo.name.clone(),
            commit_id: c.commit,
            base_commit: c.parent,
            language,
            files,
            title: c.subject,
            rule: None,
            level,
            concepts,
            added_by: "scan".into(),
        });
    }
    Ok(out)
}

fn main_language(config: &Config, files: &[(String, usize)]) -> String {
    let mut totals: Vec<(String, usize)> = Vec::new();
    for (path, n) in files {
        if let Some(lang) = config.language_of(path) {
            match totals.iter_mut().find(|t| t.0 == lang) {
                Some(t) => t.1 += n,
                None => totals.push((lang, *n)),
            }
        }
    }
    totals
        .into_iter()
        .max_by_key(|t| t.1)
        .map(|t| t.0)
        .unwrap_or_else(|| "rust".into())
}

/// Just the + and - lines of a diff, for concept matching.
fn changed_lines(diff: &str) -> String {
    diff.lines()
        .filter(|l| (l.starts_with('+') || l.starts_with('-')) && !l.starts_with("+++") && !l.starts_with("---"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        toml::from_str("languages = [\"rust\", \"c\"]").unwrap()
    }

    #[test]
    fn fix_words_need_a_word_start() {
        let c = cfg();
        assert!(looks_like_fix(&c, "Fix the cursor past the end", ""));
        assert!(looks_like_fix(&c, "Stop retrying a failed mixer", ""));
        assert!(!looks_like_fix(&c, "Add a prefix option", ""));
        assert!(!looks_like_fix(&c, "Formatting only, fix nothing", ""));
        assert!(!looks_like_fix(&c, "Apply rustfmt to the fix module", ""));
        assert!(looks_like_fix(
            &c,
            "Reject a late exchange",
            "Validation: rustfmt and diff check"
        ));
    }
}
