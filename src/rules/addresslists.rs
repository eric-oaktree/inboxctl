//! Named address lists, one file each under `$XDG_CONFIG_HOME/inboxctl/
//! addresslists/`. A rule or a query names one as `addresslist:<NAME>`; the
//! file called `<NAME>` in that directory holds what the name matches, one
//! entry per line:
//!
//! ```text
//! # people who always get through
//! boss@example.com
//! "jane doe"
//! /^ops-\d+@example\.com$/
//! ```
//!
//! A bare line is a word match (the same word/segment rules as
//! `field:value`, so `*` and `?` glob), a quoted line matches a whole
//! value, and a `/…/` line is a case-insensitive regex. Blank lines and
//! `#` lines are skipped.
//!
//! Entries are tried against the same text `from:`, `to:` and `cc:` read:
//! the sender's name, the sender's address, and the to and cc headers as
//! they were written. A list can name a sender the way the reader sees it,
//! `Nautilus`, and not only `newsletters@nautil.us`.
//!
//! The lists used to be written in the rules file itself as
//! `addresslist NAME = a, b, c`. A rules file still carrying those lines is
//! migrated on load: each definition becomes a file here and the line goes.

use std::error::Error;
use std::path::PathBuf;

use crate::rules::rules_engine::{AddressList, ListPattern, Lists, Pred};

/// What a list file is created with, so an editor always opens something
/// that says what belongs in it.
pub const TEMPLATE: &str = "\
# One entry per line, matched against the sender's name, the sender's
# address, and the to and cc headers. A bare line matches whole words
# (`*` and `?` glob), a quoted line matches a whole value, `/…/` is a
# regex.
#
# boss@example.com
# \"Jane Doe\"
# *@family.example
# /^ops-\\d+@example\\.com$/
";

/// Where the list files live.
pub fn addresslists_dir() -> Result<PathBuf, Box<dyn Error>> {
    Ok(crate::shared::dirs::app_config_dir()?.join("addresslists"))
}

/// Whether `name` can be a list file. Names come from the rules file, so a
/// name that would reach outside the directory is refused rather than
/// resolved.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// The file `addresslist:<NAME>` reads.
pub fn addresslist_path(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    if !valid_name(name) {
        return Err(crate::labels::addresslists::not_usable_address_list_name(name).into());
    }
    Ok(addresslists_dir()?.join(name))
}

/// Reads one list file's entries. A line is one entry.
pub fn parse_addresslist(text: &str) -> Vec<ListPattern> {
    let (lines, _) = crate::rules::rules_engine::lines::logical_lines(text, false);
    lines.iter().map(|line| parse_entry(line.text.trim())).collect()
}

/// One entry line. An unterminated quote or slash is taken as the bare text
/// it looks like. A list file has no way to report an error, and a line
/// that matches nothing is worse than one that matches literally.
fn parse_entry(line: &str) -> ListPattern {
    if let Some(inner) = line.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) {
        return ListPattern::Exact(inner.to_string());
    }
    if line.len() >= 2
        && let Some(inner) = line.strip_prefix('/').and_then(|rest| rest.strip_suffix('/'))
        && regex::Regex::new(&format!("(?i){inner}")).is_ok()
    {
        return ListPattern::Regex(inner.to_string());
    }
    ListPattern::Glob(line.to_string())
}

/// The lines of a list file that do not hold a usable regex, 0-based.
/// What the editor marks when the file is saved.
pub fn invalid_regex_lines(text: &str) -> Vec<usize> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| {
            let line = line.trim();
            line.len() >= 2
                && line.starts_with('/')
                && line.ends_with('/')
                && regex::Regex::new(&format!("(?i){}", &line[1..line.len() - 1])).is_err()
        })
        .map(|(index, _)| index)
        .collect()
}

/// Loads one list. `None` when no file of that name exists.
pub fn load(name: &str) -> Result<Option<AddressList>, Box<dyn Error>> {
    load_in(&addresslists_dir()?, name)
}

/// [`load`] out of a named directory.
pub fn load_in(dir: &std::path::Path, name: &str) -> Result<Option<AddressList>, Box<dyn Error>> {
    if !valid_name(name) {
        return Ok(None);
    }
    let text = crate::shared::config_file::read_optional(&dir.join(name))?;
    Ok(text.map(|text| AddressList {
        name: name.to_string(),
        patterns: parse_addresslist(&text),
    }))
}

/// The names of the list files on disk, sorted.
pub fn names_on_disk() -> Vec<String> {
    let Ok(dir) = addresslists_dir() else { return Vec::new() };
    names_in(&dir)
}

/// [`names_on_disk`] of a named directory.
pub fn names_in(dir: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            entry.file_type().ok()?.is_file().then_some(())?;
            let name = entry.file_name().into_string().ok()?;
            valid_name(&name).then_some(name)
        })
        .collect();
    names.sort();
    names
}

/// Every `addresslist:<NAME>` a predicate names, in the order met.
pub fn referenced_names(pred: &Pred, out: &mut Vec<String>) {
    match pred {
        Pred::And(ps) | Pred::Or(ps) => ps.iter().for_each(|p| referenced_names(p, out)),
        Pred::Not(p) | Pred::ThreadScope(p) => referenced_names(p, out),
        Pred::AddressList(name)
            if !out.iter().any(|seen| seen == name) => {
                out.push(name.clone());
            }
        _ => {}
    }
}

/// Reads the list files a predicate names into `lists`. A name with no file
/// is left out, which is what [`crate::rules::rules_engine::unknown_list_refs`]
/// reports on.
pub fn resolve_into(pred: &Pred, lists: &mut Lists) -> Result<(), Box<dyn Error>> {
    resolve_into_with(pred, lists, load)
}

/// [`resolve_into`] reading each list through `load`.
pub fn resolve_into_with(
    pred: &Pred,
    lists: &mut Lists,
    mut load: impl FnMut(&str) -> Result<Option<AddressList>, Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    let mut names = Vec::new();
    referenced_names(pred, &mut names);
    for name in names {
        if lists.address.contains_key(&name) {
            continue;
        }
        if let Some(list) = load(&name)? {
            lists.address.insert(name, list);
        }
    }
    Ok(())
}

/// Writes a list file, making the directory on the way.
pub fn write_in(dir: &std::path::Path, name: &str, text: &str) -> Result<PathBuf, Box<dyn Error>> {
    if !valid_name(name) {
        return Err(crate::labels::addresslists::not_usable_address_list_name(name).into());
    }
    std::fs::create_dir_all(dir)?;
    let path = dir.join(name);
    crate::shared::config_file::write_atomically(&path, text)?;
    Ok(path)
}

/// Moves the `addresslist NAME = a, b` definitions a rules file written by an
/// older version still carries into `dir`, one file each, and gives back
/// the rules text without those lines. `None` when the text carries none.
/// A name that already has a file keeps the file: what is on disk was
/// written later than the line being retired.
pub fn migrate_rules_text(
    text: &str,
    dir: &std::path::Path,
) -> Result<Option<String>, Box<dyn Error>> {
    let (defs, rest) = crate::rules::rules_engine::parse::split_address_list_defs(text);
    if defs.is_empty() {
        return Ok(None);
    }
    for (name, patterns) in &defs {
        if load_in(dir, name)?.is_some() {
            continue;
        }
        write_in(dir, name, &entries_to_file_text(patterns))?;
    }
    Ok(Some(rest))
}

/// The file text an old in-rules definition becomes: one entry per line,
/// written back in the syntax the list files use.
pub fn entries_to_file_text(patterns: &[ListPattern]) -> String {
    let mut text = String::new();
    for pattern in patterns {
        match pattern {
            ListPattern::Regex(re) => text.push_str(&format!("/{re}/\n")),
            ListPattern::Exact(value) => text.push_str(&format!("\"{value}\"\n")),
            // An old bare entry was a substring partial; the file syntax has
            // no substring entry, so it becomes the glob that spans the
            // same addresses.
            ListPattern::Partial(value) => text.push_str(&format!("*{value}*\n")),
            ListPattern::Glob(value) => text.push_str(&format!("{value}\n")),
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_kinds() {
        let patterns = parse_addresslist(
            "# a comment\n\nboss@example.com\n\"jane doe\"\n/^ops-\\d+@/\n*@family.example\n",
        );
        assert_eq!(
            patterns,
            vec![
                ListPattern::Glob("boss@example.com".into()),
                ListPattern::Exact("jane doe".into()),
                ListPattern::Regex("^ops-\\d+@".into()),
                ListPattern::Glob("*@family.example".into()),
            ]
        );
    }

    #[test]
    fn a_broken_regex_line_stays_literal_and_is_reported() {
        assert_eq!(parse_addresslist("/bad(/\n"), vec![ListPattern::Glob("/bad(/".into())]);
        assert_eq!(invalid_regex_lines("ok@example.com\n/bad(/\n"), vec![1]);
        assert!(invalid_regex_lines("/^fine$/\n").is_empty());
    }

    #[test]
    fn a_write_cut_short_leaves_no_list_of_its_own_behind() {
        let dir = std::env::temp_dir().join(format!("inboxctl-lists-interrupted-{}", std::process::id()));
        write_in(&dir, "VIP", "boss@example.com\n").expect("the list is written");
        // What an interrupted write of the same list leaves beside it.
        std::fs::write(dir.join(".VIP.new"), "half a li").expect("the leftover");
        assert_eq!(names_in(&dir), ["VIP"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn names_that_would_leave_the_directory_are_refused() {
        assert!(valid_name("VIP"));
        assert!(valid_name("work.team"));
        assert!(!valid_name(""));
        assert!(!valid_name(".."));
        assert!(!valid_name("a/b"));
        assert!(addresslist_path("../rules").is_err());
    }

    #[test]
    fn old_definitions_convert_to_file_lines() {
        let text = entries_to_file_text(&[
            ListPattern::Partial("boss@example.com".into()),
            ListPattern::Glob("*@family.example".into()),
            ListPattern::Regex("^x".into()),
            ListPattern::Exact("jane doe".into()),
        ]);
        assert_eq!(text, "*boss@example.com*\n*@family.example\n/^x/\n\"jane doe\"\n");
    }

    /// A directory of this test's own, gone by the time it returns.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("inboxctl-addresslists-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch directory");
        dir
    }

    #[test]
    fn old_definitions_become_files_and_leave_the_rules_text() {
        let dir = scratch("migrate");
        let rest = migrate_rules_text(
            "addresslist VIP = boss@example.com, /^x/\n\
             addresslist:VIP -> tag vip\n",
            &dir,
        )
        .expect("migration runs")
        .expect("there was something to move");
        assert_eq!(rest, "addresslist:VIP -> tag vip\n");
        let list = load_in(&dir, "VIP").expect("read back").expect("the file is there");
        assert_eq!(
            list.patterns,
            vec![
                ListPattern::Glob("*boss@example.com*".into()),
                ListPattern::Regex("^x".into()),
            ]
        );
        assert_eq!(names_in(&dir), vec!["VIP".to_string()]);
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    #[test]
    fn migration_leaves_a_file_that_is_already_there_alone() {
        let dir = scratch("keep");
        write_in(&dir, "VIP", "kept@example.com\n").expect("write the file first");
        migrate_rules_text("addresslist VIP = other@example.com\n", &dir)
            .expect("migration runs")
            .expect("there was something to move");
        let list = load_in(&dir, "VIP").expect("read back").expect("the file is there");
        assert_eq!(list.patterns, vec![ListPattern::Glob("kept@example.com".into())]);
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    #[test]
    fn rules_text_with_no_definitions_is_left_where_it_is() {
        let dir = scratch("nothing");
        assert!(
            migrate_rules_text("addresslist:VIP -> tag vip\n", &dir)
                .expect("migration runs")
                .is_none()
        );
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    #[test]
    fn references_are_collected_once_each() {
        let pred = crate::rules::rules_engine::parse::parse_query(
            "addresslist:VIP or (addresslist:VIP and addresslist:Team)",
        )
        .expect("query parses");
        let mut names = Vec::new();
        referenced_names(&pred, &mut names);
        assert_eq!(names, vec!["VIP".to_string(), "Team".to_string()]);
    }
}
