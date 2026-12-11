//! Thin wrappers over the `git` command. Using the command (not a library)
//! keeps the tool small and behaves exactly like the git the learner uses.

use anyhow::{Context, Result, bail};
use std::path::Path;
use std::process::Command;

pub fn run(repo: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .with_context(|| format!("running git {}", args.join(" ")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let why = if stderr.trim().is_empty() {
            String::from_utf8_lossy(&out.stdout)
        } else {
            stderr
        };
        bail!("git {} failed: {}", args.join(" "), why.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn head(repo: &Path) -> Result<String> {
    Ok(run(repo, &["rev-parse", "HEAD"])?.trim().to_string())
}

/// The file's text at a commit, or None if it isn't there.
pub fn show_file(repo: &Path, commit: &str, path: &str) -> Option<String> {
    run(repo, &["show", &format!("{commit}:{path}")]).ok()
}

/// Line ranges a commit touched in a file, counted in the file as it was
/// before the commit (the code the learner will read).
pub fn old_hunk_ranges(repo: &Path, commit: &str, path: &str) -> Result<Vec<(u32, u32)>> {
    let diff = run(repo, &["show", "--format=", "--unified=0", commit, "--", path])?;
    Ok(parse_old_ranges(&diff))
}

pub fn parse_old_ranges(diff: &str) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for line in diff.lines().filter(|l| l.starts_with("@@ -")) {
        // "@@ -12,3 +12,4 @@" : old start 12, old length 3
        let old = line[4..].split_whitespace().next().unwrap_or("");
        let mut parts = old.split(',');
        let start: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let len: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
        // A pure insertion has length 0; point at the line before it.
        let (from, to) = if len == 0 {
            (start.max(1), start.max(1))
        } else {
            (start, start + len - 1)
        };
        out.push((from, to));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::parse_old_ranges;

    #[test]
    fn reads_old_side_of_hunks() {
        let diff = "@@ -10,3 +10,5 @@ fn a()\n-x\n@@ -40 +42,2 @@\n@@ -7,0 +8,2 @@\n";
        assert_eq!(parse_old_ranges(diff), vec![(10, 12), (40, 40), (7, 7)]);
    }
}
