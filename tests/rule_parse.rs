//! Parser tests for the one-line rule/query language.

use inboxctl::rules::badge::{Corner, CountStyle, MarkSize, MarkStyle};
use inboxctl::rules::rules_engine::parse::{
    parse_query, parse_rule, parse_rules_lenient, parse_rules_str, split_address_list_defs,
    KnownFolders,
};
use inboxctl::rules::rules_engine::{
    folder_paint, folder_paintings, local_day, Action, CmpOp, FileModifiers, FlagPred, FolderPaint,
    FolderSort, ListPattern, Pred, SortKey, TagOp, TplPart,
};

/// A field takes its regex after the `:`, and inside a thread scope too.
#[test]
fn a_field_reads_a_regex_after_its_colon() {
    let regex = |query: &str| match parse_query(query).unwrap() {
        Pred::FieldRegex { field, pattern, .. } => (field, pattern),
        Pred::ThreadScope(inner) => match *inner {
            Pred::FieldRegex { field, pattern, .. } => (format!("thread {field}"), pattern),
            other => panic!("{query}: {other:?}"),
        },
        other => panic!("{query}: {other:?}"),
    };
    assert_eq!(regex(r"subject:/^\[CI\] (a\/b)/"), ("subject".into(), r"^\[CI\] (a/b)".into()));
    assert_eq!(regex("s:/^re:/"), ("subject".into(), "^re:".into()));
    assert_eq!(regex("list-id:/rust/"), ("list-id".into(), "rust".into()));
    assert_eq!(regex(r"thread:body:/merged #\d+/"), ("thread body".into(), r"merged #\d+".into()));
    assert_eq!(regex("thread:/x/"), ("thread".into(), "x".into()));
    assert!(parse_query("subject:/unclosed").is_err());
    assert!(parse_query("subject:/(/").is_err());
}

/// `field~/re/`, the spelling before `field:/re/`, still reads the same.
#[test]
fn the_older_tilde_regex_still_reads() {
    for (old, new) in [
        ("subject~/^re:/", "subject:/^re:/"),
        ("thread:body~/x/", "thread:body:/x/"),
        (r"from~/@(?<org>[^.]+)\./ is:unread", r"from:/@(?<org>[^.]+)\./ is:unread"),
    ] {
        assert_eq!(parse_query(old).unwrap(), parse_query(new).unwrap(), "{old}");
    }
}

/// A rules file with a mistake in it still runs every rule written right.
#[test]
fn a_line_that_does_not_parse_costs_that_rule_alone() {
    let text = "from:a -> tag x\nfrom:b and -> tag y\nfrom:c \\\n -> tag z\n";
    let (set, errors) = parse_rules_lenient(text, &KnownFolders::unchecked());
    let kept: Vec<&str> = set.rules.iter().map(|rule| rule.text.as_str()).collect();
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(kept[0].starts_with("from:a") && kept[1].starts_with("from:c"), "{kept:?}");
    assert!(errors.starts_with("line 2"), "{errors}");
    assert_eq!(errors.lines().count(), 1, "{errors}");
    assert!(parse_rules_str(text).is_err());
}

#[test]
fn a_rule_naming_what_does_not_exist_is_left_out_on_its_own() {
    let known = KnownFolders::from_paths(["INBOX".to_string()]);
    let text = "from:a -> move Nowhere\nsubjectlist:missing -> tag y\nfrom:b -> tag z\n";
    let (set, errors) = parse_rules_lenient(text, &known);
    assert_eq!(set.rules.len(), 1);
    assert!(set.rules[0].text.starts_with("from:b"));
    assert_eq!(errors.lines().count(), 2, "{errors}");
}

/// `thread_id:` names one conversation by the store's own id, and refuses
/// anything that is not a number rather than reading it as a header.
#[test]
fn parses_a_thread_id() {
    assert_eq!(parse_query("thread_id:4271").unwrap(), Pred::ThreadId(4271));
    let combined = parse_query("thread_id:4271 is:unread").unwrap();
    let Pred::And(parts) = &combined else { panic!("expected And, got {combined:?}") };
    assert_eq!(parts[0], Pred::ThreadId(4271));
    assert!(parse_query("thread_id:soon").is_err());
}

/// `id:` names one message by the store's own id. A non-number is an error,
/// not a search of an `Id:` header.
#[test]
fn parses_a_message_id() {
    assert_eq!(parse_query("id:918").unwrap(), Pred::Id(918));
    let combined = parse_query("-id:918 is:unread").unwrap();
    let Pred::And(parts) = &combined else { panic!("expected And, got {combined:?}") };
    assert_eq!(parts[0], Pred::Not(Box::new(Pred::Id(918))));
    assert!(parse_query("id:latest").is_err());
    assert!(parse_query("id:").is_err());
}

/// `date:today` is the day of the run; any other `date:` value is still a
/// search of the Date header.
#[test]
fn parses_date_today() {
    assert_eq!(parse_query("date:today").unwrap(), Pred::Today);
    assert_eq!(parse_query("-date:today").unwrap(), Pred::Not(Box::new(Pred::Today)));
    assert_eq!(parse_query("(date:today)").unwrap(), Pred::Today);
    assert!(matches!(parse_query("date:todays").unwrap(), Pred::FieldGlob { .. }));
    assert!(matches!(parse_query("date:mon").unwrap(), Pred::FieldGlob { .. }));
}

/// A local day holds its own start, ends where the next one starts, and a
/// clock change stretches it by an hour at most.
#[test]
fn local_days_tile_the_timeline() {
    let mut now = 1_700_000_000;
    for _ in 0..800 {
        let (start, end) = local_day(now);
        assert!(start <= now && now < end, "{now} outside {start}..{end}");
        assert!((23 * 3600..=25 * 3600).contains(&(end - start)), "day of {} s", end - start);
        assert_eq!(local_day(end).0, end);
        assert_eq!(local_day(start), (start, end));
        now += 86_400 - 1234;
    }
}

#[test]
fn parses_the_github_rule() {
    let rule = parse_rule(
        r"from:notifications@github.com subject:/^\[(?<org>[^\/]+)\/(?<repo>[^\]]+)\] Run succeeded/ -> file ${org}/${repo}/Run Succeeded",
    )
    .unwrap();

    let Pred::And(parts) = &rule.pred else { panic!("expected And, got {:?}", rule.pred) };
    assert_eq!(parts.len(), 2);
    assert_eq!(
        parts[0],
        Pred::FieldGlob { field: "from".into(), pattern: "notifications@github.com".into() }
    );
    let Pred::FieldRegex { field, .. } = &parts[1] else { panic!("expected regex term") };
    assert_eq!(field, "subject");

    assert_eq!(rule.actions.len(), 1);
    let Action::File(template, _) = &rule.actions[0] else { panic!("expected file action") };
    assert_eq!(
        template.parts,
        vec![
            TplPart::Ref("org".into()),
            TplPart::Lit("/".into()),
            TplPart::Ref("repo".into()),
            TplPart::Lit("/Run Succeeded".into()),
        ]
    );
}

#[test]
fn shorthands_expand_to_promoted_fields() {
    let a = parse_query("f:ovh* s:faktura b:vat").unwrap();
    let b = parse_query("from:ovh* subject:faktura body:vat").unwrap();
    assert_eq!(a, b);
}

#[test]
fn folder_alias_matches_in_predicate() {
    assert_eq!(parse_query("folder:Race/Ads").unwrap(), Pred::InFolder("Race/Ads".into()));
}

#[test]
fn or_binds_looser_than_implicit_and() {
    let pred = parse_query("a b or c").unwrap();
    let Pred::Or(arms) = pred else { panic!("expected Or at top") };
    assert_eq!(arms.len(), 2);
    assert_eq!(arms[0], Pred::And(vec![Pred::Word("a".into()), Pred::Word("b".into())]));
    assert_eq!(arms[1], Pred::Word("c".into()));
}

#[test]
fn explicit_and_matches_implicit_and() {
    assert_eq!(parse_query("a and b or c").unwrap(), parse_query("a b or c").unwrap());
    assert_eq!(parse_query("a and (b or c)").unwrap(), parse_query("a (b or c)").unwrap());
}

#[test]
fn explicit_and_requires_a_right_hand_condition() {
    for query in ["a and", "a and or b", "a and and b", "a and -> tag x"] {
        let err = parse_query(query).unwrap_err();
        assert!(err.msg.contains("after `and`"), "{query}: {err}");
    }
}

#[test]
fn parens_and_negation() {
    let pred = parse_query("(from:x.com or from:y.com) -is:flagged").unwrap();
    let Pred::And(parts) = pred else { panic!("expected And") };
    assert!(matches!(&parts[0], Pred::Or(arms) if arms.len() == 2));
    assert_eq!(parts[1], Pred::Not(Box::new(Pred::Is(FlagPred::Flagged))));
}

#[test]
fn exact_phrase_and_comparison_terms() {
    let pred = parse_query(r#"from=alerts@example.com subject:"Run succeeded" size>5M age<7d"#)
        .unwrap();
    let Pred::And(parts) = pred else { panic!("expected And") };
    assert_eq!(
        parts[0],
        Pred::FieldExact { field: "from".into(), value: "alerts@example.com".into() }
    );
    assert_eq!(
        parts[1],
        Pred::FieldPhrase { field: "subject".into(), value: "Run succeeded".into() }
    );
    assert_eq!(parts[2], Pred::Size(CmpOp::Gt, 5 * 1024 * 1024));
    assert_eq!(parts[3], Pred::Age(CmpOp::Lt, 7 * 86_400));
}

#[test]
fn tag_ops_bare_plus_minus() {
    let rule = parse_rule("in:Triage is:read -> tag -triage +done extra").unwrap();
    assert_eq!(
        rule.actions,
        vec![Action::Tag(vec![
            TagOp { add: false, name: "triage".into() },
            TagOp { add: true, name: "done".into() },
            TagOp { add: true, name: "extra".into() },
        ])]
    );
}

#[test]
fn multiple_actions_including_declared_noops() {
    let rule = parse_rule(
        r#"from=alerts@pagerduty.com -> move Ops/Pages, notify "page: ${subject}", sound alarm, mark read"#,
    )
    .unwrap();
    assert_eq!(rule.actions.len(), 4);
    assert!(matches!(rule.actions[0], Action::Move(_)));
    assert!(matches!(rule.actions[1], Action::Notify(Some(_))));
    assert_eq!(rule.actions[2], Action::Sound("alarm".into()));
    assert_eq!(rule.actions[3], Action::Mark(true));
}

#[test]
fn dock_mark_actions_take_optional_style_modifiers() {
    let rule = parse_rule("from:boss@corp.example is:unread -> dot, tag boss").unwrap();
    assert_eq!(rule.actions[0], Action::Dot(MarkStyle::default()));
    assert_eq!(rule.actions[1], Action::Tag(vec![TagOp { add: true, name: "boss".into() }]));

    // A bare `count` marks both surfaces.
    let rule = parse_rule("in:INBOX is:unread -> count").unwrap();
    assert_eq!(rule.actions, vec![Action::Count(CountStyle::default())]);

    // `count` takes the same style modifiers as `dot`, plus the surfaces it
    // marks; the style is the icon's, and naming `folder` keeps it off the
    // icon entirely.
    let rule = parse_rule("in:INBOX is:unread -> count green bottomright").unwrap();
    let Action::Count(style) = &rule.actions[0] else { panic!("expected a count action") };
    assert_eq!(style.style.color, (0x98, 0xc3, 0x79));
    assert_eq!(style.style.corner, Corner::BottomRight);
    assert!(style.icon && style.folder);

    let rule = parse_rule("is:unread -> count folder").unwrap();
    let Action::Count(style) = &rule.actions[0] else { panic!("expected a count action") };
    assert!(style.folder && !style.icon);

    // `folder:<path>` sends the number to one folder of the rule's naming,
    // quoted when the path has spaces in it.
    let rule = parse_rule("is:unread -> count folder:Saved/CI").unwrap();
    let Action::Count(style) = &rule.actions[0] else { panic!("expected a count action") };
    assert_eq!(style.path.as_deref(), Some("Saved/CI"));
    assert!(style.folder && !style.icon);

    let rule = parse_rule("is:unread -> count folder:\"Work/CI runs\" blue, tag ci").unwrap();
    let Action::Count(style) = &rule.actions[0] else { panic!("expected a count action") };
    assert_eq!(style.path.as_deref(), Some("Work/CI runs"));
    assert_eq!(style.style.color, (0x61, 0xaf, 0xef));
    assert_eq!(rule.actions.len(), 2, "the path stops at the comma");

    let error = parse_rule("x -> count folder:").expect_err("no path");
    assert!(format!("{error}").contains("missing a folder path"), "{error}");

    let rule = parse_rule("is:unread -> count icon blue").unwrap();
    let Action::Count(style) = &rule.actions[0] else { panic!("expected a count action") };
    assert!(style.icon && !style.folder);
    assert_eq!(style.style.color, (0x61, 0xaf, 0xef));

    // `dot` takes style modifiers in any order, a bare `#rrggbb` among them.
    let rule = parse_rule("tag:ci -> dot large #00ff00 bottomleft, tag seen").unwrap();
    let Action::Dot(style) = rule.actions[0] else { panic!("expected a dot action") };
    assert_eq!(style.color, (0x00, 0xff, 0x00));
    assert_eq!(style.corner, Corner::BottomLeft);
    assert_eq!(style.size, MarkSize::Large);
    assert_eq!(rule.actions.len(), 2, "modifiers stop at the comma");

    let error = parse_rule("x -> dot sideways").expect_err("not a modifier");
    assert!(format!("{error}").contains("unknown modifier"), "{error}");

    // `#` that does not read as a color still opens a comment.
    let rule = parse_rule("x -> dot blue # the boss, and no other rule").unwrap();
    let Action::Dot(style) = rule.actions[0] else { panic!("expected a dot action") };
    assert_eq!(style.color, (0x61, 0xaf, 0xef));
    assert_eq!(rule.actions.len(), 1, "the comment is not a second action");

    // A quoted color still works, and so does one at the end of the line.
    let quoted = parse_rule(r##"x -> dot "#00ff00""##).unwrap();
    let bare = parse_rule("x -> dot #00ff00").unwrap();
    assert_eq!(quoted.actions, bare.actions);
}

#[test]
fn bare_file_path_may_contain_spaces() {
    let rule = parse_rule("x -> file Some Folder/With Spaces, tag t").unwrap();
    let Action::File(template, _) = &rule.actions[0] else { panic!() };
    assert_eq!(template.parts, vec![TplPart::Lit("Some Folder/With Spaces".into())]);
}

#[test]
fn unknown_action_is_an_error() {
    let err = parse_rule("a -> flie X").unwrap_err();
    assert!(err.msg.contains("unknown action"), "got: {}", err.msg);
}

#[test]
fn comparison_on_non_scalar_field_is_an_error() {
    let err = parse_query("subject>5").unwrap_err();
    assert!(err.msg.contains("size/age/date"), "got: {}", err.msg);
}

#[test]
fn template_referencing_unknown_capture_is_an_error() {
    let err = parse_rule(r"subject:/(?<org>\w+)/ -> file ${repo}").unwrap_err();
    assert!(err.msg.contains("${repo}"), "got: {}", err.msg);
}

#[test]
fn unterminated_string_and_regex_are_errors() {
    assert!(parse_query(r#"subject:"unclosed"#).is_err());
    assert!(parse_query(r"subject:/unclosed").is_err());
}

#[test]
fn arrow_is_not_negation() {
    // `-` immediately followed by `>` is the action arrow, not a Not.
    let rule = parse_rule("a -> tag t").unwrap();
    assert_eq!(rule.pred, Pred::Word("a".into()));
}

#[test]
fn query_rejects_arrow_and_rule_requires_it() {
    assert!(parse_query("a -> tag t").is_err());
    assert!(parse_rule("a b c").is_err());
}

#[test]
fn rules_file_comments_blank_lines_dedupe_and_errors() {
    let ok = parse_rules_str(
        "# a comment\n\
         \n\
         from:x -> tag one\n\
         from:x -> tag one\n\
         from:y -> tag two  # trailing comment\n",
    )
    .unwrap();
    // Identical rules dedupe by content hash.
    assert_eq!(ok.rules.len(), 2);

    let err = parse_rules_str("from:x -> tag one\nbroken -> flie X\n").unwrap_err();
    assert!(err.contains("line 2"), "got: {err}");
}

#[test]
fn continuation_joins_lines() {
    let set = parse_rules_str("from:x \\\n  -> tag one\n").unwrap();
    assert_eq!(set.rules.len(), 1);
    assert_eq!(set.rules[0].actions, vec![Action::Tag(vec![TagOp { add: true, name: "one".into() }])]);
}

#[test]
fn rule_identity_is_content_hash() {
    let a = parse_rule("from:x -> tag one").unwrap();
    let b = parse_rule("  from:x -> tag one  ").unwrap();
    let c = parse_rule("from:y -> tag one").unwrap();
    assert_eq!(a.id, b.id, "whitespace-trimmed identical rules share identity");
    assert_ne!(a.id, c.id);
}

#[test]
fn named_list_definitions_and_references() {
    let set = parse_rules_str(
        "subjectlist CI = \"Run succeeded\", build*, /^\\[.*\\] (Run|Build) failed/\n\
         addresslist:VIP -> tag vip\n\
         subjectlist:CI -> tag ci\n",
    )
    .unwrap();
    assert_eq!(set.rules.len(), 2);
    // The address list is a file of its own, so the rules file names it
    // and defines nothing.
    assert!(set.lists.address.is_empty());
    let ci = &set.lists.subject["CI"];
    assert_eq!(
        ci.patterns,
        vec![
            ListPattern::Partial("Run succeeded".into()),
            ListPattern::Glob("build*".into()),
            ListPattern::Regex(r"^\[.*\] (Run|Build) failed".into()),
        ]
    );
    assert_eq!(set.rules[0].pred, Pred::AddressList("VIP".into()));
    assert_eq!(set.rules[1].pred, Pred::SubjectList("CI".into()));
}

#[test]
fn named_list_query_terms_parse() {
    assert_eq!(parse_query("addresslist:VIP").unwrap(), Pred::AddressList("VIP".into()));
    assert_eq!(parse_query("subjectlist:CI").unwrap(), Pred::SubjectList("CI".into()));
}

#[test]
fn undefined_subject_list_reference_is_an_error() {
    let err = parse_rules_str("subjectlist:NOPE -> tag t\n").unwrap_err();
    assert!(err.contains("subjectlist:NOPE") && err.contains("undefined"), "got: {err}");
}

/// An address list the reader has not written yet is a file that is not
/// there, not a mistake in the rules file: the rule parses and matches
/// nothing until the file exists.
#[test]
fn an_address_list_reference_needs_no_definition() {
    let set = parse_rules_str("addresslist:NOTYET -> tag t\n").unwrap();
    assert_eq!(set.rules[0].pred, Pred::AddressList("NOTYET".into()));
}

#[test]
fn an_old_address_list_definition_says_where_the_entries_go_now() {
    let err = parse_rules_str("addresslist VIP = boss@example.com\n").unwrap_err();
    assert!(err.contains("line 1") && err.contains("VIP") && err.contains("addresslists"),
        "got: {err}");
}

/// A rules file written by an older version keeps working: the definitions
/// are split out, and what is left parses.
#[test]
fn old_definitions_split_out_of_the_rules_text() {
    let (defs, rest) = split_address_list_defs(
        "# lists\n\
         addresslist VIP = boss@example.com, \\\n\
           *@family.example\n\
         subjectlist CI = build*\n\
         addresslist:VIP -> tag vip\n",
    );
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].0, "VIP");
    assert_eq!(
        defs[0].1,
        vec![
            ListPattern::Partial("boss@example.com".into()),
            ListPattern::Glob("*@family.example".into()),
        ]
    );
    assert!(!rest.contains("addresslist VIP"), "the definition is gone: {rest}");
    parse_rules_str(&rest).expect("what is left parses");
}

#[test]
fn duplicate_list_name_is_an_error() {
    let err = parse_rules_str(
        "subjectlist A = x\n\
         subjectlist A = y\n",
    )
    .unwrap_err();
    assert!(err.contains("line 2") && err.contains("duplicate subjectlist `A`"), "got: {err}");
}

#[test]
fn malformed_list_definitions_are_errors() {
    assert!(parse_rules_str("subjectlist S\n").is_err(), "missing `=`");
    assert!(parse_rules_str("subjectlist S =\n").is_err(), "missing entries");
    assert!(parse_rules_str("subjectlist S = /bad(/\n").is_err(), "invalid regex");
}

#[test]
fn template_escapes_unescape_in_file_paths() {
    let cond = r"list-id:/(?<owner>[^ ]+)/ ->";
    // `\/` is the regex habit for a plain separator; in a template it means
    // the same thing as writing `/`.
    let escaped = parse_rule(&format!(r#"{cond} file GH/${{owner}}\/x"#)).unwrap();
    let plain = parse_rule(&format!(r#"{cond} file GH/${{owner}}/x"#)).unwrap();
    let (Action::File(a, _), Action::File(b, _)) = (&escaped.actions[0], &plain.actions[0]) else {
        panic!("expected file actions")
    };
    assert_eq!(a, b);

    // `\\` is a literal backslash, `\,`/`\#` survive argument separators,
    // `\$` a literal dollar; unknown escapes keep the backslash (like
    // quoted strings).
    let rule = parse_rule(r#"list-id:/(?<owner>o)/ -> file A\\B\,C\#D\$E\F"#).unwrap();
    let Action::File(t, _) = &rule.actions[0] else { panic!("expected file action") };
    assert_eq!(t.parts, vec![TplPart::Lit(r"A\B,C#D$E\F".into())]);
}

#[test]
fn escaped_comma_is_part_of_the_path_not_a_separator() {
    let rule = parse_rule(r"list-id:/(?<owner>o)/ -> file Race\, Ads, tag race").unwrap();
    assert_eq!(rule.actions.len(), 2);
    let Action::File(t, _) = &rule.actions[0] else { panic!("expected file action") };
    assert_eq!(t.parts, vec![TplPart::Lit("Race, Ads".into())]);
    assert_eq!(rule.actions[1], Action::Tag(vec![TagOp { add: true, name: "race".into() }]));
}

#[test]
fn quoted_template_args_unescape_the_same_way() {
    // Quoted strings pass unknown escapes through verbatim, so `\/` reaches
    // the template lexer and unescapes there too.
    let rule = parse_rule(r#"list-id:/(?<owner>[^ ]+)/ -> file "GH\/${owner}""#).unwrap();
    let Action::File(t, _) = &rule.actions[0] else { panic!("expected file action") };
    assert_eq!(
        t.parts,
        vec![TplPart::Lit("GH/".into()), TplPart::Ref("owner".into())]
    );
}

#[test]
fn a_flag_action_takes_an_optional_number() {
    let rule = parse_rule("from:boss@example.com -> flag 4").unwrap();
    assert_eq!(rule.actions, vec![Action::Flag(Some(4))]);
    // Bare `flag` is the plain flag; `unflag` carries no number at all.
    assert_eq!(
        parse_rule("from:a@example.com -> flag").unwrap().actions,
        vec![Action::Flag(Some(0))]
    );
    assert_eq!(
        parse_rule("from:a@example.com -> unflag").unwrap().actions,
        vec![Action::Flag(None)]
    );
    // The number does not swallow the action after it.
    assert_eq!(
        parse_rule("from:a@example.com -> flag, mark read").unwrap().actions,
        vec![Action::Flag(Some(0)), Action::Mark(true)]
    );
    assert_eq!(
        parse_rule("from:a@example.com -> flag 2, mark read").unwrap().actions,
        vec![Action::Flag(Some(2)), Action::Mark(true)]
    );
}

#[test]
fn a_flag_no_config_names_is_refused_rather_than_read_as_something_else() {
    let error = parse_rule("from:a@example.com -> flag mauve").unwrap_err().msg;
    assert!(error.contains("mauve"), "unhelpful error: {error}");
    assert!(parse_query("flag:mauve").is_err());
    assert!(parse_query("flag:12").is_err());
}

#[test]
fn a_numbered_flag_term_takes_a_digit_or_a_name() {
    assert_eq!(parse_query("flag:4").unwrap(), Pred::FlagColor(4));
    // The digit is a flag's name until config gives it another one.
    assert_eq!(parse_query("flag:4").unwrap(), parse_query("flag:4").unwrap());
    // `flag:0` is the flag with no number.
    assert_eq!(parse_query("flag:0").unwrap(), Pred::FlagColor(0));
}

/// `move` hands the message to the server, so its target has to be a folder
/// an account has. The check runs when the file is saved, on the line that
/// names it.
mod move_targets {
    use inboxctl::rules::rules_engine::parse::{parse_rules_str, parse_rules_str_checked, KnownFolders};

    fn accounts_with(folders: &[&str]) -> KnownFolders {
        KnownFolders::from_paths(folders.iter().map(|path| path.to_string()))
    }

    #[test]
    fn a_target_no_account_has_is_a_file_error_naming_its_line() {
        let known = accounts_with(&["INBOX", "GitHub", "Trash"]);
        let errors = parse_rules_str_checked(
            "from:ci@example.com -> tag ci\nfrom:github.com -> move Github\n",
            &known,
        )
        .expect_err("a folder no account has is an error");
        assert!(errors.starts_with("line 2:"), "{errors}");
        assert!(errors.contains("`move Github`"), "{errors}");
        // The way a target is usually wrong.
        assert!(errors.contains("`GitHub` differs only in case"), "{errors}");
    }

    #[test]
    fn a_target_that_matches_a_mailbox_parses() {
        let known = accounts_with(&["INBOX", "GitHub"]);
        let rules = parse_rules_str_checked("from:github.com -> move GitHub\n", &known).unwrap();
        assert_eq!(rules.rules.len(), 1);
    }

    #[test]
    fn a_templated_target_is_not_a_path_yet_and_goes_unchecked() {
        let known = accounts_with(&["INBOX", "GitHub"]);
        parse_rules_str_checked(
            "from:github.com subject:/^\\[(?<org>[^\\]]+)\\]/ -> move GitHub/${org}\n",
            &known,
        )
        .expect("a target only a message can expand cannot be checked here");
    }

    #[test]
    fn file_invents_its_folders_and_is_never_checked() {
        let known = accounts_with(&["INBOX"]);
        parse_rules_str_checked("from:github.com -> file GitHub\n", &known).unwrap();
    }

    #[test]
    fn knowing_no_folders_checks_nothing() {
        // A parse with no store behind it, and a first run that has not
        // listed any mailbox yet, both take every target as written.
        parse_rules_str("from:github.com -> move Github\n").unwrap();
        parse_rules_str_checked("from:github.com -> move Github\n", &accounts_with(&[])).unwrap();
    }
}

/// The `file` action's path and what `sort`/`limit` said about it.
fn file_action(text: &str) -> (String, FileModifiers) {
    let rule = parse_rule(text).expect("rule should parse");
    let Action::File(template, order) = &rule.actions[0] else { panic!("expected file action") };
    let path = template
        .parts
        .iter()
        .map(|part| match part {
            TplPart::Lit(text) => text.clone(),
            TplPart::Ref(name) => format!("${{{name}}}"),
        })
        .collect();
    (path, *order)
}

fn sorted(key: SortKey, reverse: bool) -> Option<FolderSort> {
    Some(FolderSort { key, reverse })
}

#[test]
fn file_takes_a_sort_and_a_limit_after_its_path() {
    let (path, order) =
        file_action("from:/@(?<org>.+)/ -> file GH/${org} sort count limit 5");

    assert_eq!(path, "GH/${org}");
    assert_eq!(order, FileModifiers { sort: sorted(SortKey::Count, false), limit: Some(5), ..FileModifiers::default() });
}

#[test]
fn the_two_modifiers_may_come_in_either_order() {
    let (_, one) = file_action("from:/@(?<org>.+)/ -> file GH/${org} sort -date limit 2");
    let (_, other) = file_action("from:/@(?<org>.+)/ -> file GH/${org} limit 2 sort -date");

    assert_eq!(one, other);
    assert_eq!(one, FileModifiers { sort: sorted(SortKey::Date, true), limit: Some(2), ..FileModifiers::default() });
}

#[test]
fn either_modifier_stands_on_its_own() {
    let (_, sort_only) = file_action("from:/@(?<org>.+)/ -> file GH/${org} sort count");
    let (_, limit_only) = file_action("from:/@(?<org>.+)/ -> file GH/${org} limit 3");

    assert_eq!(sort_only, FileModifiers { sort: sorted(SortKey::Count, false), limit: None, ..FileModifiers::default() });
    assert_eq!(limit_only, FileModifiers { sort: None, limit: Some(3), ..FileModifiers::default() });
}

/// The modifiers are cut off the end of the path, so what is left is the
/// path exactly as it was written — spaces and all.
#[test]
fn a_path_of_several_words_survives_the_modifiers() {
    let (path, order) = file_action("from:a@b.c -> file Old Mail/Big Ones limit 4");

    assert_eq!(path, "Old Mail/Big Ones");
    assert_eq!(order.limit, Some(4));
}

#[test]
fn a_path_that_reads_like_a_modifier_is_written_in_quotes() {
    let (bare, order) = file_action("from:a@b.c -> file Reports sort count");
    assert_eq!(bare, "Reports");
    assert_eq!(order.sort, sorted(SortKey::Count, false));

    let (quoted, order) = file_action("from:a@b.c -> file \"Reports sort count\"");
    assert_eq!(quoted, "Reports sort count");
    assert_eq!(order, FileModifiers::default());
}

#[test]
fn a_quoted_path_takes_its_modifiers_after_the_quote() {
    let (path, order) = file_action("from:a@b.c -> file \"Old Mail\" sort -name limit 9");

    assert_eq!(path, "Old Mail");
    assert_eq!(order, FileModifiers { sort: sorted(SortKey::Name, true), limit: Some(9), ..FileModifiers::default() });
}

#[test]
fn the_modifiers_end_where_the_next_action_begins() {
    let rule =
        parse_rule("from:a@b.c -> file Alerts sort count limit 2, tag noisy").expect("parses");

    assert_eq!(rule.actions.len(), 2);
    assert_eq!(rule.actions[1], Action::Tag(vec![TagOp { add: true, name: "noisy".into() }]));
}

#[test]
fn file_takes_a_color_and_a_background_beside_its_order() {
    let (path, modifiers) = file_action(
        "from:/@(?<org>.+)/ -> file GH/${org} color red background #102030 sort count",
    );

    assert_eq!(path, "GH/${org}");
    assert_eq!(modifiers.sort, sorted(SortKey::Count, false));
    assert_eq!(modifiers.color, Some(inboxctl::color::parse_color("red").unwrap()));
    assert_eq!(modifiers.background, Some((0x10, 0x20, 0x30)));
}

/// A `#` opens a comment everywhere else in the line; after a `file`
/// path, one that reads as `#rrggbb` is a color and the action goes on.
#[test]
fn a_hex_color_after_the_path_is_not_a_comment() {
    let rule = parse_rule("from:a@b.c -> file Alerts color #ff0000, tag noisy").expect("parses");
    let Action::File(_, modifiers) = &rule.actions[0] else { panic!("expected file action") };
    assert_eq!(modifiers.color, Some((0xff, 0x00, 0x00)));
    assert_eq!(rule.actions.len(), 2);

    let (path, modifiers) = file_action("from:a@b.c -> file \"Old Mail\" background #00ff00");
    assert_eq!(path, "Old Mail");
    assert_eq!(modifiers.background, Some((0x00, 0xff, 0x00)));

    let (path, modifiers) = file_action("from:a@b.c -> file Alerts color blue # a note");
    assert_eq!(path, "Alerts");
    assert_eq!(modifiers.color, Some(inboxctl::color::parse_color("blue").unwrap()));
}

#[test]
fn a_color_that_is_not_one_is_an_error_rather_than_a_folder_name() {
    let error = parse_rule("from:a@b.c -> file Alerts color mauve").unwrap_err();
    assert!(error.msg.contains("mauve"), "{}", error.msg);

    let error = parse_rule("from:a@b.c -> file \"Alerts\" background").unwrap_err();
    assert!(error.msg.contains("background"), "{}", error.msg);

    let error = parse_rule("from:a@b.c -> file Alerts color red color blue").unwrap_err();
    assert!(error.msg.contains("one `color`"), "{}", error.msg);
}

/// Several `file` actions may color one folder: each half is the last
/// rule's word on it, so a rule further down can change the background
/// and leave the color where an earlier rule put it.
#[test]
fn the_last_rule_naming_a_folder_wins_each_color_on_its_own() {
    let rules = parse_rules_str(
        "from:a@b.c -> file Alerts color red background blue\n\
         from:c@d.e -> file Alerts background green\n\
         from:/@(?<org>.+)/ -> file GH/${org} color yellow\n\
         from:f@g.h -> file Alerts sort count\n",
    )
    .expect("parses");
    let color = |name: &str| Some(inboxctl::color::parse_color(name).unwrap());

    let paintings = folder_paintings(&rules);
    assert_eq!(paintings.len(), 3, "the bare sort is not a painting");
    assert_eq!(
        folder_paint(&paintings, "Alerts"),
        FolderPaint { text: color("red"), background: color("green") }
    );
    assert_eq!(
        folder_paint(&paintings, "GH/acme"),
        FolderPaint { text: color("yellow"), background: None }
    );
    assert_eq!(folder_paint(&paintings, "GH"), FolderPaint::default());
    assert_eq!(folder_paint(&paintings, "Other"), FolderPaint::default());
}

#[test]
fn a_misspelled_sort_key_is_an_error_rather_than_a_folder_name() {
    let error = parse_rule("from:a@b.c -> file Alerts sort newest").unwrap_err();
    assert!(error.msg.contains("newest"), "{}", error.msg);

    let error = parse_rule("from:a@b.c -> file Alerts limit none").unwrap_err();
    assert!(error.msg.contains("limit"), "{}", error.msg);

    let error = parse_rule("from:a@b.c -> file Alerts limit 0").unwrap_err();
    assert!(error.msg.contains("limit"), "{}", error.msg);
}

#[test]
fn a_bare_file_asks_for_no_order_at_all() {
    let (path, order) = file_action("from:a@b.c -> file Alerts");

    assert_eq!(path, "Alerts");
    assert_eq!(order, FileModifiers::default());
}

#[test]
fn a_comma_joins_conditions_the_way_and_does() {
    let comma = parse_query("in:GitHub, s:\"Run failed\"").expect("comma query");
    let word = parse_query("in:GitHub and s:\"Run failed\"").expect("and query");
    assert_eq!(comma, word);
    let error = parse_query("in:GitHub,").expect_err("nothing after the comma");
    assert!(error.msg.contains("expected a condition after `,`"), "{error:?}");
}

/// `priority` is written among the actions, sets the rule's priority and
/// is not itself an action.
#[test]
fn priority_is_read_beside_the_actions() {
    let rule = parse_rule(r#"subject:"QA Gate" -> mark read, priority 10, move Trash"#).unwrap();
    assert_eq!(rule.priority, 10);
    assert_eq!(rule.actions.len(), 2, "{:?}", rule.actions);
    assert_eq!(parse_rule("from:a -> priority -3, tag x").unwrap().priority, -3);
    assert_eq!(parse_rule("from:a -> tag x").unwrap().priority, 0);

    assert!(parse_rule("from:a -> tag x, priority high").is_err());
    assert!(parse_rule("from:a -> tag x, priority").is_err());
    assert!(parse_rule("from:a -> priority 1, tag x, priority 2").is_err());
    assert!(parse_rule("from:a -> priority 5").is_err(), "a rule needs an action");
}
