//! The AI tutor connection: a Model Context Protocol server over stdio
//! (JSON-RPC 2.0, one message per line). Any MCP-capable assistant can start
//! sessions, give hints, submit and reveal, read the learner profile and
//! leave notes. Everything it does is stored in the learner's own data.

use crate::concepts::Library;
use crate::config::Config;
use crate::db::{Db, FileRef, NewLesson};
use crate::{git, lesson, practice, sources};
use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use std::io::{BufRead, Write};

const PROTOCOL: &str = "2025-06-18";

pub struct Server<'a> {
    pub config: &'a Config,
    pub db: &'a Db,
    pub lib: &'a Library,
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({"name": name, "description": description,
           "inputSchema": {"type": "object", "properties": properties, "required": required}})
}

pub fn tools() -> Vec<Value> {
    let id = json!({"type": "integer", "description": "Lesson id"});
    let tutor = json!({"type": "string", "description": "Your name as the tutor, stored with what you record"});
    vec![
        tool(
            "list_lessons",
            "Lessons found in the learner's clones. state: new | practiced | skipped.",
            json!({"state": {"type": "string"}}),
            &[],
        ),
        tool(
            "next_lesson",
            "The next lesson by level and prerequisites. focus: a language, concept id or repo name.",
            json!({"focus": {"type": "string"}}),
            &[],
        ),
        tool(
            "get_lesson",
            "Full lesson for teaching, including the reference change the learner hasn't seen. Follow the hint ladder; don't show the reference early.",
            json!({"id": id}),
            &["id"],
        ),
        tool(
            "start_session",
            "Start a practice session the learner asked for, with a stopping point.",
            json!({"stop_after_lessons": {"type": "integer"}, "stop_after_minutes": {"type": "integer"}, "focus": {"type": "string"}}),
            &[],
        ),
        tool(
            "session_status",
            "Whether the open session has reached its stopping point.",
            json!({}),
            &[],
        ),
        tool("end_session", "End the open session and get a summary.", json!({}), &[]),
        tool(
            "start_attempt",
            "Make a worktree at the code before the change for the learner to edit. Returns its path.",
            json!({"id": id}),
            &["id"],
        ),
        tool(
            "give_hint",
            "Record and return the next hint (or a given level, 1 vague to 5 nearly the answer).",
            json!({"id": id, "level": {"type": "integer"}, "tutor": tutor}),
            &["id", "tutor"],
        ),
        tool(
            "submit_attempt",
            "Save the learner's changes from the worktree; optionally run the repo's test command.",
            json!({"id": id, "run_tests": {"type": "boolean"}}),
            &["id"],
        ),
        tool(
            "reveal",
            "Show the reference change and concepts, record the outcome, mark the lesson practiced.",
            json!({"id": id}),
            &["id"],
        ),
        tool(
            "get_learner_profile",
            "Concepts practiced, where hints were needed, what is waiting, and recent notes.",
            json!({}),
            &[],
        ),
        tool(
            "record_note",
            "A short note about what the learner understood or tripped on. Code and concepts only.",
            json!({"text": {"type": "string"}, "id": id, "concept": {"type": "string"}, "tutor": tutor}),
            &["text", "tutor"],
        ),
        tool(
            "record_explanation",
            "Store your explanation of a lesson. It is shown to the learner as unreviewed until they mark it right or wrong.",
            json!({"id": id, "text": {"type": "string"}, "tutor": tutor}),
            &["id", "text", "tutor"],
        ),
        tool(
            "flag_spot",
            "Point at code worth a lesson (a fix in history, a pattern, code to explain). Stored as a pointer, not a copy.",
            json!({"repo": {"type": "string"}, "kind": {"type": "string", "description": "fix | pattern | explain"},
                    "path": {"type": "string"}, "start_line": {"type": "integer"}, "end_line": {"type": "integer"},
                    "commit": {"type": "string", "description": "For a fix: the fixing commit. Otherwise defaults to HEAD."},
                    "title": {"type": "string"}, "tutor": tutor}),
            &["repo", "kind", "path", "start_line", "title", "tutor"],
        ),
        tool(
            "scan",
            "Look for new lessons in the learner's clones (git history).",
            json!({}),
            &[],
        ),
    ]
}

impl Server<'_> {
    fn lesson(&self, args: &Value) -> Result<crate::db::Lesson> {
        let id = args["id"].as_i64().context("id is required")?;
        self.db.lesson(id)?.with_context(|| format!("no lesson {id}"))
    }

    fn attempt_hints(&self, id: i64) -> Result<i64> {
        Ok(match self.db.latest_attempt(id)? {
            Some((a, ..)) => self.db.hints_shown(a)?,
            None => 0,
        })
    }

    pub fn call(&self, name: &str, args: &Value) -> Result<Value> {
        let s = |k: &str| args[k].as_str();
        let tutor = s("tutor").unwrap_or("tutor");
        match name {
            "list_lessons" => {
                let ls = self.db.lessons(s("state"))?;
                Ok(json!(
                    ls.iter()
                        .map(|l| lesson::learner_view(self.config, l, 0))
                        .collect::<Vec<_>>()
                ))
            }
            "next_lesson" => Ok(match practice::next_lesson(self.db, self.lib, s("focus"))? {
                Some(l) => lesson::learner_view(self.config, &l, self.attempt_hints(l.id)?),
                None => json!({"none": "No new lessons. Run scan, or flag a spot."}),
            }),
            "get_lesson" => {
                let l = self.lesson(args)?;
                let mut v = lesson::tutor_view(self.config, self.lib, &l, self.attempt_hints(l.id)?)?;
                let mut stmt = self
                    .db
                    .conn
                    .prepare("SELECT id, author, text, reviewed FROM explanations WHERE lesson_id = ?1")?;
                let ex: Vec<Value> = stmt
                    .query_map([l.id], |r| {
                        Ok(json!({"id": r.get::<_, i64>(0)?, "author": r.get::<_, String>(1)?,
                        "text": r.get::<_, String>(2)?, "reviewed": r.get::<_, Option<String>>(3)?}))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                v["explanations"] = json!(ex);
                Ok(v)
            }
            "start_session" => {
                let id = practice::start_session(
                    self.db,
                    args["stop_after_lessons"].as_i64(),
                    args["stop_after_minutes"].as_i64(),
                    s("focus"),
                )?;
                Ok(json!({"session": id}))
            }
            "session_status" => Ok(json!({"done": practice::session_done(self.db)?})),
            "end_session" => practice::end_session(self.db, self.lib),
            "start_attempt" => {
                let l = self.lesson(args)?;
                let path = practice::start_attempt(self.config, self.db, &l)?;
                Ok(json!({"worktree": path, "symptom": lesson::symptom(self.config, &l)}))
            }
            "give_hint" => {
                let l = self.lesson(args)?;
                let (level, text) =
                    practice::give_hint(self.config, self.db, self.lib, &l, args["level"].as_i64(), tutor)?;
                Ok(json!({"level": level, "hint": text}))
            }
            "submit_attempt" => {
                let l = self.lesson(args)?;
                practice::submit(self.config, self.db, &l, args["run_tests"].as_bool().unwrap_or(false))
            }
            "reveal" => {
                let l = self.lesson(args)?;
                practice::reveal(self.config, self.db, self.lib, &l)
            }
            "get_learner_profile" => practice::profile(self.db, self.lib),
            "record_note" => {
                let text = s("text").context("text is required")?;
                Ok(json!({"note": practice::note(self.db, tutor, args["id"].as_i64(), s("concept"), text)?}))
            }
            "record_explanation" => {
                let l = self.lesson(args)?;
                let text = s("text").context("text is required")?;
                Ok(json!({"explanation": practice::explanation(self.db, l.id, tutor, text)?}))
            }
            "flag_spot" => {
                let repo = self.config.repo(s("repo").context("repo is required")?)?;
                let kind = s("kind").unwrap_or("explain");
                let path = s("path").context("path is required")?;
                let start = args["start_line"].as_u64().context("start_line is required")? as u32;
                let end = args["end_line"].as_u64().map(|e| e as u32).unwrap_or(start);
                let language = self
                    .config
                    .language_of(path)
                    .with_context(|| format!("{path} is not in a taught language"))?;
                let (commit, base) = match (kind, s("commit")) {
                    ("fix", Some(c)) => (
                        c.to_string(),
                        git::run(&repo.path, &["rev-parse", &format!("{c}^")])?
                            .trim()
                            .to_string(),
                    ),
                    ("fix", None) => return Err(anyhow!("a fix needs the fixing commit")),
                    (_, c) => {
                        let h = c.map(str::to_string).map_or_else(|| git::head(&repo.path), Ok)?;
                        (h.clone(), h)
                    }
                };
                let title = s("title").context("title is required")?;
                let concepts = self.lib.tag(title, &language, 3);
                let added = self.db.add_lesson(&NewLesson {
                    fingerprint: sources::fingerprint(&["flagged", &repo.name, &commit, path, &start.to_string()]),
                    source: "flagged".into(),
                    kind: kind.into(),
                    repo: repo.name.clone(),
                    commit_id: commit,
                    base_commit: base,
                    language,
                    files: vec![FileRef {
                        path: path.into(),
                        ranges: vec![(start, end)],
                    }],
                    title: title.into(),
                    rule: None,
                    level: self.lib.level(&concepts, (end - start + 1) as usize),
                    concepts,
                    added_by: tutor.into(),
                })?;
                Ok(json!({"added": added}))
            }
            "scan" => Ok(json!({"new_lessons": crate::scan(self.config, self.db, self.lib, None)?})),
            other => Err(anyhow!("unknown tool {other}")),
        }
    }

    pub fn handle(&self, msg: &Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg["method"].as_str().unwrap_or("");
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "rubberduck", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Rubberduck holds a learner's practice lessons from their own code, and their progress. \
                    Teach with hints before answers, keep notes about code and concepts only, and let the learner decide when a session ends."
            })),
            "tools/list" => Ok(json!({"tools": tools()})),
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap_or("");
                let args = msg["params"].get("arguments").cloned().unwrap_or(json!({}));
                Ok(match self.call(name, &args) {
                    Ok(v) => json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap()}]}),
                    Err(e) => json!({"content": [{"type": "text", "text": format!("{e:#}")}], "isError": true}),
                })
            }
            "ping" => Ok(json!({})),
            _ if id.is_none() => return None, // notifications such as notifications/initialized
            _ => Err(json!({"code": -32601, "message": format!("unknown method {method}")})),
        };
        let id = id?;
        Some(match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        })
    }

    pub fn serve(&self) -> Result<()> {
        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout();
        for line in stdin.lock().lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(&line) {
                Ok(msg) => self.handle(&msg),
                Err(e) => {
                    Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}}))
                }
            };
            if let Some(r) = reply {
                writeln!(stdout, "{r}")?;
                stdout.flush()?;
            }
        }
        Ok(())
    }
}
