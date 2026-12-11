//! Practice sessions and attempts: picking the next lesson, a worktree to
//! work in, hints, submitting a fix, the reveal, and proposing a better fix
//! on a branch in the learner's own clone.

use crate::concepts::Library;
use crate::config::Config;
use crate::db::{Db, Lesson};
use crate::{git, lesson};
use anyhow::{Context, Result, bail};
use rusqlite::params;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Command;

pub fn start_session(db: &Db, stop_after: Option<i64>, stop_minutes: Option<i64>, focus: Option<&str>) -> Result<i64> {
    if let Some((id, ..)) = db.open_session()? {
        bail!("session {id} is still open; end it first");
    }
    db.conn.execute(
        "INSERT INTO sessions (stop_after, stop_minutes, focus) VALUES (?1, ?2, ?3)",
        params![stop_after, stop_minutes, focus],
    )?;
    Ok(db.conn.last_insert_rowid())
}

/// Whether the open session has reached the stop the learner chose.
pub fn session_done(db: &Db) -> Result<Option<String>> {
    let Some((id, stop_after, stop_minutes, _)) = db.open_session()? else {
        return Ok(None);
    };
    if let Some(n) = stop_after
        && db.lessons_done_in_session(id)? >= n
    {
        return Ok(Some(format!(
            "You've done the {n} lesson(s) you planned. Good place to stop."
        )));
    }
    if let Some(m) = stop_minutes {
        let elapsed: i64 = db.conn.query_row(
            "SELECT CAST((julianday('now') - julianday(started)) * 1440 AS INTEGER) FROM sessions WHERE id = ?1",
            [id],
            |r| r.get(0),
        )?;
        if elapsed >= m {
            return Ok(Some(format!("{m} minutes are up. Good place to stop.")));
        }
    }
    Ok(None)
}

pub fn end_session(db: &Db, lib: &Library) -> Result<Value> {
    let Some((id, ..)) = db.open_session()? else {
        bail!("no session is open")
    };
    db.conn
        .execute("UPDATE sessions SET ended = datetime('now') WHERE id = ?1", [id])?;
    let mut stmt = db.conn.prepare(
        "SELECT l.id, l.title, l.concepts, a.outcome FROM attempts a JOIN lessons l ON l.id = a.lesson_id
         WHERE a.session_id = ?1 AND a.outcome IS NOT NULL",
    )?;
    let rows: Vec<(i64, String, String, String)> = stmt
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut concepts: Vec<String> = rows
        .iter()
        .flat_map(|r| serde_json::from_str::<Vec<String>>(&r.2).unwrap_or_default())
        .filter_map(|c| lib.get(&c).map(|c| c.name.clone()))
        .collect();
    concepts.sort();
    concepts.dedup();
    Ok(json!({
        "session": id,
        "lessons": rows.iter().map(|r| json!({"id": r.0, "outcome": r.3})).collect::<Vec<_>>(),
        "concepts_covered": concepts,
    }))
}

fn practiced_concepts(db: &Db) -> Result<Vec<String>> {
    let mut out: Vec<String> = db
        .lessons(Some("practiced"))?
        .into_iter()
        .flat_map(|l| l.concepts)
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// The next lesson: the lowest level whose concepts' prerequisites have all
/// been practiced, matching the focus (a language or concept id) if given.
pub fn next_lesson(db: &Db, lib: &Library, focus: Option<&str>) -> Result<Option<Lesson>> {
    let done = practiced_concepts(db)?;
    let ready = |l: &Lesson| {
        l.concepts
            .iter()
            .filter_map(|c| lib.get(c))
            .all(|c| c.prereqs.iter().all(|p| done.contains(p)))
    };
    let matches = |l: &Lesson| match focus {
        None => true,
        Some(f) => l.language == f || l.concepts.iter().any(|c| c == f) || l.repo == f,
    };
    let all = db.lessons(Some("new"))?;
    Ok(all
        .iter()
        .find(|l| matches(l) && ready(l))
        .or_else(|| all.iter().find(|l| matches(l)))
        .cloned())
}

fn session_id(db: &Db) -> Result<Option<i64>> {
    Ok(db.open_session()?.map(|s| s.0))
}

/// Makes a git worktree at the code before the change, for the learner to edit.
pub fn start_attempt(config: &Config, db: &Db, l: &Lesson) -> Result<PathBuf> {
    if let Some((_, Some(wt), None, false)) = db.latest_attempt(l.id)?
        && PathBuf::from(&wt).exists()
    {
        return Ok(PathBuf::from(wt));
    }
    let repo = config.repo(&l.repo)?;
    db.conn.execute(
        "INSERT INTO attempts (lesson_id, session_id) VALUES (?1, ?2)",
        params![l.id, session_id(db)?],
    )?;
    let attempt = db.conn.last_insert_rowid();
    let path = config
        .data_dir()
        .join("worktrees")
        .join(format!("lesson-{}-{}", l.id, attempt));
    std::fs::create_dir_all(path.parent().unwrap())?;
    git::run(
        &repo.path,
        &["worktree", "add", "--detach", &path.to_string_lossy(), &l.base_commit],
    )?;
    db.conn.execute(
        "UPDATE attempts SET worktree = ?2 WHERE id = ?1",
        params![attempt, path.to_string_lossy()],
    )?;
    Ok(path)
}

fn current_attempt(db: &Db, l: &Lesson) -> Result<crate::db::AttemptRow> {
    match db.latest_attempt(l.id)? {
        Some(a) => Ok(a),
        None => {
            db.conn.execute(
                "INSERT INTO attempts (lesson_id, session_id) VALUES (?1, ?2)",
                params![l.id, session_id(db)?],
            )?;
            Ok((db.conn.last_insert_rowid(), None, None, false))
        }
    }
}

/// Shows the next hint (or a chosen level) and records who showed it.
pub fn give_hint(
    config: &Config,
    db: &Db,
    lib: &Library,
    l: &Lesson,
    level: Option<i64>,
    shown_by: &str,
) -> Result<(i64, String)> {
    let (attempt, ..) = current_attempt(db, l)?;
    let level = level.unwrap_or(db.hints_shown(attempt)? + 1).clamp(1, lesson::MAX_HINT);
    db.conn.execute(
        "INSERT INTO hints (attempt_id, level, shown_by) VALUES (?1, ?2, ?3)",
        params![attempt, level, shown_by],
    )?;
    Ok((level, lesson::hint(config, lib, l, level)))
}

/// Saves the learner's changes as a patch and, if asked, runs the repo's test command.
pub fn submit(config: &Config, db: &Db, l: &Lesson, run_tests: bool) -> Result<Value> {
    let (attempt, wt, ..) = current_attempt(db, l)?;
    let wt = PathBuf::from(wt.context("start the lesson first; there is no worktree")?);
    git::run(&wt, &["add", "-A", "-N"])?;
    let patch = git::run(&wt, &["diff", &l.base_commit])?;
    if patch.trim().is_empty() {
        bail!("no changes in {} yet", wt.display());
    }
    let mut test = Value::Null;
    if run_tests {
        let repo = config.repo(&l.repo)?;
        let Some(cmd) = &repo.test_command else {
            bail!("no test_command is set for {}", repo.name)
        };
        let out = Command::new("sh").arg("-c").arg(cmd).current_dir(&wt).output()?;
        let passed = out.status.success();
        db.conn.execute(
            "UPDATE attempts SET test_passed = ?2 WHERE id = ?1",
            params![attempt, passed],
        )?;
        let tail = |b: &[u8]| {
            let s = String::from_utf8_lossy(b);
            s.lines()
                .rev()
                .take(30)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n")
        };
        test = json!({"command": cmd, "passed": passed, "output_tail": format!("{}\n{}", tail(&out.stdout), tail(&out.stderr))});
    }
    db.conn
        .execute("UPDATE attempts SET patch = ?2 WHERE id = ?1", params![attempt, patch])?;
    Ok(json!({"attempt": attempt, "lines_changed": patch
        .lines()
        .filter(|x| (x.starts_with('+') && !x.starts_with("+++")) || (x.starts_with('-') && !x.starts_with("---")))
        .count(), "test": test}))
}

/// Shows the real change and records the outcome. The lesson counts as practiced.
pub fn reveal(config: &Config, db: &Db, lib: &Library, l: &Lesson) -> Result<Value> {
    let (attempt, _, patch, _) = current_attempt(db, l)?;
    let hints = db.hints_shown(attempt)?;
    let passed: Option<bool> = db
        .conn
        .query_row("SELECT test_passed FROM attempts WHERE id = ?1", [attempt], |r| {
            r.get(0)
        })?;
    let outcome = match (&patch, passed, hints) {
        (None, ..) => "revealed",
        (Some(_), Some(false), _) => "revealed",
        (Some(_), _, 0) => "solved",
        (Some(_), _, h) if h < lesson::MAX_HINT => "solved_with_hints",
        _ => "revealed",
    };
    db.conn.execute(
        "UPDATE attempts SET revealed = 1, outcome = ?2 WHERE id = ?1",
        params![attempt, outcome],
    )?;
    db.set_state(l.id, "practiced")?;
    let mut v = lesson::reveal(config, lib, l)?;
    v["your_patch"] = json!(patch);
    v["outcome"] = json!(outcome);
    v["next"] = json!(format!(
        "Write one line on what you'd look for next time: `rubberduck note \"...\" --lesson {}`. Then try the hunt.",
        l.id
    ));
    Ok(v)
}

pub fn note(db: &Db, author: &str, lesson_id: Option<i64>, concept: Option<&str>, text: &str) -> Result<i64> {
    db.conn.execute(
        "INSERT INTO notes (author, lesson_id, concept, text) VALUES (?1, ?2, ?3, ?4)",
        params![author, lesson_id, concept, text],
    )?;
    Ok(db.conn.last_insert_rowid())
}

pub fn explanation(db: &Db, lesson_id: i64, author: &str, text: &str) -> Result<i64> {
    db.conn.execute(
        "INSERT INTO explanations (lesson_id, author, text) VALUES (?1, ?2, ?3)",
        params![lesson_id, author, text],
    )?;
    Ok(db.conn.last_insert_rowid())
}

pub fn review_explanation(db: &Db, id: i64, verdict: &str) -> Result<()> {
    if verdict != "right" && verdict != "wrong" {
        bail!("verdict is right or wrong");
    }
    let n = db.conn.execute(
        "UPDATE explanations SET reviewed = ?2 WHERE id = ?1",
        params![id, verdict],
    )?;
    if n == 0 {
        bail!("no explanation {id}");
    }
    Ok(())
}

/// What a tutor should know about the learner: concepts practiced, how, and notes.
pub fn profile(db: &Db, lib: &Library) -> Result<Value> {
    let mut concepts = Vec::new();
    for c in &lib.concepts {
        let pattern = format!("%\"{}\"%", c.id);
        let (done, hinted): (i64, i64) = db.conn.query_row(
            "SELECT COUNT(DISTINCT a.lesson_id), COALESCE(SUM(a.outcome = 'solved_with_hints'), 0)
             FROM attempts a JOIN lessons l ON l.id = a.lesson_id
             WHERE a.outcome IS NOT NULL AND l.concepts LIKE ?1",
            [&pattern],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let available: i64 = db.conn.query_row(
            "SELECT COUNT(*) FROM lessons WHERE state = 'new' AND concepts LIKE ?1",
            [&pattern],
            |r| r.get(0),
        )?;
        if done > 0 || available > 0 {
            concepts.push(json!({"id": c.id, "name": c.name, "level": c.level, "practiced": done, "needed_hints": hinted, "waiting": available}));
        }
    }
    let mut stmt = db
        .conn
        .prepare("SELECT id, author, lesson_id, concept, text, at FROM notes ORDER BY id DESC LIMIT 50")?;
    let notes: Vec<Value> = stmt
        .query_map([], |r| {
            Ok(json!({"id": r.get::<_, i64>(0)?, "author": r.get::<_, String>(1)?, "lesson": r.get::<_, Option<i64>>(2)?,
                      "concept": r.get::<_, Option<String>>(3)?, "text": r.get::<_, String>(4)?, "at": r.get::<_, String>(5)?}))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(json!({"concepts": concepts, "recent_notes": notes}))
}

/// Puts the learner's fix on a branch in their own clone, on top of its current
/// HEAD, in a separate worktree. Nothing is pushed.
pub fn propose(config: &Config, db: &Db, l: &Lesson) -> Result<Value> {
    let (_, _, patch, _) = current_attempt(db, l)?;
    let patch = patch.context("submit a fix first")?;
    let repo = config.repo(&l.repo)?;
    let branch = format!("rubberduck/lesson-{}", l.id);
    let path = config.data_dir().join("proposals").join(format!("lesson-{}", l.id));
    git::run(
        &repo.path,
        &["worktree", "add", "-b", &branch, &path.to_string_lossy(), "HEAD"],
    )?;
    let patch_file = path.join(".rubberduck.patch");
    std::fs::write(&patch_file, &patch)?;
    let applied = git::run(&path, &["apply", "--3way", ".rubberduck.patch"]);
    std::fs::remove_file(&patch_file)?;
    if let Err(e) = applied {
        return Ok(json!({"branch": branch, "worktree": path, "applied": false,
            "note": format!("The code has moved since this lesson; apply it by hand. {e}")}));
    }
    git::run(&path, &["add", "-A"])?;
    if git::run(&path, &["status", "--porcelain"])?.trim().is_empty() {
        git::run(&repo.path, &["worktree", "remove", "--force", &path.to_string_lossy()])?;
        git::run(&repo.path, &["branch", "-D", &branch])?;
        return Ok(json!({"applied": false,
            "note": "Your change is already in the code as it is now, so there is nothing to propose."}));
    }
    git::run(&path, &["commit", "-q", "-m", &format!("Alternative fix: {}", l.title)])?;
    Ok(json!({"branch": branch, "worktree": path, "applied": true,
        "note": "Committed on a local branch in your clone. Review it, then push it yourself if you want it."}))
}

/// Removes a lesson's practice worktree (in the data folder only).
pub fn clean(config: &Config, db: &Db, l: &Lesson) -> Result<()> {
    if let Some((_, Some(wt), ..)) = db.latest_attempt(l.id)? {
        let repo = config.repo(&l.repo)?;
        git::run(&repo.path, &["worktree", "remove", "--force", &wt])?;
    }
    Ok(())
}
