//! A settings file kept as a documented template merged into the reader's
//! own copy.
//!
//! The template is `config.toml` as the program ships it: `##:` lines carry
//! the prose for an option and `#:` lines carry the TOML, either the value
//! the release ships or an example of an option that has no value until the
//! reader gives it one. On every startup the template is merged into the
//! reader's file and the result written back, so an option a release added
//! arrives in their file with its explanation while their values, their
//! ordering and their own `#` notes stay where they put them. The merged
//! document is the configuration; there is no second overlay pass.

use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The reader's own file: `<config dir>/<program>/config.toml`.
pub fn user_config_path() -> Result<PathBuf, Box<dyn Error>> {
    Ok(super::dirs::app_config_dir()?.join("config.toml"))
}

/// Writes the template beside the program's directory as
/// `<config dir>/<program>.default.toml`, for reference. Rewritten on
/// every start, so it always shows the release that is running.
pub fn materialize_template(template: &str) -> Result<(), Box<dyn Error>> {
    let name = format!("{}.default.toml", super::APP_NAME);
    fs::write(super::dirs::config_dir()?.join(name), template)?;
    Ok(())
}

/// The template merged into the reader's text: what their file should
/// hold now. A value of the wrong type is refused here, naming the line it
/// was written on, so nothing is written back over the reader's own
/// spelling of it.
pub fn merge_template(template: &str, user: &str) -> Result<String, Box<dyn Error>> {
    let merged = documented_toml::merge(template, user)?;
    if let Some(error) = merged
        .report
        .diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.severity == documented_toml::Severity::Error)
    {
        return Err(format!(
            "line {}, column {}: {}: {}",
            error.line, error.column, error.path, error.kind
        )
        .into());
    }
    Ok(merged.to_toml_string())
}

/// [`merge_template`] that carries on past the reader's mistakes. A line
/// that is not TOML, or a value of the wrong type, is blanked out of the
/// text being merged and reported; everything else in the file still
/// counts. Blanking keeps the line count, so every report names the line
/// the reader wrote. The reader's file is not touched.
pub fn merge_template_lenient(template: &str, user: &str) -> Result<(String, Vec<String>), Box<dyn Error>> {
    let mut user = user.to_string();
    let mut errors = Vec::new();
    // Every pass blanks at least one line, so the file runs out first.
    for _ in 0..=user.lines().count() {
        let merged = match documented_toml::merge(template, &user) {
            Ok(merged) => merged,
            Err(documented_toml::Error::UserParse { source }) => {
                let line = source.span().map_or(0, |span| line_at(&user, span.start));
                errors.push(format!("line {}: {}", line + 1, source.message().trim()));
                user = blank_lines(&user, line, line);
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let wrong: Vec<_> = merged
            .report
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity == documented_toml::Severity::Error)
            .collect();
        if wrong.is_empty() {
            return Ok((merged.to_toml_string(), errors));
        }
        for error in wrong {
            errors.push(format!(
                "line {}, column {}: {}: {}",
                error.line, error.column, error.path, error.kind
            ));
            let first = error.line.saturating_sub(1);
            let path: Vec<Step> = error.path.segments().map(|key| Step::Key(key.to_string())).collect();
            // A value can run over several lines; all of them go.
            let last = span_of(&user, &path)
                .map_or(first, |span| line_at(&user, span.end.saturating_sub(1)).max(first));
            user = blank_lines(&user, first, last);
        }
    }
    Err("the settings file does not parse".into())
}

/// One step into a TOML document: a key of a table, or an element of an
/// array.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Key(String),
    Index(usize),
}

/// A path as the reader would find it: `accounts[1].incoming.port`.
pub fn dotted(path: &[Step]) -> String {
    let mut text = String::new();
    for step in path {
        match step {
            Step::Key(key) => {
                if !text.is_empty() {
                    text.push('.');
                }
                text.push_str(key);
            }
            Step::Index(index) => text.push_str(&format!("[{index}]")),
        }
    }
    text
}

/// The 0-based line the byte `offset` of `text` is on.
pub fn line_at(text: &str, offset: usize) -> usize {
    let offset = offset.min(text.len());
    text.as_bytes()[..offset].iter().filter(|&&byte| byte == b'\n').count()
}

/// `text` with the lines `first..=last` (0-based) emptied, their line
/// endings kept.
fn blank_lines(text: &str, first: usize, last: usize) -> String {
    text.split_inclusive('\n')
        .enumerate()
        .map(|(index, line)| {
            if index < first || index > last {
                return line;
            }
            let content = line.trim_end_matches(['\n', '\r']);
            &line[content.len()..]
        })
        .collect()
}

/// A place in a parsed document the walk below can stand on.
#[derive(Clone, Copy)]
enum Node<'a> {
    Item(&'a toml_edit::Item),
    Table(&'a toml_edit::Table),
    Value(&'a toml_edit::Value),
}

impl<'a> Node<'a> {
    fn span(self) -> Option<std::ops::Range<usize>> {
        match self {
            Node::Item(item) => item.span(),
            Node::Table(table) => table.span(),
            Node::Value(value) => value.span(),
        }
    }

    fn child(self, step: &Step) -> Option<Node<'a>> {
        match (self, step) {
            (Node::Item(toml_edit::Item::Table(table)), _) => Node::Table(table).child(step),
            (Node::Item(toml_edit::Item::Value(value)), _) => Node::Value(value).child(step),
            (Node::Item(toml_edit::Item::ArrayOfTables(tables)), Step::Index(index)) => {
                tables.get(*index).map(Node::Table)
            }
            (Node::Table(table), Step::Key(key)) => table.get(key).map(Node::Item),
            (Node::Value(toml_edit::Value::InlineTable(table)), Step::Key(key)) => {
                table.get(key).map(Node::Value)
            }
            (Node::Value(toml_edit::Value::Array(array)), Step::Index(index)) => {
                array.get(*index).map(Node::Value)
            }
            _ => None,
        }
    }

    /// Every node under this one with the path to it and the bytes it
    /// covers, key included.
    fn collect(self, path: &mut Vec<Step>, into: &mut Vec<(std::ops::Range<usize>, Vec<Step>)>) {
        let mut visit = |step: Step, node: Node<'a>, key: Option<&toml_edit::Key>, into: &mut Vec<_>| {
            path.push(step);
            let span = match (key.and_then(toml_edit::Key::span), node.span()) {
                (Some(key), Some(value)) => Some(key.start.min(value.start)..key.end.max(value.end)),
                (key, value) => value.or(key),
            };
            if let Some(span) = span {
                into.push((span, path.clone()));
            }
            node.collect(path, into);
            path.pop();
        };
        match self {
            Node::Item(toml_edit::Item::Table(table)) => Node::Table(table).collect(path, into),
            Node::Item(toml_edit::Item::Value(value)) => Node::Value(value).collect(path, into),
            Node::Item(toml_edit::Item::ArrayOfTables(tables)) => {
                for (index, table) in tables.iter().enumerate() {
                    visit(Step::Index(index), Node::Table(table), None, into);
                }
            }
            Node::Table(table) => {
                for (key, item) in table.iter() {
                    visit(Step::Key(key.to_string()), Node::Item(item), table.key(key), into);
                }
            }
            Node::Value(toml_edit::Value::InlineTable(table)) => {
                for (key, value) in table.iter() {
                    visit(Step::Key(key.to_string()), Node::Value(value), table.key(key), into);
                }
            }
            Node::Value(toml_edit::Value::Array(array)) => {
                for (index, value) in array.iter().enumerate() {
                    visit(Step::Index(index), Node::Value(value), None, into);
                }
            }
            _ => {}
        }
    }
}

/// The bytes of `text` the value at `path` is written on, where the text
/// parses and has that path.
pub fn span_of(text: &str, path: &[Step]) -> Option<std::ops::Range<usize>> {
    let document = toml_edit::Document::parse(text).ok()?;
    let mut node = Node::Item(document.as_item());
    for step in path {
        node = node.child(step)?;
    }
    node.span()
}

/// The path of the innermost value written at byte `offset` of `text`, or
/// of the last one that starts before it: a table missing a key is
/// reported where the table starts.
pub fn path_at(text: &str, offset: usize) -> Option<Vec<Step>> {
    let document = toml_edit::Document::parse(text).ok()?;
    let mut nodes = Vec::new();
    Node::Item(document.as_item()).collect(&mut Vec::new(), &mut nodes);
    let inside = nodes
        .iter()
        .filter(|(span, _)| span.contains(&offset))
        .min_by_key(|(span, _)| span.len());
    let before = || {
        nodes
            .iter()
            .filter(|(span, _)| span.start <= offset)
            .max_by_key(|(span, path)| (span.start, path.len()))
    };
    inside.or_else(before).map(|(_, path)| path.clone())
}

/// Writes the reader's file, creating its directory on the way.
pub fn save_user_config(text: &str) -> Result<(), Box<dyn Error>> {
    let path = user_config_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    write_atomically(&path, text)
}

/// Writes through a sibling temporary file and renames it over the target,
/// so an interrupted write cannot leave the reader with half a file. The
/// temporary is the target's whole name between a leading dot and `.new`:
/// a file with no extension, or with dots in its name, gets one of its
/// own, and one a crash leaves behind is hidden from a directory that is
/// read for its file names, as the address lists' is.
pub fn write_atomically(path: &Path, text: &str) -> Result<(), Box<dyn Error>> {
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().ok_or("a file to write needs a name")?);
    name.push(".new");
    let temporary = path.with_file_name(name);
    fs::write(&temporary, text)?;
    fs::rename(&temporary, path)?;
    Ok(())
}

/// The text of a file that need not exist: `None` when it does not. Any
/// other failure to read it is the caller's to report.
pub fn read_optional(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// A TOML file that need not exist, decoded: `None` when it does not.
pub fn load_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, Box<dyn Error>> {
    match read_optional(path)? {
        Some(text) => Ok(Some(toml::from_str(&text)?)),
        None => Ok(None),
    }
}

/// Encodes `value` as TOML and writes it whole, creating the directory on
/// the way.
pub fn save_toml<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), Box<dyn Error>> {
    let text = toml::to_string(value)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    write_atomically(path, &text)
}

#[cfg(test)]
mod tests {
    use super::{
        Step, load_toml, merge_template, merge_template_lenient, path_at, read_optional, save_toml,
        write_atomically,
    };

    #[test]
    fn a_line_that_is_not_toml_costs_that_line_alone() {
        let template = "##: Shown.\n#: show = true\n##: Size.\n#: size = 3\n[ui]\nshow = true\nsize = 3\n";
        let (merged, errors) = merge_template_lenient(template, "[ui]\nshow = \"unterminated\nsize = 9\n")
            .expect("the template is sound");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].starts_with("line 2:"), "{errors:?}");
        let value: toml::Value = toml::from_str(&merged).expect("the merge parses");
        assert_eq!(value["ui"]["size"].as_integer(), Some(9));
        assert_eq!(value["ui"]["show"].as_bool(), Some(true));
    }

    #[test]
    fn a_value_of_the_wrong_type_over_several_lines_goes_whole() {
        let template = "##: Shown.\n#: show = true\n##: Size.\n#: size = 3\n[ui]\nshow = true\nsize = 3\n";
        let (merged, errors) = merge_template_lenient(template, "[ui]\nshow = [\n  \"a\",\n]\nsize = 9\n")
            .expect("the template is sound");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].starts_with("line 2,"), "{errors:?}");
        let value: toml::Value = toml::from_str(&merged).expect("the merge parses");
        assert_eq!(value["ui"]["show"].as_bool(), Some(true));
        assert_eq!(value["ui"]["size"].as_integer(), Some(9));
    }

    #[test]
    fn a_place_in_the_text_names_its_path_through_arrays_of_tables() {
        let text = "[[a]]\nx = 1\n[[a]]\nx = \"s\"\n";
        let offset = text.find("\"s\"").expect("the value");
        assert_eq!(
            path_at(text, offset),
            Some(vec![Step::Key("a".into()), Step::Index(1), Step::Key("x".into())])
        );
    }

    #[test]
    fn a_written_file_replaces_the_old_one_whole() {
        let dir = std::env::temp_dir()
            .join(format!("{}-config-write-{}", super::super::APP_NAME, std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory to write in");
        let path = dir.join("config.toml");
        write_atomically(&path, "first = 1\n").expect("the first write");
        write_atomically(&path, "second = 2\n").expect("the second write");
        assert_eq!(std::fs::read_to_string(&path).expect("the file"), "second = 2\n");
        let left: Vec<_> = std::fs::read_dir(&dir).expect("the directory").flatten().map(|entry| entry.file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from("config.toml")], "the temporary file was left behind");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A directory of the test's own, gone when the test is.
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("{}-config-{name}-{}", super::super::APP_NAME, std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory to write in");
        dir
    }

    #[test]
    fn a_file_with_no_extension_is_written_whole_beside_a_namesake() {
        let dir = scratch("bare");
        std::fs::write(dir.join("rules.toml"), "other\n").expect("the namesake");
        write_atomically(&dir.join("rules"), "a -> b\n").expect("the write");
        assert_eq!(std::fs::read_to_string(dir.join("rules")).expect("the file"), "a -> b\n");
        assert_eq!(std::fs::read_to_string(dir.join("rules.toml")).expect("the namesake"), "other\n");
        let left: Vec<_> = std::fs::read_dir(&dir).expect("the directory").flatten().collect();
        assert_eq!(left.len(), 2, "{left:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_file_that_is_not_there_reads_as_none_and_another_failure_is_an_error() {
        let dir = scratch("optional");
        assert_eq!(read_optional(&dir.join("absent")).expect("absence is not an error"), None);
        std::fs::write(dir.join("present"), "text").expect("the file");
        assert_eq!(read_optional(&dir.join("present")).expect("the read").as_deref(), Some("text"));
        assert!(read_optional(&dir).is_err(), "a directory is not a file to read");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_saved_value_comes_back_and_its_directory_is_made_on_the_way() {
        let dir = scratch("toml");
        let path = dir.join("deeper").join("state.toml");
        assert_eq!(load_toml::<Vec<(String, i64)>>(&path).expect("absence").map(|v| v.len()), None);
        let saved = std::collections::BTreeMap::from([("width".to_string(), 3_i64)]);
        save_toml(&path, &saved).expect("the save");
        let loaded: std::collections::BTreeMap<String, i64> =
            load_toml(&path).expect("the load").expect("the file is there");
        assert_eq!(loaded, saved);
        std::fs::write(&path, "width = \"wide\"\n").expect("a wrong value");
        assert!(load_toml::<std::collections::BTreeMap<String, i64>>(&path).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_value_of_the_wrong_type_names_its_line() {
        let template = "##: Whether pictures are shown.\n#: show = true\n[ui]\nshow = true\n";
        let error = merge_template(template, "[ui]\n\nshow = \"maybe\"")
            .expect_err("a string where a boolean belongs")
            .to_string();
        assert!(error.contains("show"), "{error}");
        assert!(error.contains("line 3"), "{error}");
    }

    #[test]
    fn an_option_the_reader_left_out_arrives_with_its_explanation() {
        let template = "##: Whether pictures are shown.\n#: show = true\n[ui]\nshow = true\n";
        let merged = merge_template(template, "").expect("an empty file merges");
        assert!(merged.contains("show"), "{merged}");
    }
}
