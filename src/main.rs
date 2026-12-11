//! rubberduck: practice on your own code. Lessons are built on your machine
//! from the repositories you have cloned, starting with fixes in their git
//! history, and your progress stays in your own data folder.

mod concepts;
mod config;
mod db;
mod git;
mod lesson;
mod mcp;
mod practice;
mod sources;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use concepts::Library;
use config::Config;
use db::Db;
use serde_json::Value;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "rubberduck",
    version,
    about = "Practice on your own code: find the problem, learn the fix, learn to spot it yourself."
)]
struct Cli {
    /// Config file (default: your config folder/rubberduck/config.toml)
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Print JSON instead of text
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Write a starter config file
    Init,
    /// Find lessons in your clones' git history
    Scan {
        /// Only this repo
        repo: Option<String>,
    },
    /// Turn an analyzer's SARIF report into lessons to check
    ImportSarif { repo: String, file: PathBuf },
    /// List lessons
    List {
        /// new, practiced or skipped
        #[arg(long)]
        state: Option<String>,
    },
    /// Show the next lesson to work on
    Next {
        /// A language, concept id or repo name
        #[arg(long)]
        focus: Option<String>,
    },
    /// Show a lesson (no spoilers)
    Show { id: i64 },
    /// Make a worktree at the code before the change, for you to edit
    Start { id: i64 },
    /// Show the next hint, or a chosen level from 1 to 5
    Hint {
        id: i64,
        #[arg(long)]
        level: Option<i64>,
    },
    /// Save your changes, optionally running the repo's test command
    Submit {
        id: i64,
        #[arg(long)]
        test: bool,
    },
    /// Show the actual change and what it teaches
    Reveal { id: i64 },
    /// Skip a lesson
    Skip { id: i64 },
    /// Keep a note about what you understood or tripped on
    Note {
        text: String,
        #[arg(long)]
        lesson: Option<i64>,
        #[arg(long)]
        concept: Option<String>,
    },
    /// Mark a tutor's explanation as right or wrong
    Review { explanation: i64, verdict: String },
    /// Put your fix on a local branch in your clone (nothing is pushed)
    Propose { id: i64 },
    /// Remove a lesson's practice worktree
    Clean { id: i64 },
    /// Practice sessions with a stopping point
    Session {
        #[command(subcommand)]
        cmd: SessionCmd,
    },
    /// What you've practiced and what is waiting
    Profile,
    /// Run the tutor connection (MCP over stdio) for an AI assistant
    Mcp,
}

#[derive(Subcommand)]
enum SessionCmd {
    /// Start a session
    Start {
        /// Stop after this many lessons
        #[arg(long)]
        lessons: Option<i64>,
        /// Stop after this many minutes
        #[arg(long)]
        minutes: Option<i64>,
        #[arg(long)]
        focus: Option<String>,
    },
    /// Whether you've reached your stopping point
    Status,
    /// End the session and see what it covered
    End,
}

/// Scans the configured clones' history and stores new lessons. Returns how many were new.
pub fn scan(config: &Config, db: &Db, lib: &Library, only: Option<&str>) -> Result<usize> {
    let mut added = 0;
    for repo in config.repos.iter().filter(|r| only.is_none_or(|o| o == r.name)) {
        let found = sources::history::lessons(config, repo, lib).with_context(|| format!("scanning {}", repo.name))?;
        for l in &found {
            if db.add_lesson(l)? {
                added += 1;
            }
        }
    }
    Ok(added)
}

fn print(json: bool, v: &Value) {
    if json {
        println!("{}", serde_json::to_string_pretty(v).unwrap());
    } else {
        print_text(v, 0);
    }
}

fn print_text(v: &Value, indent: usize) {
    let pad = "  ".repeat(indent);
    match v {
        Value::Object(m) => {
            for (k, val) in m {
                match val {
                    Value::Object(_) | Value::Array(_) => {
                        println!("{pad}{k}:");
                        print_text(val, indent + 1);
                    }
                    Value::String(s) if s.contains('\n') => {
                        println!("{pad}{k}:");
                        for line in s.lines() {
                            println!("{pad}  {line}");
                        }
                    }
                    Value::Null => {}
                    other => println!("{pad}{k}: {}", plain(other)),
                }
            }
        }
        Value::Array(a) => {
            for item in a {
                match item {
                    Value::Object(_) | Value::Array(_) => {
                        print_text(item, indent);
                        println!();
                    }
                    other => println!("{pad}- {}", plain(other)),
                }
            }
        }
        other => println!("{pad}{}", plain(other)),
    }
}

fn plain(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn get(db: &Db, id: i64) -> Result<db::Lesson> {
    db.lesson(id)?.with_context(|| format!("no lesson {id}"))
}

fn hints(db: &Db, id: i64) -> Result<i64> {
    Ok(match db.latest_attempt(id)? {
        Some((a, ..)) => db.hints_shown(a)?,
        None => 0,
    })
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let path = cli.config.clone().unwrap_or_else(Config::default_path);
    if let Cmd::Init = cli.cmd {
        if path.exists() {
            bail!("{} already exists", path.display());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, config::EXAMPLE)?;
        println!(
            "Wrote {}. Add your clones under [[repo]], then run `rubberduck scan`.",
            path.display()
        );
        return Ok(());
    }
    let config = Config::load(&path)?;
    let data = config.data_dir();
    std::fs::create_dir_all(&data)?;
    let db = Db::open(&data.join("rubberduck.db"))?;
    let lib = Library::builtin();
    let j = cli.json;

    match cli.cmd {
        Cmd::Init => unreachable!(),
        Cmd::Scan { repo } => {
            let n = scan(&config, &db, &lib, repo.as_deref())?;
            println!("{n} new lesson(s).");
        }
        Cmd::ImportSarif { repo, file } => {
            let r = config.repo(&repo)?;
            let text = std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
            let mut n = 0;
            for l in sources::sarif::lessons(&config, r, &text, &lib)? {
                if db.add_lesson(&l)? {
                    n += 1;
                }
            }
            println!("{n} new lesson(s) to check.");
        }
        Cmd::List { state } => {
            let ls = db.lessons(state.as_deref())?;
            if j {
                print(
                    true,
                    &Value::Array(ls.iter().map(|l| lesson::learner_view(&config, l, 0)).collect()),
                );
            } else if ls.is_empty() {
                println!("No lessons yet. Run `rubberduck scan`.");
            } else {
                for l in ls {
                    println!(
                        "{:>4}  L{}  {:<10} {:<8} {:<16} {}",
                        l.id, l.level, l.state, l.kind, l.repo, l.title
                    );
                }
            }
        }
        Cmd::Next { focus } => match practice::next_lesson(&db, &lib, focus.as_deref())? {
            Some(l) => print(j, &lesson::learner_view(&config, &l, hints(&db, l.id)?)),
            None => println!("Nothing new. Run `rubberduck scan`."),
        },
        Cmd::Show { id } => {
            let l = get(&db, id)?;
            print(j, &lesson::learner_view(&config, &l, hints(&db, id)?));
        }
        Cmd::Start { id } => {
            let l = get(&db, id)?;
            let wt = practice::start_attempt(&config, &db, &l)?;
            println!(
                "{}\n\nEdit the code in {}\nThen run `rubberduck submit {id}`, or `rubberduck hint {id}` if you're stuck.",
                lesson::symptom(&config, &l),
                wt.display()
            );
        }
        Cmd::Hint { id, level } => {
            let l = get(&db, id)?;
            let (lvl, text) = practice::give_hint(&config, &db, &lib, &l, level, "learner")?;
            println!("Hint {lvl} of {}:\n{text}", lesson::MAX_HINT);
        }
        Cmd::Submit { id, test } => {
            let l = get(&db, id)?;
            print(j, &practice::submit(&config, &db, &l, test)?);
        }
        Cmd::Reveal { id } => {
            let l = get(&db, id)?;
            print(j, &practice::reveal(&config, &db, &lib, &l)?);
            if let Some(msg) = practice::session_done(&db)? {
                println!("\n{msg}");
            }
        }
        Cmd::Skip { id } => {
            get(&db, id)?;
            db.set_state(id, "skipped")?;
        }
        Cmd::Note { text, lesson, concept } => {
            practice::note(&db, "learner", lesson, concept.as_deref(), &text)?;
        }
        Cmd::Review { explanation, verdict } => practice::review_explanation(&db, explanation, &verdict)?,
        Cmd::Propose { id } => {
            let l = get(&db, id)?;
            print(j, &practice::propose(&config, &db, &l)?);
        }
        Cmd::Clean { id } => {
            let l = get(&db, id)?;
            practice::clean(&config, &db, &l)?;
        }
        Cmd::Session { cmd } => match cmd {
            SessionCmd::Start {
                lessons,
                minutes,
                focus,
            } => {
                let id = practice::start_session(&db, lessons, minutes, focus.as_deref())?;
                println!("Session {id} started. `rubberduck next` shows your first lesson.");
            }
            SessionCmd::Status => match practice::session_done(&db)? {
                Some(msg) => println!("{msg}"),
                None => println!(
                    "{}",
                    if db.open_session()?.is_some() {
                        "Keep going."
                    } else {
                        "No session is open."
                    }
                ),
            },
            SessionCmd::End => print(j, &practice::end_session(&db, &lib)?),
        },
        Cmd::Profile => print(j, &practice::profile(&db, &lib)?),
        Cmd::Mcp => mcp::Server {
            config: &config,
            db: &db,
            lib: &lib,
        }
        .serve()?,
    }
    Ok(())
}
