//! The concept library shipped with Rubberduck (concepts/concepts.toml):
//! generic explainers, prerequisites, and patterns used to tag lessons.

use regex::RegexBuilder;
use serde::{Deserialize, Serialize};

const BUILTIN: &str = include_str!("../concepts/concepts.toml");

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Concept {
    pub id: String,
    pub name: String,
    pub languages: Vec<String>,
    pub level: i64,
    pub prereqs: Vec<String>,
    #[serde(rename = "match")]
    pub patterns: Vec<String>,
    pub hunt: String,
    pub docs: Vec<String>,
    pub explain: String,
}

#[derive(Deserialize)]
struct File {
    concept: Vec<Concept>,
}

pub struct Library {
    pub concepts: Vec<Concept>,
    compiled: Vec<Vec<regex::Regex>>,
}

impl Library {
    pub fn builtin() -> Library {
        let file: File = toml::from_str(BUILTIN).expect("concepts.toml is valid");
        let compiled = file
            .concept
            .iter()
            .map(|c| {
                c.patterns
                    .iter()
                    .map(|p| {
                        RegexBuilder::new(p)
                            .case_insensitive(true)
                            .build()
                            .expect("valid concept pattern")
                    })
                    .collect()
            })
            .collect();
        Library {
            concepts: file.concept,
            compiled,
        }
    }

    pub fn get(&self, id: &str) -> Option<&Concept> {
        self.concepts.iter().find(|c| c.id == id)
    }

    /// Concepts whose patterns match `text`, for a lesson in `language`.
    /// Ordered by how many patterns hit, most first; at most `limit`.
    /// A concept counts its matched prerequisites' hits too.
    pub fn tag(&self, text: &str, language: &str, limit: usize) -> Vec<String> {
        let mut hits: Vec<(usize, &Concept)> = self
            .concepts
            .iter()
            .zip(&self.compiled)
            .filter(|(c, _)| c.languages.iter().any(|l| l == language))
            .map(|(c, res)| (res.iter().filter(|r| r.is_match(text)).count(), c))
            .filter(|(n, _)| *n > 0)
            .collect();
        // A concept that builds on another matched concept is the more specific
        // one, so it also counts its prerequisites' hits and ranks above them.
        let own: Vec<(String, usize)> = hits.iter().map(|(n, c)| (c.id.clone(), *n)).collect();
        for (n, c) in hits.iter_mut() {
            *n += own
                .iter()
                .filter(|(id, _)| c.prereqs.contains(id))
                .map(|(_, m)| m)
                .sum::<usize>();
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.level.cmp(&b.1.level)));
        hits.into_iter().take(limit).map(|(_, c)| c.id.clone()).collect()
    }

    /// The level a lesson starts at: its hardest concept, nudged up for big changes.
    pub fn level(&self, concepts: &[String], changed_lines: usize) -> i64 {
        let base = concepts
            .iter()
            .filter_map(|c| self.get(c))
            .map(|c| c.level)
            .max()
            .unwrap_or(1);
        let size = match changed_lines {
            0..=10 => 0,
            11..=60 => 1,
            _ => 2,
        };
        (base.max(size)).min(4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_loads_and_prereqs_exist() {
        let lib = Library::builtin();
        assert!(lib.concepts.len() >= 10);
        for c in &lib.concepts {
            for p in &c.prereqs {
                assert!(lib.get(p).is_some(), "{} needs unknown {}", c.id, p);
            }
        }
    }

    #[test]
    fn tags_by_language() {
        let lib = Library::builtin();
        let tags = lib.tag(
            "Take locks so a panicking thread no longer poisons; lock().unwrap()",
            "rust",
            3,
        );
        assert_eq!(tags.first().map(String::as_str), Some("mutex-poisoning"));
        assert!(
            !lib.tag("lock().unwrap() poison", "c", 3)
                .contains(&"mutex-poisoning".to_string())
        );
    }
}
