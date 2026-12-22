//! The rules engine, and the file it is read from.
//!
//! The language lives in `shared::rules_engine`; what is here is the one
//! thing that belongs to this program alone — where its rules file is and
//! what happens to the address lists an older version wrote into it.

pub use crate::shared::rules_engine::*;

/// Path of the user's rules file (`$XDG_CONFIG_HOME/inboxctl/rules`).
pub fn rules_file_path() -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    Ok(crate::shared::dirs::app_config_dir()?.join("rules"))
}

/// Loads the ruleset from the user's rules file, with the address lists it
/// names read from their own files. A missing file is an empty ruleset. A
/// line that does not parse is logged and left out; the rest applies.
pub fn load_rules_file() -> Result<RuleSet, Box<dyn std::error::Error>> {
    let path = rules_file_path()?;
    let text = load_rules_text()?;
    let (mut set, errors) = parse::parse_rules_lenient(&text, &parse::KnownFolders::unchecked());
    if !errors.is_empty() {
        crate::debug_log!("invalid rules file {}:\n{errors}", path.display());
    }
    resolve_address_lists(&mut set)?;
    Ok(set)
}

/// The rules file as it now stands, with any address-list definitions an
/// older version wrote already moved out into their own files. Everything
/// that reads the file goes through this, so nothing ever holds the text
/// the migration has retired. A missing file is empty text.
pub fn load_rules_text() -> Result<String, Box<dyn std::error::Error>> {
    let path = rules_file_path()?;
    let Some(text) = crate::shared::config_file::read_optional(&path)? else {
        return Ok(String::new());
    };
    migrate_address_list_defs(&path, text)
}

/// Reads the file behind every `addresslist:<NAME>` the ruleset names.
/// A name with no file yields no entries and so matches nothing, which is
/// what a list the reader has not written yet should do.
pub fn resolve_address_lists(set: &mut RuleSet) -> Result<(), Box<dyn std::error::Error>> {
    for rule in &set.rules {
        crate::rules::addresslists::resolve_into(&rule.pred, &mut set.lists)?;
    }
    Ok(())
}

/// Resolves the `addresslist:`/`subjectlist:` references of predicates
/// that stand outside the rules file: a search, a display rule. Address
/// lists come from their own files, subject lists from the rules file,
/// each read only when a predicate names one. A name nothing backs is
/// left out and so never matches; [`unknown_list_refs`] names those for a
/// caller that would rather refuse them.
pub fn resolve_lists<'a>(
    preds: impl IntoIterator<Item = &'a Pred>,
) -> Result<Lists, Box<dyn std::error::Error>> {
    resolve_lists_with(preds, crate::rules::addresslists::load, || Ok(load_rules_file()?.lists.subject))
}

/// [`resolve_lists`] reading through the two loaders it is handed.
fn resolve_lists_with<'a>(
    preds: impl IntoIterator<Item = &'a Pred>,
    mut address: impl FnMut(&str) -> Result<Option<AddressList>, Box<dyn std::error::Error>>,
    subject: impl FnOnce() -> Result<SubjectLists, Box<dyn std::error::Error>>,
) -> Result<Lists, Box<dyn std::error::Error>> {
    let preds: Vec<&Pred> = preds.into_iter().collect();
    let mut lists = Lists::default();
    for pred in &preds {
        crate::rules::addresslists::resolve_into_with(pred, &mut lists, &mut address)?;
    }
    if preds.iter().any(|pred| !unknown_subject_list_refs(pred, &lists).is_empty()) {
        lists.subject = subject()?;
    }
    Ok(lists)
}

type SubjectLists = std::collections::BTreeMap<String, SubjectList>;

/// Moves `addresslist NAME = a, b` lines a rules file written by an older
/// version still carries into their own files, and rewrites the rules file
/// without them.
fn migrate_address_list_defs(
    path: &std::path::Path,
    text: String,
) -> Result<String, Box<dyn std::error::Error>> {
    let dir = crate::rules::addresslists::addresslists_dir()?;
    let Some(rest) = crate::rules::addresslists::migrate_rules_text(&text, &dir)? else {
        return Ok(text);
    };
    crate::shared::config_file::write_atomically(path, &rest)?;
    crate::debug_log!("{}", crate::labels::diagnostics::moved_address_lists_out_into(path.display(), dir.display()));
    Ok(rest)
}


#[cfg(test)]
mod tests {
    use super::*;

    fn address(name: &str) -> Result<Option<AddressList>, Box<dyn std::error::Error>> {
        Ok((name == "team").then(|| AddressList { name: name.to_string(), patterns: Vec::new() }))
    }

    #[test]
    fn the_rules_file_is_read_only_for_a_subject_list_someone_names() {
        let plain = parse::parse_query("from:a@example.com and addresslist:team").expect("a query");
        let lists = resolve_lists_with([&plain], address, || Err("the rules file was read".into()))
            .expect("no subject list is named");
        assert!(lists.address.contains_key("team"));

        let naming = parse::parse_query("subjectlist:noise").expect("a query");
        let error = resolve_lists_with([&plain, &naming], address, || Err("the rules file was read".into()))
            .expect_err("a subject list is named");
        assert_eq!(error.to_string(), "the rules file was read");
    }

    #[test]
    fn a_name_nothing_backs_is_left_out_for_the_caller_to_report() {
        let pred = parse::parse_query("addresslist:nobody or subjectlist:nothing").expect("a query");
        let lists = resolve_lists_with([&pred], address, || Ok(SubjectLists::new())).expect("the lists");
        assert_eq!(lists, Lists::default());
        assert_eq!(unknown_list_refs(&pred, &lists).len(), 2);
    }

    #[test]
    fn every_predicate_handed_over_has_its_lists_read_once() {
        let first = parse::parse_query("addresslist:team").expect("a query");
        let second = parse::parse_query("not addresslist:team").expect("a query");
        let mut reads = 0;
        let lists = resolve_lists_with(
            [&first, &second],
            |name| {
                reads += 1;
                address(name)
            },
            || Ok(SubjectLists::new()),
        )
        .expect("the lists");
        assert_eq!((lists.address.len(), reads), (1, 1));
    }
}
