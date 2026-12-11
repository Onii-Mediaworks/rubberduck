//! Turning a stored pointer into something to learn from: what the learner
//! sees, the hint ladder, the reveal, and the fuller view a tutor gets.

use crate::concepts::Library;
use crate::config::Config;
use crate::db::Lesson;
use crate::git;
use anyhow::Result;
use serde_json::{Value, json};

pub const MAX_HINT: i64 = 5;

fn commit_message(config: &Config, l: &Lesson) -> String {
    config
        .repo(&l.repo)
        .ok()
        .and_then(|r| git::run(&r.path, &["log", "-1", "--format=%B", &l.commit_id]).ok())
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// A user-facing description of what went wrong, without giving the fix away.
/// Uses a "Changelog: Fixed: ..." line when the commit has one.
pub fn symptom(config: &Config, l: &Lesson) -> String {
    match l.kind.as_str() {
        "triage" => format!(
            "An analyzer ({}) reports: {}. Is it right?",
            l.rule.as_deref().unwrap_or("unknown rule"),
            l.title
        ),
        "fix" => {
            let msg = commit_message(config, l);
            msg.lines()
                .find_map(|line| {
                    let t = line.trim();
                    let lower = t.to_lowercase();
                    lower
                        .strip_prefix("changelog: fixed:")
                        .map(|_| t["changelog: fixed:".len()..].trim().to_string())
                })
                .map(|s| format!("Reported behaviour: {s}"))
                .unwrap_or_else(|| {
                    if l.concepts.first().is_some_and(|c| c == "lints") {
                        format!(
                            "A linter flagged something in {}. Find what it would complain about.",
                            area(l)
                        )
                    } else {
                        format!(
                            "Something in {} was wrong here and got fixed. Find what it was.",
                            area(l)
                        )
                    }
                })
        }
        _ => l.title.clone(),
    }
}

fn area(l: &Lesson) -> String {
    let mut dirs: Vec<String> = l
        .files
        .iter()
        .map(|f| {
            f.path
                .rsplit_once('/')
                .map(|(d, _)| d.to_string())
                .unwrap_or_else(|| ".".into())
        })
        .collect();
    dirs.sort();
    dirs.dedup();
    format!("{} ({})", l.repo, dirs.join(", "))
}

/// What the learner sees before any hint. No commit message, no diff.
pub fn learner_view(config: &Config, l: &Lesson, hints_shown: i64) -> Value {
    json!({
        "id": l.id,
        "kind": l.kind,
        "source": l.source,
        "repo": l.repo,
        "language": l.language,
        "level": l.level,
        "symptom": symptom(config, l),
        "code_at": l.base_commit,
        "hints_shown": hints_shown,
        "hints_available": MAX_HINT,
        "state": l.state,
    })
}

/// Hint `level` (1 = vaguest, 5 = nearly the answer).
pub fn hint(config: &Config, lib: &Library, l: &Lesson, level: i64) -> String {
    let concept_text = || {
        l.concepts
            .iter()
            .filter_map(|c| lib.get(c))
            .map(|c| format!("{}: {}", c.name, c.explain.trim()))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    match (l.kind.as_str(), level) {
        ("triage", 1) => format!("Look at {} line {}.", l.files[0].path, l.files[0].ranges[0].0),
        ("triage", 2) => concept_text(),
        ("triage", 3) => {
            "Walk the path the analyzer describes, one line at a time. Which check, if any, makes that path impossible?"
                .into()
        }
        ("triage", _) => format!(
            "Read the rule's documentation ({}) and decide: real or false positive. There is no stored answer; your verdict is the result.",
            l.rule.as_deref().unwrap_or("?")
        ),
        (_, 1) => format!("Look in {}.", area(l)),
        (_, 2) => format!(
            "The file(s): {}.",
            l.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>().join(", ")
        ),
        (_, 3) => format!(
            "The lines (in the code at {}): {}.",
            &l.base_commit[..l.base_commit.len().min(10)],
            l.files
                .iter()
                .map(|f| format!(
                    "{} {}",
                    f.path,
                    f.ranges
                        .iter()
                        .map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") })
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
                .collect::<Vec<_>>()
                .join("; ")
        ),
        (_, 4) => {
            let t = concept_text();
            if t.is_empty() {
                "No concept is tagged for this one yet.".into()
            } else {
                t
            }
        }
        (_, _) => format!("What the fix's author wrote:\n\n{}", commit_message(config, l)),
    }
}

/// The real change, the explanation and the hunt, shown after the learner tries.
pub fn reveal(config: &Config, lib: &Library, l: &Lesson) -> Result<Value> {
    let repo = config.repo(&l.repo)?;
    let diff = if l.kind == "fix" {
        let mut args = vec!["show".to_string(), "--format=".into(), l.commit_id.clone(), "--".into()];
        args.extend(l.files.iter().map(|f| f.path.clone()));
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        git::run(&repo.path, &refs)?
    } else {
        String::new()
    };
    let concepts: Vec<Value> = l
        .concepts
        .iter()
        .filter_map(|c| lib.get(c))
        .map(|c| json!({"id": c.id, "name": c.name, "why": c.explain.trim(), "hunt": c.hunt, "docs": c.docs}))
        .collect();
    Ok(json!({
        "id": l.id,
        "commit": l.commit_id,
        "message": if l.kind == "fix" { commit_message(config, l) } else { String::new() },
        "diff": diff,
        "concepts": concepts,
    }))
}

/// Everything, for an AI tutor: it needs the answer to give good hints.
pub fn tutor_view(config: &Config, lib: &Library, l: &Lesson, hints_shown: i64) -> Result<Value> {
    let mut v = learner_view(config, l, hints_shown);
    v["files"] = json!(l.files);
    v["concepts"] = json!(l.concepts);
    v["reference"] = reveal(config, lib, l)?;
    v["teaching_notes"] = json!(
        "You can see the reference change; the learner can't. Teach with the hint ladder: give the lowest hint that helps, \
         record each with give_hint, and don't show the reference until the learner has tried or asks. A better fix than the reference is possible."
    );
    Ok(v)
}
