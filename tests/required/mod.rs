//! The folders of photos that tests need and the repository has not. A test skips without its
//! folder, unless `FCS_RAW_RELEASE` is set: then every photo must be there and be used.

use std::io::Write;
use std::path::{Path, PathBuf};

pub fn is_release() -> bool {
    std::env::var_os("FCS_RAW_RELEASE").is_some()
}

/// To the terminal itself: the harness hides what a passing test prints.
pub fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("a readable folder").path();
        match path.is_dir() {
            true => walk(&path, out),
            false => out.push(path),
        }
    }
}

/// The folder the variable `name` names, or `None` to skip the test.
pub fn folder(name: &str) -> Option<PathBuf> {
    let dir = std::env::var_os(name).filter(|dir| !dir.is_empty());
    if dir.is_none() {
        assert!(!is_release(), "a release check needs {name}");
        say(&format!("SKIPPED, as {name} is not set"));
    }
    dir.map(PathBuf::from)
}

/// Every file of the folder `name` names, in order; none to skip the test.
#[allow(dead_code, reason = "a test of fixed photos needs only their folder")]
pub fn files(name: &str) -> Vec<PathBuf> {
    let Some(dir) = folder(name) else {
        return Vec::new();
    };
    let mut all = Vec::new();
    walk(&dir, &mut all);
    all.sort();
    assert!(!all.is_empty(), "{name}: no files under {}", dir.display());
    all
}

/// One file in how many `FCS_RAW_EVERY` asks for: a release check takes them all.
#[allow(dead_code, reason = "only the corpus is sampled")]
pub fn every() -> usize {
    let Ok(every) = std::env::var("FCS_RAW_EVERY") else {
        return 1;
    };
    assert!(
        !is_release(),
        "a release check cannot use FCS_RAW_EVERY={every}"
    );
    every.parse().unwrap_or(1).max(1)
}
