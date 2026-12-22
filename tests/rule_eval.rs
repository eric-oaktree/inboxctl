//! Evaluator tests: matching semantics, fixpoint chaining, conflicts.

use std::collections::BTreeSet;

use inboxctl::rules::rules_engine::eval::{classify, classify_all, CompiledPred, MessageFacts};
use inboxctl::rules::rules_engine::parse::{parse_query, parse_rules_str};
use inboxctl::rules::addresslists::parse_addresslist;
use inboxctl::rules::rules_engine::{AddressList, Lists, RuleSet};

const NOW: i64 = 1_760_000_000;

fn rules(text: &str) -> RuleSet {
    parse_rules_str(text).expect("test rules must parse")
}

fn github_facts() -> MessageFacts {
    MessageFacts {
        from_name: "GitHub".into(),
        from_addr: "notifications@github.com".into(),
        subject: "[keyframe/app] Run succeeded".into(),
        body_text: "The run succeeded in 3 minutes.".into(),
        server_folder: "INBOX".into(),
        size_bytes: 4096,
        date: NOW - 3600,
        ..MessageFacts::default()
    }
}

#[test]
fn github_rule_files_under_captured_path() {
    let rules = rules(
        r"from:notifications@github.com subject:/^\[(?<org>[^\/]+)\/(?<repo>[^\]]+)\] Run succeeded/ -> file ${org}/${repo}/Run Succeeded",
    );
    let outcome = classify(&rules, &github_facts(), NOW);
    assert_eq!(outcome.fired, 1);
    assert!(outcome.placements.contains("keyframe/app/Run Succeeded"), "{outcome:?}");
    // Default placement is always kept.
    assert!(outcome.placements.contains("INBOX"));
}

#[test]
fn word_matches_whole_segments_only() {
    let mut facts = github_facts();
    facts.from_addr = "support@services.ovhcloud.com".into();

    // `from:ovh` must NOT match ovhcloud.com; `from:ovh*` must.
    let miss = classify(&rules("from:ovh -> tag hit"), &facts, NOW);
    assert_eq!(miss.fired, 0);
    let hit = classify(&rules("from:ovh* -> tag hit"), &facts, NOW);
    assert_eq!(hit.fired, 1);
    // Full segment matches without glob.
    let seg = classify(&rules("from:ovhcloud -> tag hit"), &facts, NOW);
    assert_eq!(seg.fired, 1);
    // Whole-value glob with @ works too.
    let whole = classify(&rules("from:*@services.ovhcloud.com -> tag hit"), &facts, NOW);
    assert_eq!(whole.fired, 1);
}

#[test]
fn exact_match_is_whole_value_case_insensitive() {
    let facts = github_facts();
    assert_eq!(classify(&rules("from=Notifications@GitHub.com -> tag t"), &facts, NOW).fired, 1);
    assert_eq!(classify(&rules("from=notifications -> tag t"), &facts, NOW).fired, 0);
}

#[test]
fn bare_word_hits_body_and_is_word_bounded() {
    let facts = github_facts();
    assert_eq!(classify(&rules("succeeded -> tag t"), &facts, NOW).fired, 1);
    // Word-boundary: `succeed` is not the word `succeeded`.
    assert_eq!(classify(&rules("succeed -> tag t"), &facts, NOW).fired, 0);
}

#[test]
fn bare_phrase_is_word_bounded() {
    let facts = github_facts();
    assert_eq!(classify(&rules("\"run succeeded\" -> tag t"), &facts, NOW).fired, 1);
    // Word-boundary at both ends: `run succeed` is not `run succeeded`.
    assert_eq!(classify(&rules("\"run succeed\" -> tag t"), &facts, NOW).fired, 0);
    assert_eq!(classify(&rules("\"un succeeded\" -> tag t"), &facts, NOW).fired, 0);
}

#[test]
fn header_fields_fall_through_to_kv_headers() {
    let mut facts = github_facts();
    facts.headers.push(("list-id".into(), "<rust-users.example.com>".into()));
    let outcome = classify(&rules("list-id:rust-users -> file Lists/Rust, mark read"), &facts, NOW);
    assert_eq!(outcome.fired, 1);
    assert!(outcome.placements.contains("Lists/Rust"));
    assert_eq!(outcome.mark_read, Some(true));
}

#[test]
fn size_age_and_flag_predicates() {
    let mut facts = github_facts();
    facts.size_bytes = 6 * 1024 * 1024;
    facts.has_attachment = true;
    facts.seen = false;
    let outcome = classify(&rules("size>5M has:attachment is:unread -> tag big"), &facts, NOW);
    assert_eq!(outcome.fired, 1);
    assert!(outcome.tags.contains("big"));

    facts.seen = true;
    let outcome = classify(&rules("size>5M has:attachment is:unread -> tag big"), &facts, NOW);
    assert_eq!(outcome.fired, 0);
}

#[test]
fn chaining_reaches_fixpoint_regardless_of_rule_order() {
    // Rule B depends on the tag produced by rule A; listed B first on
    // purpose — unordered semantics must still fire both.
    let rules = rules(
        "tag:ci -> file CI/All\n\
         from:notifications@github.com -> tag ci\n",
    );
    let outcome = classify(&rules, &github_facts(), NOW);
    assert_eq!(outcome.fired, 2);
    assert!(outcome.placements.contains("CI/All"));
    assert!(outcome.tags.contains("ci"));
}

#[test]
fn a_negated_condition_reads_the_same_state_whatever_the_rule_order() {
    let forward = rules(
        "from:notifications@github.com -> tag x\n\
         -tag:x -> tag y\n",
    );
    let backward = rules(
        "-tag:x -> tag y\n\
         from:notifications@github.com -> tag x\n",
    );
    let forward = classify(&forward, &github_facts(), NOW);
    let backward = classify(&backward, &github_facts(), NOW);
    assert_eq!(forward.tags, backward.tags);
    assert_eq!(forward.fired, backward.fired);
}

#[test]
fn a_set_large_enough_to_split_across_workers_classifies_like_each_message_alone() {
    let rules = rules(
        "from:notifications@github.com -> tag ci\n\
         tag:ci -> file CI/All\n\
         subject:succeeded* -> mark read\n\
         in:CI/All -tag:quiet -> tag loud\n",
    );
    let corpus: Vec<(i64, MessageFacts)> = (0..400)
        .map(|i| {
            let mut facts = github_facts();
            facts.thread_id = i;
            if i % 3 == 0 {
                facts.from_addr = format!("person{i}@example.com");
            }
            if i % 5 == 0 {
                facts.subject = format!("Run {i} failed");
            }
            (i, facts)
        })
        .collect();

    let together = classify_all(&rules, &corpus, NOW);
    assert_eq!(together.len(), corpus.len());
    for ((id, outcome), (_, facts)) in together.iter().zip(&corpus) {
        assert_eq!(outcome, &classify(&rules, facts, NOW), "message {id}");
    }
}

#[test]
fn folder_query_matches_server_folder_before_classification() {
    let pred = parse_query("folder:INBOX").unwrap();
    let compiled = CompiledPred::compile(&pred, &Lists::default());

    assert!(compiled.matches(&github_facts(), NOW).is_some());
}

#[test]
fn folder_query_matches_descendants_of_group() {
    let mut facts = github_facts();
    facts.server_folder = "Race/Ads/Promo".into();

    let group = CompiledPred::compile(&parse_query("folder:Race/Ads").unwrap(), &Lists::default());
    assert!(group.matches(&facts, NOW).is_some(), "group prefix must match leaf descendants");

    let sibling = CompiledPred::compile(&parse_query("folder:Race/Ad").unwrap(), &Lists::default());
    assert!(sibling.matches(&facts, NOW).is_none(), "segment prefix alone must not match");
}

#[test]
fn in_folder_chains_on_placements() {
    let rules = rules(
        "from:notifications@github.com -> file Dev/GitHub\n\
         in:Dev/GitHub -> tag dev\n\
         in:INBOX -> tag inboxed\n",
    );
    let outcome = classify(&rules, &github_facts(), NOW);
    assert_eq!(outcome.fired, 3);
    assert!(outcome.tags.contains("dev"));
    assert!(outcome.tags.contains("inboxed"));
}

#[test]
fn mark_conflict_is_withheld_and_tagged() {
    let rules = rules(
        "from:notifications@github.com -> mark read\n\
         subject:succeeded* -> mark unread\n",
    );
    let outcome = classify(&rules, &github_facts(), NOW);
    assert_eq!(outcome.mark_read, None, "conflicting marks must be withheld");
    assert!(outcome.tags.contains("conflict"));
    assert!(!outcome.conflicts.is_empty());
}

#[test]
fn move_conflict_only_on_distinct_targets() {
    let same = classify(
        &rules("from:github.com* -> move Archive/GitHub\nsubject:Run* -> move Archive/GitHub\n"),
        &github_facts(),
        NOW,
    );
    assert_eq!(same.move_to.as_deref(), Some("Archive/GitHub"));
    assert!(same.conflicts.is_empty());

    let differing = classify(
        &rules("from:notifications@github.com -> move A\nsubject:succeeded* -> move B\n"),
        &github_facts(),
        NOW,
    );
    assert_eq!(differing.move_to, None);
    assert!(differing.tags.contains("conflict"));
}

#[test]
fn archive_sets_the_outcome_and_conflicts_with_move() {
    let archived = classify(
        &rules("from:github.com* -> archive, mark read\n"),
        &github_facts(),
        NOW,
    );
    assert!(archived.archive);
    assert!(archived.conflicts.is_empty());

    // Archive plus an explicit move are two physical moves: both withheld.
    let conflicted = classify(
        &rules("from:notifications@github.com -> archive\nsubject:succeeded* -> move A\n"),
        &github_facts(),
        NOW,
    );
    assert!(!conflicted.archive);
    assert_eq!(conflicted.move_to, None);
    assert!(conflicted.tags.contains("conflict"));
}

#[test]
fn delete_sets_the_outcome_and_conflicts_with_moving_the_message() {
    let deleted = classify(&rules("from:github.com* -> delete\n"), &github_facts(), NOW);
    assert!(deleted.delete);
    assert!(deleted.conflicts.is_empty());

    // Deleting is final, so a rule that also keeps the message somewhere
    // withholds both.
    let against_move = classify(
        &rules("from:notifications@github.com -> delete\nsubject:succeeded* -> move A\n"),
        &github_facts(),
        NOW,
    );
    assert!(!against_move.delete);
    assert_eq!(against_move.move_to, None);
    assert!(against_move.tags.contains("conflict"));

    let against_archive = classify(
        &rules("from:notifications@github.com -> delete, archive\n"),
        &github_facts(),
        NOW,
    );
    assert!(!against_archive.delete);
    assert!(!against_archive.archive);
    assert!(against_archive.tags.contains("conflict"));
}

#[test]
fn tag_add_remove_conflict_and_deferred_removal() {
    // +x and -x for the same tag: pair withheld, conflict tag set.
    let outcome = classify(
        &rules("from:notifications@github.com -> tag x\nsubject:succeeded* -> tag -x\n"),
        &github_facts(),
        NOW,
    );
    assert!(!outcome.tags.contains("x"));
    assert!(outcome.tags.contains("conflict"));

    // Removal is deferred: a rule matching tag:x still fires (no retraction),
    // even though another rule removes a different tag.
    let outcome = classify(
        &rules(
            "from:notifications@github.com -> tag x\n\
             tag:x -> file Saw/X\n\
             subject:succeeded* -> tag -y\n",
        ),
        &github_facts(),
        NOW,
    );
    assert!(outcome.placements.contains("Saw/X"));
    assert!(outcome.tags.contains("x"));
}

#[test]
fn each_rule_fires_at_most_once() {
    // A rule whose own effect keeps its condition true must not loop.
    let outcome = classify(&rules("in:INBOX -> file INBOX\n"), &github_facts(), NOW);
    assert_eq!(outcome.fired, 1);
}

#[test]
fn declared_noop_actions_are_reported_not_applied() {
    let outcome = classify(
        &rules(r#"from:notifications@github.com -> notify "run: ${subject}", sound ping, script ~/bin/x"#),
        &github_facts(),
        NOW,
    );
    assert_eq!(outcome.fired, 1);
    assert_eq!(
        outcome.pending,
        vec![
            "notify run: [keyframe/app] Run succeeded".to_string(),
            "sound ping".to_string(),
            "script ~/bin/x".to_string(),
        ]
    );
}

#[test]
fn or_and_negation_semantics() {
    let facts = github_facts();
    assert_eq!(
        classify(&rules("(from:nobody* or subject:Run*) -tag:whatever -> tag t"), &facts, NOW).fired,
        1
    );
    assert_eq!(classify(&rules("from:nobody* or subject:Nope* -> tag t"), &facts, NOW).fired, 0);
    assert_eq!(classify(&rules("-from:notifications@github.com -> tag t"), &facts, NOW).fired, 0);
}

#[test]
fn account_predicate() {
    let mut facts = github_facts();
    facts.account = "1".into();
    assert_eq!(classify(&rules("account:1 -> tag t"), &facts, NOW).fired, 1);
    assert_eq!(classify(&rules("account:2 -> tag t"), &facts, NOW).fired, 0);
}

#[test]
fn address_list_entries_match_words_whole_values_and_regexes() {
    let mut rules = rules("addresslist:VIP -> tag vip\n");
    rules.lists.address.insert(
        "VIP".into(),
        AddressList {
            name: "VIP".into(),
            patterns: parse_addresslist(
                "boss@example.com\n*@family.example\n\"jane@corp.example\"\n/^important-\\d+@/\n",
            ),
        },
    );
    let mut facts = github_facts();

    // A bare entry matches whole words, so a longer address around it does
    // not count.
    facts.from_addr = "boss@example.com".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 1, "word match on from");
    facts.from_addr = "the-boss@example.com.mx".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 0, "not a word of the address");

    // A glob entry matches a to address.
    facts.from_addr = "nobody@nowhere.example".into();
    facts.to_addrs = "kid@family.example".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 1, "glob on to");

    // A quoted entry is the whole address and nothing longer.
    facts.to_addrs = "jane@corp.example".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 1, "whole value on to");
    facts.to_addrs = "jane@corp.example.org".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 0, "longer than the whole value");

    // Regex on cc.
    facts.to_addrs = String::new();
    facts.cc_addrs = "important-42@corp.example".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 1, "regex on cc");

    facts.cc_addrs = "unimportant@corp.example".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 0, "no entry matches");
}

/// The list is tried against the sender's name as well as the address, so
/// a letter from `Nautilus <newsletters@nautil.us>` is named by what the
/// reader sees in the list, not only by an address the name hides.
#[test]
fn address_list_entries_match_the_sender_name() {
    let mut rules = rules("addresslist:News -> tag news\n");
    rules.lists.address.insert(
        "News".into(),
        AddressList {
            name: "News".into(),
            patterns: parse_addresslist("Nautilus\n\"Mindomo Team\"\n"),
        },
    );
    let mut facts = github_facts();

    // The address holds no word "nautilus", since the dot in `nautil.us`
    // breaks it, so only the name can carry this match.
    facts.from_name = "Nautilus".into();
    facts.from_addr = "newsletters@nautil.us".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 1, "bare entry on the sender name");

    // A quoted entry is the whole name and nothing longer.
    facts.from_name = "Mindomo Team".into();
    facts.from_addr = "webmaster@mindomo.com".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 1, "whole value on the sender name");
    facts.from_name = "Mindomo Team Support".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 0, "longer than the whole value");
}

#[test]
fn an_address_list_no_file_backs_matches_nothing() {
    let rules = rules("addresslist:GONE -> tag vip\n");
    let facts = github_facts();
    assert_eq!(classify(&rules, &facts, NOW).fired, 0);
}

#[test]
fn subject_list_matches_subject_only() {
    let rules = rules(
        "subjectlist CI = \"run succeeded\", build*, /(?-i)^URGENT/\n\
         subjectlist:CI -> tag ci\n",
    );
    let mut facts = github_facts();
    // Quoted partial is a case-insensitive substring of the subject.
    assert_eq!(classify(&rules, &facts, NOW).fired, 1, "quoted partial");

    facts.subject = "Nightly builds are green".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 1, "glob entry");

    facts.subject = "URGENT: disk full".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 1, "regex entry");
    facts.subject = "urgent: disk full".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 0, "(?-i) opts out of case folding");

    // Subject lists never look at addresses.
    facts.subject = "hello".into();
    facts.from_addr = "build1@example.com".into();
    assert_eq!(classify(&rules, &facts, NOW).fired, 0, "address is not consulted");
}

/// Facts matching a real GitHub notification: `List-Id` carries
/// `owner/repo <repo.owner.github.com>`.
fn github_list_id_facts() -> MessageFacts {
    MessageFacts {
        from_name: "GitHub".into(),
        from_addr: "notifications@github.com".into(),
        subject: "[example/flash] Run succeeded (#7)".into(),
        body_text: "The workflow run succeeded.".into(),
        server_folder: "INBOX".into(),
        size_bytes: 4096,
        date: NOW - 3600,
        headers: vec![(
            "list-id".into(),
            "example/flash <flash.example.github.com>".into(),
        )],
        ..MessageFacts::default()
    }
}

#[test]
fn file_template_slash_escape_files_under_plain_path() {
    // The user's rule, verbatim: `\/` in the template must file under a
    // plain `/`-separated path, not a folder name containing a backslash.
    let rules = rules(
        r#"age<30d from:notifications@github.com "Run succeeded" list-id:/^(?<owner>[^\/ <]+)\/(?<repo>[^ <]+)/ -> file GH2/success/${owner}\/${repo}"#,
    );
    let outcome = classify(&rules, &github_list_id_facts(), NOW);
    assert_eq!(outcome.fired, 1);
    assert!(outcome.placements.contains("GH2/success/example/flash"), "{outcome:?}");
}

#[test]
fn file_paths_normalize_repeated_and_edge_separators() {
    // Written with `//` (a previous workaround attempt) it files the same
    // as with single separators; leading/trailing separators fall away.
    let doubled = classify(
        &rules(r#"list-id:/(?<o>[^\/ ]+)\/(?<r>[^ <]+)/ -> file GH/${o}//${r}/"#),
        &github_list_id_facts(),
        NOW,
    );
    assert!(doubled.placements.contains("GH/example/flash"), "{doubled:?}");
    assert!(!doubled.placements.iter().any(|p| p.contains("//")), "{doubled:?}");
    assert!(!doubled.placements.iter().any(|p| p.starts_with('/') || p.ends_with('/')));

    // An all-separator template is not a placement at all.
    let empty = classify(
        &rules(r#"list-id:/(?<o>[^\/ ]+)/ -> file "//""#),
        &github_list_id_facts(),
        NOW,
    );
    assert_eq!(empty.placements, BTreeSet::from(["INBOX".to_string()]));
}

/// A higher priority settles what rules of a lower one disagree with, and
/// leaves their other actions in place.
#[test]
fn higher_priority_settles_a_move_conflict() {
    let outcome = classify(
        &rules(
            "subject:succeeded* -> mark read, move Trash, priority 10\n\
             from:github.com -> move Github, tag gh\n",
        ),
        &github_facts(),
        NOW,
    );
    assert_eq!(outcome.move_to.as_deref(), Some("Trash"));
    assert_eq!(outcome.mark_read, Some(true));
    assert!(outcome.conflicts.is_empty(), "{:?}", outcome.conflicts);
    assert!(!outcome.tags.contains("conflict"));
    assert!(outcome.tags.contains("gh"), "lower rule's other actions still apply");
}

/// Rules of one priority that disagree still conflict, even when a lower
/// one would break the tie.
#[test]
fn equal_top_priority_still_conflicts() {
    let outcome = classify(
        &rules(
            "from:notifications@github.com -> move A, priority 5\n\
             subject:succeeded* -> move B, priority 5\n\
             from:github.com -> move C\n",
        ),
        &github_facts(),
        NOW,
    );
    assert_eq!(outcome.move_to, None);
    assert!(outcome.tags.contains("conflict"));
}

/// Move, archive and delete compete as one: the highest priority among
/// them decides where the message ends up.
#[test]
fn priority_decides_between_move_archive_and_delete() {
    let archived = classify(
        &rules("from:github.com -> move A\nsubject:succeeded* -> archive, priority 1\n"),
        &github_facts(),
        NOW,
    );
    assert!(archived.archive);
    assert_eq!(archived.move_to, None);
    assert!(archived.conflicts.is_empty());

    let kept = classify(
        &rules("from:github.com -> delete, priority -1\nsubject:succeeded* -> move A\n"),
        &github_facts(),
        NOW,
    );
    assert!(!kept.delete);
    assert_eq!(kept.move_to.as_deref(), Some("A"));
    assert!(kept.conflicts.is_empty());
}

/// Marks, flags and tags follow the higher priority too.
#[test]
fn priority_settles_marks_flags_and_tags() {
    let outcome = classify(
        &rules(
            "from:github.com -> mark unread, flag 2, tag x\n\
             subject:succeeded* -> mark read, unflag, tag -x, priority 3\n\
             from:notifications@github.com -> tag -y, priority -1\n\
             subject:succeeded* -> tag y\n",
        ),
        &github_facts(),
        NOW,
    );
    assert_eq!(outcome.mark_read, Some(true));
    assert_eq!(outcome.flagged, Some(false));
    assert!(!outcome.tags.contains("x"), "{:?}", outcome.tags);
    assert!(outcome.tags.contains("y"), "{:?}", outcome.tags);
    assert!(outcome.conflicts.is_empty(), "{:?}", outcome.conflicts);
}
