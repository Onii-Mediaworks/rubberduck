# rubberduck

Learn a language from code you already care about: your own.

rubberduck reads the repositories you have cloned and builds practice lessons
from them on your machine. The first and best source is your git history:
every small fix is a lesson. You get the code as it was before the fix and a
description of what went wrong, you look for the problem, you can ask for
hints, and then you see the real fix with an explanation of the idea behind
it and how to spot the same thing yourself next time.

Nothing is copied out of your code. A lesson is a pointer (repository,
commit, files, lines), and everything rubberduck learns about you stays in a
local data folder.

It works on its own from the command line. An AI assistant can also act as
your tutor through the built-in MCP connection, using the same lessons and
the same record of what you've practiced.

## Install

```
cargo install --path .
```

## Set up

```
rubberduck init        # writes ~/.config/rubberduck/config.toml
```

Add a `[[repo]]` block for each clone you want to learn from, then:

```
rubberduck scan
rubberduck list
```

## Practice

```
rubberduck session start --lessons 2      # or --minutes 30
rubberduck next                           # the next lesson for your level
rubberduck start 12                       # a worktree at the code before the fix
rubberduck hint 12                        # five levels, from vague to nearly the answer
rubberduck submit 12 --test               # saves your change, runs the repo's test command
rubberduck reveal 12                      # the real fix, the idea, and what to hunt for
rubberduck note "check the length before reading" --lesson 12
rubberduck session end
rubberduck profile
```

You edit the worktree in your own editor. Worktrees live in the data folder,
never in your clone, and `rubberduck clean 12` removes one.

If you think your fix is better than the one in history:

```
rubberduck propose 12
```

This puts your change on a local branch named `rubberduck/lesson-12` in your
clone, on top of its current code. Nothing is pushed or merged; review it and
push it yourself if you want it.

## Lesson sources

- **history**: fixes in git history, found by keywords in the commit message
  and kept small (`max_changed_lines`). Formatting-only commits are skipped.
- **analyzer**: findings from any analyzer that writes SARIF (clang-tidy via a
  converter, cppcheck, clippy-sarif and others). These are "is this right?"
  lessons: you decide whether the finding is real.

  ```
  rubberduck import-sarif myrepo report.sarif
  ```

- **flagged**: a spot someone pointed at, such as a pattern worth learning or
  code worth explaining. A tutor can flag spots over MCP.

More kinds of lessons plug in the same way; fixes are just the richest source.

## Concepts

Lessons are tagged with concepts (bounds checks, cleanup on error paths,
mutex poisoning, descriptor lifetime and so on) from a built-in library in
`concepts/concepts.toml`. Each concept has a short explanation, the concepts
it builds on, links to documentation, and advice on hunting for the same
problem in your own code. `next` works through lower levels first and waits
on prerequisites.

Languages taught today: Rust, C and C++.

## Using an AI tutor

```
rubberduck mcp
```

starts an MCP server over stdio. Point your assistant at that command. The
tutor can list lessons, start sessions and attempts, give hints, submit and
reveal, read your profile, keep notes, store explanations (shown to you as
unreviewed until you mark them right or wrong with `rubberduck review`),
flag spots and scan. The tutor sees the reference fix so it can teach
toward it; you don't until you reveal.

## Data

- Config: `~/.config/rubberduck/config.toml`
- Data: `~/.local/share/rubberduck/` (lessons, attempts, hints, notes,
  practice worktrees and proposal branches' worktrees)

Delete the data folder to start over.

## License

All rights reserved. See `LICENSE`.
