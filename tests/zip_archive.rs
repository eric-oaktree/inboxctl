//! The archive a "Zipped" download hands over is only worth anything if
//! something other than this program can open it, so these tests read it
//! back with an outside ZIP implementation — Python's `zipfile`, which
//! checks each entry's CRC as it extracts — rather than with the writer's
//! own idea of the format. A machine without Python skips them.

use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("inboxctl-zip-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn have_python() -> bool {
    Command::new("python3").arg("-c").arg("import zipfile").status().is_ok_and(|s| s.success())
}

/// Extracts `archive` into `dir` with Python, whose extraction verifies
/// every entry's checksum, and answers with the names it found.
fn extract(archive: &Path, dir: &Path) -> Vec<String> {
    let script = "import sys, zipfile\n\
         with zipfile.ZipFile(sys.argv[1]) as z:\n\
         \x20   z.extractall(sys.argv[2])\n\
         \x20   print('\\n'.join(z.namelist()))\n";
    let out = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(archive)
        .arg(dir)
        .output()
        .expect("run python3");
    assert!(
        out.status.success(),
        "the archive was refused: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

fn write_archive(dir: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
    let bytes = inboxctl::content::zip::archive(entries, chrono::Local::now());
    let path = dir.join("attachments.zip");
    std::fs::write(&path, bytes).expect("write archive");
    path
}

#[test]
fn every_file_comes_back_byte_for_byte() {
    if !have_python() {
        return;
    }
    let dir = temp_dir("recover");
    // A text file, a binary one carrying every byte value, and an empty
    // one — the three shapes an attachment arrives in.
    let binary: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
    let path = write_archive(
        &dir,
        &[("invoice.pdf", b"hello attachment"), ("photo.raw", &binary), ("empty.txt", b"")],
    );

    let out = dir.join("out");
    let names = extract(&path, &out);
    assert_eq!(names, ["invoice.pdf", "photo.raw", "empty.txt"], "in the order they were given");
    assert_eq!(std::fs::read(out.join("invoice.pdf")).expect("read"), b"hello attachment");
    assert_eq!(std::fs::read(out.join("photo.raw")).expect("read"), binary);
    assert_eq!(std::fs::read(out.join("empty.txt")).expect("read"), b"");
}

#[test]
fn a_name_outside_ascii_survives_the_round_trip() {
    if !have_python() {
        return;
    }
    let dir = temp_dir("utf8");
    let name = "faktura-marß-2026.pdf";
    let path = write_archive(&dir, &[(name, b"payload")]);

    let out = dir.join("out");
    assert_eq!(extract(&path, &out), [name]);
    assert_eq!(std::fs::read(out.join(name)).expect("read"), b"payload");
}

#[test]
fn an_archive_of_nothing_is_still_an_archive() {
    if !have_python() {
        return;
    }
    let dir = temp_dir("empty");
    let path = write_archive(&dir, &[]);
    assert!(extract(&path, &dir.join("out")).is_empty());
}
