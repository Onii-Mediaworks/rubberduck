//! The learner's own data: what the sources found (pointers into their
//! clones, never copies of the code), practice sessions, attempts, hints
//! shown, notes and explanations. One SQLite file in the data folder.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::path::Path;

/// An open session: id, stop after this many lessons, stop after these minutes, start time.
pub type OpenSession = (i64, Option<i64>, Option<i64>, String);
/// An attempt: id, worktree path, saved patch, whether the answer was revealed.
pub type AttemptRow = (i64, Option<String>, Option<String>, bool);

pub struct Db {
    pub conn: Connection,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS lessons (
    id          INTEGER PRIMARY KEY,
    fingerprint TEXT NOT NULL UNIQUE,
    source      TEXT NOT NULL,   -- history | analyzer | flagged (more sources later)
    kind        TEXT NOT NULL,   -- fix | triage | explain | pattern ...
    repo        TEXT NOT NULL,
    commit_id   TEXT NOT NULL,   -- the change that teaches (a fix), or the commit an analyzer read
    base_commit TEXT NOT NULL,   -- the code the learner reads (before the change)
    language    TEXT NOT NULL,
    files       TEXT NOT NULL,   -- JSON list of {path, ranges}
    title       TEXT NOT NULL,
    rule        TEXT,            -- analyzer rule, if any
    level       INTEGER NOT NULL,
    concepts    TEXT NOT NULL,   -- JSON list of concept ids
    added_by    TEXT NOT NULL,   -- scan | a tutor's name | the learner
    state       TEXT NOT NULL DEFAULT 'new',  -- new | practiced | skipped | retired
    found_at    TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS sessions (
    id          INTEGER PRIMARY KEY,
    started     TEXT NOT NULL DEFAULT (datetime('now')),
    ended       TEXT,
    stop_after  INTEGER,         -- lessons
    stop_minutes INTEGER,
    focus       TEXT
);
CREATE TABLE IF NOT EXISTS attempts (
    id          INTEGER PRIMARY KEY,
    lesson_id   INTEGER NOT NULL REFERENCES lessons(id),
    session_id  INTEGER REFERENCES sessions(id),
    worktree    TEXT,
    started     TEXT NOT NULL DEFAULT (datetime('now')),
    patch       TEXT,
    test_passed INTEGER,
    revealed    INTEGER NOT NULL DEFAULT 0,
    outcome     TEXT,            -- solved | solved_with_hints | revealed | skipped
    learner_note TEXT
);
CREATE TABLE IF NOT EXISTS hints (
    attempt_id  INTEGER NOT NULL REFERENCES attempts(id),
    level       INTEGER NOT NULL,
    shown_by    TEXT NOT NULL,
    at          TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS notes (
    id          INTEGER PRIMARY KEY,
    author      TEXT NOT NULL,   -- learner | a tutor's name
    lesson_id   INTEGER REFERENCES lessons(id),
    concept     TEXT,
    text        TEXT NOT NULL,
    at          TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS explanations (
    id          INTEGER PRIMARY KEY,
    lesson_id   INTEGER NOT NULL REFERENCES lessons(id),
    author      TEXT NOT NULL,
    text        TEXT NOT NULL,
    reviewed    TEXT,            -- NULL until the learner says right | wrong
    at          TEXT NOT NULL DEFAULT (datetime('now'))
);
"#;

#[derive(Debug, Clone, Serialize)]
pub struct Lesson {
    pub id: i64,
    pub fingerprint: String,
    pub source: String,
    pub kind: String,
    pub repo: String,
    pub commit_id: String,
    pub base_commit: String,
    pub language: String,
    pub files: Vec<FileRef>,
    pub title: String,
    pub rule: Option<String>,
    pub level: i64,
    pub concepts: Vec<String>,
    pub added_by: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq)]
pub struct FileRef {
    pub path: String,
    pub ranges: Vec<(u32, u32)>,
}

/// A lesson a source found, before it has an id.
#[derive(Debug, Clone)]
pub struct NewLesson {
    pub fingerprint: String,
    pub source: String,
    pub kind: String,
    pub repo: String,
    pub commit_id: String,
    pub base_commit: String,
    pub language: String,
    pub files: Vec<FileRef>,
    pub title: String,
    pub rule: Option<String>,
    pub level: i64,
    pub concepts: Vec<String>,
    pub added_by: String,
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Db { conn })
    }

    /// Adds a lesson unless one with the same fingerprint exists. True if added.
    pub fn add_lesson(&self, l: &NewLesson) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO lessons
             (fingerprint, source, kind, repo, commit_id, base_commit, language, files, title, rule, level, concepts, added_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                l.fingerprint,
                l.source,
                l.kind,
                l.repo,
                l.commit_id,
                l.base_commit,
                l.language,
                serde_json::to_string(&l.files)?,
                l.title,
                l.rule,
                l.level,
                serde_json::to_string(&l.concepts)?,
                l.added_by
            ],
        )?;
        Ok(n == 1)
    }

    fn row(r: &rusqlite::Row) -> rusqlite::Result<Lesson> {
        let files: String = r.get(8)?;
        let concepts: String = r.get(12)?;
        Ok(Lesson {
            id: r.get(0)?,
            fingerprint: r.get(1)?,
            source: r.get(2)?,
            kind: r.get(3)?,
            repo: r.get(4)?,
            commit_id: r.get(5)?,
            base_commit: r.get(6)?,
            language: r.get(7)?,
            files: serde_json::from_str(&files).unwrap_or_default(),
            title: r.get(9)?,
            rule: r.get(10)?,
            level: r.get(11)?,
            concepts: serde_json::from_str(&concepts).unwrap_or_default(),
            added_by: r.get(13)?,
            state: r.get(14)?,
        })
    }

    const COLS: &'static str = "id, fingerprint, source, kind, repo, commit_id, base_commit, language, files, title, rule, level, concepts, added_by, state";

    pub fn lesson(&self, id: i64) -> Result<Option<Lesson>> {
        let sql = format!("SELECT {} FROM lessons WHERE id = ?1", Self::COLS);
        Ok(self.conn.query_row(&sql, [id], Self::row).optional()?)
    }

    pub fn lessons(&self, state: Option<&str>) -> Result<Vec<Lesson>> {
        let sql = format!(
            "SELECT {} FROM lessons WHERE (?1 IS NULL OR state = ?1) ORDER BY level, id",
            Self::COLS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([state], Self::row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_state(&self, id: i64, state: &str) -> Result<()> {
        self.conn
            .execute("UPDATE lessons SET state = ?2 WHERE id = ?1", params![id, state])?;
        Ok(())
    }

    pub fn open_session(&self) -> Result<Option<OpenSession>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, stop_after, stop_minutes, started FROM sessions WHERE ended IS NULL ORDER BY id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?)
    }

    pub fn latest_attempt(&self, lesson_id: i64) -> Result<Option<AttemptRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, worktree, patch, revealed FROM attempts WHERE lesson_id = ?1 ORDER BY id DESC LIMIT 1",
                [lesson_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)? != 0)),
            )
            .optional()?)
    }

    pub fn hints_shown(&self, attempt_id: i64) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(level), 0) FROM hints WHERE attempt_id = ?1",
            [attempt_id],
            |r| r.get(0),
        )?)
    }

    pub fn lessons_done_in_session(&self, session_id: i64) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(DISTINCT lesson_id) FROM attempts WHERE session_id = ?1 AND outcome IS NOT NULL",
            [session_id],
            |r| r.get(0),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(fp: &str) -> NewLesson {
        NewLesson {
            fingerprint: fp.into(),
            source: "history".into(),
            kind: "fix".into(),
            repo: "r".into(),
            commit_id: "c".into(),
            base_commit: "b".into(),
            language: "rust".into(),
            files: vec![FileRef {
                path: "a.rs".into(),
                ranges: vec![(1, 2)],
            }],
            title: "t".into(),
            rule: None,
            level: 1,
            concepts: vec!["slices".into()],
            added_by: "scan".into(),
        }
    }

    #[test]
    fn duplicates_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("x.db")).unwrap();
        assert!(db.add_lesson(&sample("one")).unwrap());
        assert!(!db.add_lesson(&sample("one")).unwrap());
        let all = db.lessons(None).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].files[0].ranges, vec![(1, 2)]);
    }
}
