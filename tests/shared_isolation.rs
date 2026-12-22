//! `src/shared/` reaches nothing outside itself. Every file below it may
//! name `crate::shared::…` and `super::` chains that stay under `shared`,
//! and nothing else of the crate — that is what makes the directory a
//! thing another program can copy whole.

use std::fs;
use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("shared directory is readable") {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            rust_files(&path, into);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            into.push(path);
        }
    }
}

/// How many `super::` steps a file may take before leaving `shared`:
/// one per directory below `shared/`, and one for the file's own module
/// unless it is a `mod.rs`.
fn depth_below_shared(relative: &Path) -> usize {
    let components = relative.components().count();
    if relative.file_name().is_some_and(|name| name == "mod.rs") {
        components - 1
    } else {
        components
    }
}

#[test]
fn shared_modules_reach_nothing_outside_shared() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("shared");
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    assert!(!files.is_empty(), "src/shared holds modules");

    let mut offences = Vec::new();
    for path in &files {
        let relative = path.strip_prefix(&root).expect("under shared");
        let base_depth = depth_below_shared(relative);
        let text = fs::read_to_string(path).expect("shared file is readable");
        // An inline `mod name {` opens one more level, so a `super::`
        // chain inside a test module may climb one step further.
        let mut inline_modules = 0;
        for (index, line) in text.lines().enumerate() {
            let number = index + 1;
            let code = line.split("//").next().unwrap_or("");
            if code.trim_start().starts_with("mod ") && code.trim_end().ends_with('{') {
                inline_modules += 1;
            }
            for (at, _) in code.match_indices("crate::") {
                let before = &code[..at];
                if before.ends_with('$') {
                    continue;
                }
                if !code[at..].starts_with("crate::shared::") {
                    offences.push(format!("{}:{number}: {}", relative.display(), line.trim()));
                }
            }
            let mut rest = code;
            while let Some(at) = rest.find("super::") {
                let chain = rest[at..].split("super::").take_while(|s| s.is_empty()).count();
                // `take_while` counts the empty strings between adjacent
                // `super::` and stops at the first real segment.
                let steps = chain.max(1);
                if steps > base_depth + inline_modules {
                    offences.push(format!("{}:{number}: {}", relative.display(), line.trim()));
                }
                rest = &rest[at + "super::".len() * steps..];
            }
        }
    }
    assert!(
        offences.is_empty(),
        "src/shared reaches outside itself:\n{}",
        offences.join("\n")
    );
}
