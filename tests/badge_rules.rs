//! The Dock badge and the sidebar counters: the rules file's `dot`/`count`
//! rules, answered over the whole corpus rather than the loaded rows.

use inboxctl::rules::badge::{BadgeRules, Corner, CountPaint, Mark, MarkSize, MarkStyle};
use inboxctl::color::parse_color;
use inboxctl::content::email::MessageFlags;
use inboxctl::rules::rules_engine::parse::parse_rules_str;
use inboxctl::store::{EmailStore, NewMessage};

/// A store backed by a unique temp file (FTS + WAL need a real file).
fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-test-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(uid: u32, from: &str, subject: &str) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@test>")),
        date: 1_760_000_000 + uid as i64,
        from_name: None,
        from_addr: from.into(),
        to_addrs: "me@example.com".into(),
        cc_addrs: String::new(),
        subject: subject.into(),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 1000,
        headers: vec![("from".into(), "From".into(), from.into())],
        body: format!("raw {uid}").into_bytes(),
        body_text: "body".into(),
        attachments: vec![],
    }
}

const NOW: i64 = 1_760_100_000;

fn stocked_store(name: &str) -> EmailStore {
    let mut store = temp_store(name);
    let mut flagged = message(1, "boss@corp.example", "urgent");
    flagged.flags = MessageFlags { flagged: true, ..MessageFlags::default() };
    store
        .upsert_messages(&[
            flagged,
            message(2, "a@nintendo.example", "x"),
            message(3, "b@nintendo.example", "y"),
            message(4, "c@sega.example", "z"),
        ])
        .unwrap();
    store
}

#[test]
fn rules_file_dot_and_count_actions_badge_the_icon() {
    let store = stocked_store("badge-rules");
    let ruleset = parse_rules_str(
        "is:flagged -> dot\n\
         from:nintendo -> count, tag store\n\
         from:sega -> tag other\n",
    )
    .unwrap();

    // No ids are handed in: the badge covers messages the GUI never loaded.
    let badge = BadgeRules::from_rule_set(&ruleset).evaluate(&store, NOW).unwrap();
    assert_eq!(
        badge.marks,
        vec![
            Mark { style: MarkStyle::default(), count: None },
            Mark { style: MarkStyle::default(), count: Some(2) },
        ],
    );
    assert_eq!(badge.marks[1].label().as_deref(), Some("2"));
}

#[test]
fn matching_dot_rules_stack_in_their_corner_up_to_the_cap() {
    let store = stocked_store("badge-stack");
    let ruleset = parse_rules_str(
        "is:flagged -> dot red\n\
         from:nintendo -> dot orange\n\
         from:sega -> dot blue\n\
         in:INBOX -> dot green\n\
         subject:x -> dot purple bottomleft\n",
    )
    .unwrap();
    let badge = BadgeRules::from_rule_set(&ruleset).evaluate(&store, NOW).unwrap();

    assert_eq!(badge.marks.len(), 4, "three in the default corner, one elsewhere");
    let topright: Vec<_> = badge
        .marks
        .iter()
        .filter(|mark| mark.style.corner == Corner::TopRight)
        .collect();
    assert_eq!(topright.len(), 3, "the fourth match in that corner is dropped");
    assert_eq!(topright[0].style.color, (0xe0, 0x6c, 0x75), "rule order decides the row");
    assert!(badge.marks.iter().any(|mark| mark.style.corner == Corner::BottomLeft));
}

#[test]
fn two_rules_asking_for_the_same_dot_draw_one() {
    let store = stocked_store("badge-same");
    let ruleset =
        parse_rules_str("from:nintendo -> dot blue small\nsubject:x -> dot blue small\n")
            .unwrap();
    let badge = BadgeRules::from_rule_set(&ruleset).evaluate(&store, NOW).unwrap();
    assert_eq!(badge.marks.len(), 1);
    assert_eq!(badge.marks[0].style.size, MarkSize::Small);
}

#[test]
fn a_message_matching_several_count_rules_is_counted_once() {
    let store = stocked_store("badge-dedup");
    let ruleset = parse_rules_str("from:nintendo -> count\nsubject:x -> count\n").unwrap();
    let badge = BadgeRules::from_rule_set(&ruleset).evaluate(&store, NOW).unwrap();
    assert_eq!(badge.marks.len(), 1, "one style, one counter");
    assert_eq!(badge.marks[0].count, Some(2));
}

#[test]
fn counters_asking_for_different_marks_are_separate_numbers() {
    let store = stocked_store("badge-two-counts");
    let ruleset =
        parse_rules_str("from:nintendo -> count\nis:flagged -> count blue bottomleft\n")
            .unwrap();
    let badge = BadgeRules::from_rule_set(&ruleset).evaluate(&store, NOW).unwrap();
    assert_eq!(badge.marks.len(), 2);
    assert_eq!(badge.marks[0].count, Some(2));
    assert_eq!(badge.marks[1].count, Some(1));
    assert_eq!(badge.marks[1].style.corner, Corner::BottomLeft);
}

#[test]
fn a_counter_nothing_matched_is_left_off_the_icon() {
    let store = stocked_store("badge-empty-count");
    let ruleset = parse_rules_str("from:nobody@example.com -> count\n").unwrap();
    let badge = BadgeRules::from_rule_set(&ruleset).evaluate(&store, NOW).unwrap();
    assert!(badge.marks.is_empty());
}

#[test]
fn a_folder_count_numbers_the_sidebar_and_leaves_the_icon_alone() {
    let store = stocked_store("badge-folder-count");
    let ruleset = parse_rules_str("from:nintendo -> count folder\n").unwrap();
    let rules = BadgeRules::from_rule_set(&ruleset);

    let counts = rules.folder_counts(&store, NOW).unwrap();
    assert_eq!(counts.accounts.get("1"), Some(&vec![2]));
    assert_eq!(counts.folders.get(&("1".to_string(), "INBOX".to_string())), Some(&vec![2]));
    assert!(rules.evaluate(&store, NOW).unwrap().marks.is_empty(), "the icon stays bare");
}

#[test]
fn a_named_folder_takes_the_number_the_holding_folders_would_have_had() {
    let store = stocked_store("badge-named-folder-count");
    let ruleset = parse_rules_str("from:nintendo -> count folder:\"Saved/CI\"\n").unwrap();
    let counts = BadgeRules::from_rule_set(&ruleset).folder_counts(&store, NOW).unwrap();

    assert_eq!(counts.folders.get(&("1".to_string(), "Saved/CI".to_string())), Some(&vec![2]));
    assert_eq!(counts.folders.get(&("1".to_string(), "INBOX".to_string())), None, "not where the mail sits");
    assert_eq!(counts.accounts.get("1"), None, "the account is no total of the folder");
}

#[test]
fn a_named_folder_and_the_holding_folders_are_separate_counters() {
    let store = stocked_store("badge-named-and-holding");
    let ruleset =
        parse_rules_str("from:nintendo -> count folder:Saved\nfrom:nintendo -> count folder\n")
            .unwrap();
    let counts = BadgeRules::from_rule_set(&ruleset).folder_counts(&store, NOW).unwrap();

    // Two counters: the named folder's, then the one counting where the
    // mail is. Every place lists both, in that order.
    assert_eq!(counts.paints.len(), 2);
    assert_eq!(counts.folders.get(&("1".to_string(), "Saved".to_string())), Some(&vec![2, 0]));
    assert_eq!(counts.folders.get(&("1".to_string(), "INBOX".to_string())), Some(&vec![0, 2]));
    assert_eq!(
        counts.accounts.get("1"), Some(&vec![0, 2]),
        "the account counts the rule counting where the mail sits, and only once",
    );
}

#[test]
fn a_folder_a_rule_named_carries_that_number_alone() {
    let store = stocked_store("badge-named-folder-owns-row");
    let ruleset =
        parse_rules_str("from:nintendo -> count folder\nfrom:sega -> count folder:INBOX\n")
            .unwrap();
    let counts = BadgeRules::from_rule_set(&ruleset).folder_counts(&store, NOW).unwrap();

    // INBOX holds the mail the first rule counts, and the second rule sent
    // its number there. The row shows the number sent to it, not both.
    assert_eq!(counts.paints.len(), 2);
    assert_eq!(counts.folders.get(&("1".to_string(), "INBOX".to_string())), Some(&vec![0, 1]));
    assert_eq!(
        counts.accounts.get("1"), Some(&vec![2, 0]),
        "the account still sums the counter that counts where the mail sits",
    );
}

#[test]
fn two_rules_naming_one_folder_count_a_message_once() {
    let store = stocked_store("badge-named-folder-shared");
    let ruleset =
        parse_rules_str("from:nintendo -> count folder:Saved\nsubject:x -> count folder:Saved\n")
            .unwrap();
    let counts = BadgeRules::from_rule_set(&ruleset).folder_counts(&store, NOW).unwrap();
    assert_eq!(counts.folders.get(&("1".to_string(), "Saved".to_string())), Some(&vec![2]));
}

#[test]
fn an_icon_count_leaves_the_sidebar_without_numbers() {
    let store = stocked_store("badge-icon-count");
    let ruleset = parse_rules_str("from:nintendo -> count icon\n").unwrap();
    let rules = BadgeRules::from_rule_set(&ruleset);

    assert_eq!(rules.evaluate(&store, NOW).unwrap().marks[0].count, Some(2));
    assert_eq!(rules.folder_counts(&store, NOW).unwrap(), Default::default());
}

#[test]
fn a_bare_count_marks_the_icon_and_the_folders_together() {
    let store = stocked_store("badge-both-surfaces");
    let ruleset = parse_rules_str("from:nintendo -> count\nfrom:sega -> count folder\n").unwrap();
    let rules = BadgeRules::from_rule_set(&ruleset);

    assert_eq!(rules.evaluate(&store, NOW).unwrap().marks[0].count, Some(2), "sega is not on it");
    let counts = rules.folder_counts(&store, NOW).unwrap();
    assert_eq!(
        counts.folders.get(&("1".to_string(), "INBOX".to_string())), Some(&vec![3]),
        "both rules feed the folder, each message counted once",
    );
}

#[test]
fn a_store_no_rule_counts_on_has_no_sidebar_numbers() {
    let store = stocked_store("badge-no-folder-count");
    let ruleset = parse_rules_str("from:nintendo -> tag store\n").unwrap();
    let counts = BadgeRules::from_rule_set(&ruleset).folder_counts(&store, NOW).unwrap();
    assert!(counts.accounts.is_empty() && counts.folders.is_empty());
}

#[test]
fn without_a_badge_action_the_icon_is_cleared() {
    let store = stocked_store("badge-none");
    let ruleset = parse_rules_str("from:nintendo -> tag store\n").unwrap();
    let rules = BadgeRules::from_rule_set(&ruleset);
    assert!(rules.is_empty());
    let badge = rules.evaluate(&store, NOW).unwrap();
    assert!(badge.marks.is_empty());
}

#[test]
fn trashed_mail_is_counted_nowhere() {
    let mut store = temp_store("badge-trash");
    // The trashed message is the newest, so a rule that stopped at its
    // first match would find it before the one still filed.
    let mut trashed = message(9, "a@nintendo.example", "thrown away");
    trashed.imap_folder = "Trash".into();
    let mut read = message(2, "b@nintendo.example", "read");
    read.flags = MessageFlags { seen: true, ..MessageFlags::default() };
    store.upsert_messages(&[trashed, read, message(1, "c@nintendo.example", "kept")]).unwrap();

    let ruleset =
        parse_rules_str("is:unread -> dot, count folder\nis:unread -> count icon\n").unwrap();
    let rules = BadgeRules::from_rule_set(&ruleset);

    let counts = rules.folder_counts(&store, NOW).unwrap();
    assert_eq!(counts.accounts.get("1"), Some(&vec![1]), "only the message still filed");
    assert_eq!(counts.folders.get(&("1".to_string(), "INBOX".to_string())), Some(&vec![1]));
    assert_eq!(counts.folders.get(&("1".to_string(), "Trash".to_string())), None);

    let badge = rules.evaluate(&store, NOW).unwrap();
    assert_eq!(badge.marks[1].count, Some(1), "the icon counts what the folders do");
    assert_eq!(badge.marks[0].count, None, "the dot still finds the kept message");
}

/// A folder kept off the tree is a folder the rules stay out of: its mail
/// is counted nowhere, whether `hidden_folders` keeps it off the list or
/// `ignored_folders` never syncs it.
#[test]
fn mail_in_a_folder_off_the_tree_is_counted_nowhere() {
    let mut store = temp_store("badge-off-the-tree");
    let mut hidden = message(8, "a@nintendo.example", "hidden");
    hidden.imap_folder = "[Gmail]/All Mail".into();
    let mut ignored = message(9, "b@nintendo.example", "ignored");
    ignored.imap_folder = "Spam".into();
    store
        .replace_imap_folders(
            "1",
            &["INBOX".into()],
            &["[Gmail]/All Mail".into()],
            &["Spam".into()],
        )
        .unwrap();
    store.upsert_messages(&[hidden, ignored, message(1, "c@nintendo.example", "kept")]).unwrap();

    let ruleset = parse_rules_str("is:unread -> dot, count
").unwrap();
    let rules = BadgeRules::from_rule_set(&ruleset);

    let counts = rules.folder_counts(&store, NOW).unwrap();
    assert_eq!(counts.accounts.get("1"), Some(&vec![1]), "only the message on the tree");
    assert_eq!(counts.folders.get(&("1".to_string(), "INBOX".to_string())), Some(&vec![1]));
    assert_eq!(counts.folders.get(&("1".to_string(), "[Gmail]/All Mail".to_string())), None);
    assert_eq!(counts.folders.get(&("1".to_string(), "Spam".to_string())), None);
    assert_eq!(rules.evaluate(&store, NOW).unwrap().marks[1].count, Some(1));
}

#[test]
fn a_dot_goes_out_when_only_trashed_mail_matches() {
    let mut store = temp_store("badge-trash-only");
    let mut trashed = message(9, "a@nintendo.example", "thrown away");
    trashed.imap_folder = "Trash".into();
    store.upsert_messages(&[trashed]).unwrap();

    let ruleset = parse_rules_str("is:unread -> dot, count\n").unwrap();
    let rules = BadgeRules::from_rule_set(&ruleset);
    assert!(rules.evaluate(&store, NOW).unwrap().marks.is_empty());
    let counts = rules.folder_counts(&store, NOW).unwrap();
    assert!(counts.accounts.is_empty() && counts.folders.is_empty());
}

/// A rule naming no place is drawn in both, so a colored count reaches the
/// sidebar without the word `folder` in it. This is the line the demo film
/// opens with.
#[test]
fn a_count_naming_no_place_paints_the_sidebar_too() {
    let store = stocked_store("badge-count-both-places");
    let ruleset = parse_rules_str("is:unread -> count color blue\n").unwrap();
    let rules = BadgeRules::from_rule_set(&ruleset);
    let counts = rules.folder_counts(&store, NOW).unwrap();

    assert_eq!(counts.paints, vec![CountPaint { color: Some(parse_color("blue").unwrap()), background: None }]);
    assert!(counts.folders.values().any(|numbers| numbers.iter().any(|n| *n > 0)));
    assert!(!rules.evaluate(&store, NOW).unwrap().marks.is_empty(), "the icon is marked as well");
}

/// Counters drawn differently are different counters: each keeps its own
/// number, and every place lists them in the order the rules named them.
#[test]
fn counters_drawn_differently_stand_side_by_side_in_rule_order() {
    let store = stocked_store("badge-painted-counters");
    let ruleset = parse_rules_str(
        "from:nintendo -> count folder color red\n\
         from:sega -> count folder background blue\n",
    )
    .unwrap();
    let counts = BadgeRules::from_rule_set(&ruleset).folder_counts(&store, NOW).unwrap();

    let red = parse_color("red").unwrap();
    let blue = parse_color("blue").unwrap();
    assert_eq!(
        counts.paints,
        vec![
            CountPaint { color: Some(red), background: None },
            CountPaint { color: None, background: Some(blue) },
        ],
    );
    assert_eq!(
        counts.folders.get(&("1".to_string(), "INBOX".to_string())),
        Some(&vec![2, 1]),
        "the nintendo pair under the red counter, the sega message under the blue one",
    );
    assert_eq!(counts.accounts.get("1"), Some(&vec![2, 1]));
}

/// Rules asking for the same colors on the same place feed one number, the
/// way two plain counters already do.
#[test]
fn rules_drawing_their_number_the_same_way_feed_one_counter() {
    let store = stocked_store("badge-shared-paint");
    let ruleset = parse_rules_str(
        "from:nintendo -> count folder color red\n\
         from:sega -> count folder color red\n",
    )
    .unwrap();
    let counts = BadgeRules::from_rule_set(&ruleset).folder_counts(&store, NOW).unwrap();

    assert_eq!(counts.paints.len(), 1);
    assert_eq!(counts.folders.get(&("1".to_string(), "INBOX".to_string())), Some(&vec![3]));
}

/// A counter no message reached still holds its place, so the numbers
/// beside one folder line up with the numbers beside the next.
#[test]
fn a_counter_nothing_matched_keeps_its_place_in_the_row() {
    let store = stocked_store("badge-empty-slot");
    let ruleset = parse_rules_str(
        "from:nobody@example.com -> count folder color red\n\
         from:sega -> count folder color green\n",
    )
    .unwrap();
    let counts = BadgeRules::from_rule_set(&ruleset).folder_counts(&store, NOW).unwrap();

    assert_eq!(counts.paints.len(), 2);
    assert_eq!(counts.folders.get(&("1".to_string(), "INBOX".to_string())), Some(&vec![0, 1]));
}
