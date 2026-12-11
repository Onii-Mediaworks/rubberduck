//! Lesson sources. Each one reads the learner's clones (or files they point
//! at) and returns lessons as pointers: repo, commit, files, lines. Nothing
//! is copied out of the code. Fixes in git history are the first source;
//! analyzer findings the second. More kinds (patterns worth learning, code
//! to explain, refactors) plug in the same way.

pub mod history;
pub mod sarif;

use sha2::{Digest, Sha256};

pub fn fingerprint(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0u8]);
    }
    hex::encode(&h.finalize()[..12])
}
