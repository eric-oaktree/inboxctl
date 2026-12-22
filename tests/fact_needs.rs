//! Tests for `fact_needs`: what a ruleset can read, which drives selective
//! fact loading in the store.

use inboxctl::rules::rules_engine::parse::parse_rules_str;
use inboxctl::rules::rules_engine::{BodyNeeds, FactNeeds, HeaderNeeds, fact_needs};

fn needs(rules: &str) -> FactNeeds {
    fact_needs(&parse_rules_str(rules).expect("test rules must parse"))
}

fn headers(names: &[&str]) -> HeaderNeeds {
    HeaderNeeds::Only(names.iter().map(|n| n.to_string()).collect())
}

#[test]
fn structural_only_ruleset_reads_no_bodies_or_headers() {
    let n = needs("from:github.com age<30d -> tag ci");
    assert_eq!(n.headers, headers(&[]));
    assert_eq!(n.bodies, BodyNeeds::None);
}

#[test]
fn header_field_terms_collect_their_names() {
    let n = needs("list-id:rust-users x-github-repository:/.*/ -> tag t");
    assert_eq!(n.headers, headers(&["list-id", "x-github-repository"]));
    assert_eq!(n.bodies, BodyNeeds::None);
}

#[test]
fn header_names_are_read_in_any_case() {
    let n = needs("List-Id:rust-users -> tag t");
    assert_eq!(n.headers, needs("list-id:rust-users -> tag t").headers);
}

#[test]
fn phrase_rules_gate_body_loading() {
    // Every body-reading rule carries a positive bare text term, so bodies
    // only load where an FTS gate matches.
    let n = needs(
        "\"Meta Ads\" -> tag meta\n\
         from:Nintendo and \"Transaction Statement\" -> tag receipt",
    );
    assert_eq!(
        n.bodies,
        BodyNeeds::Gated(vec![
            "\"Meta Ads\"".into(),
            "\"Transaction Statement\"".into()
        ])
    );
}

#[test]
fn negated_or_bare_body_terms_load_all_bodies() {
    // A bare `-word` rule fires without the word matching — nothing gates.
    assert_eq!(needs("-noise -> tag quiet").bodies, BodyNeeds::All);
    // `body:` field terms have no FTS form.
    assert_eq!(needs("body:invoice -> tag bill").bodies, BodyNeeds::All);
    // A word under `or` cannot gate (the other arm may fire instead).
    assert_eq!(
        needs("invoice or from:billing -> tag bill").bodies,
        BodyNeeds::All
    );
}

#[test]
fn thread_scoped_body_reads_load_all_bodies() {
    // Thread truth is computed over every message; a body-reading scope
    // cannot be bounded by a gate.
    assert_eq!(needs("thread:b:urgent -> tag hot").bodies, BodyNeeds::All);
    // A gated rule with a non-reading thread scope stays gated.
    assert_eq!(
        needs("\"Run succeeded\" thread:is:flagged -> tag ci").bodies,
        BodyNeeds::Gated(vec!["\"Run succeeded\"".into()])
    );
}

#[test]
fn glob_words_do_not_gate_bodies() {
    // FTS phrases cannot express `*`, so a glob word is ungated.
    assert_eq!(needs("build* -> tag ci").bodies, BodyNeeds::All);
}

#[test]
fn mixed_rulesets_take_the_worst_case() {
    let n = needs("\"Run succeeded\" -> tag ci\n-foo -> tag x");
    assert_eq!(n.bodies, BodyNeeds::All);
    assert_eq!(n.headers, headers(&[]));
}

#[test]
fn empty_ruleset_reads_nothing() {
    assert_eq!(needs("# nothing\n").headers, headers(&[]));
    assert_eq!(needs("# nothing\n").bodies, BodyNeeds::None);
}
