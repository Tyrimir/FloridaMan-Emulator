//! Every `LARP_*` switch our launchers set is still read by the code.
//!
//! Upstream renames or retires switches now and then; merged, a launcher
//! that still sets the old name runs without the setting and says nothing
//! (a lost mouse mode, data in the wrong folder). This fails the merge's
//! test run instead.

use std::path::{Path, PathBuf};

/// Our own launchers, beside the workspace's `Cargo.toml`.
const LAUNCHERS: &[&str] = &["Play-FloridaMan.cmd"];

fn names(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("LARP_") {
        let name: String =
            rest[at..].chars().take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_').collect();
        rest = &rest[at + name.len()..];
        if name.len() > "LARP_".len() && !found.contains(&name) {
            found.push(name);
        }
    }
    found
}

fn sources(dir: &Path, out: &mut String) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
        }
    }
}

#[test]
fn every_switch_a_launcher_sets_is_read_by_the_code() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut code = String::new();
    for dir in ["crates", "apps/larp/src"] {
        sources(&root.join(dir), &mut code);
    }
    let read = names(&code);
    let mut missing = Vec::new();
    for launcher in LAUNCHERS {
        let Ok(text) = std::fs::read_to_string(root.join(launcher)) else { continue };
        for name in names(&text) {
            if !read.contains(&name) {
                missing.push(format!("{launcher}: {name}"));
            }
        }
    }
    assert!(missing.is_empty(), "set by a launcher, read nowhere (renamed upstream?): {missing:?}");
}

#[test]
fn names_are_whole_switches() {
    assert_eq!(names("set \"LARP_A_1=x\" & %LARP_B% LARP_A_1 LARP_"), ["LARP_A_1", "LARP_B"]);
}
