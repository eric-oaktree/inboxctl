//! Equivalence tests for the streaming query engine: for a battery of
//! queries over a fixture store, the SQL/FTS-planned engine must return
//! exactly the rows the whole-corpus evaluator would.

use std::collections::BTreeSet;

use inboxctl::content::email::MessageFlags;
use inboxctl::rules::query;
use inboxctl::rules::rules_engine::eval::MessageFacts;
use inboxctl::rules::rules_engine::parse::parse_query;
use inboxctl::rules::rules_engine::eval::Outcome;
use inboxctl::rules::rules_engine::Lists;
use inboxctl::store::{EmailStore, NewAttachment, NewMessage};

const NOW: i64 = 1_770_000_000;

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-query-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

/// A fixture message with everything overridable.
struct Msg {
    account: String,
    folder: &'static str,
    uid: u32,
    date: i64,
    from_name: Option<&'static str>,
    from_addr: &'static str,
    to: &'static str,
    cc: &'static str,
    subject: &'static str,
    body: &'static str,
    seen: bool,
    flagged: bool,
    flag_color: u8,
    answered: bool,
    draft: bool,
    size: u64,
    attachments: Vec<(&'static str, &'static [u8])>,
    message_id: Option<&'static str>,
    in_reply_to: Option<&'static str>,
    headers: Vec<(&'static str, &'static str)>,
}

impl Default for Msg {
    fn default() -> Self {
        Msg {
            account: "1".to_string(),
            folder: "INBOX",
            uid: 0,
            date: 1_700_000_000,
            from_name: None,
            from_addr: "someone@example.com",
            to: "",
            cc: "",
            subject: "",
            body: "",
            seen: false,
            flagged: false,
            flag_color: 0,
            answered: false,
            draft: false,
            size: 1_000,
            attachments: Vec::new(),
            message_id: None,
            in_reply_to: None,
            headers: Vec::new(),
        }
    }
}

fn upsert(store: &mut EmailStore, msgs: &[Msg]) {
    let parsed: Vec<NewMessage> = msgs
        .iter()
        .map(|m| NewMessage {
            account: m.account.clone(),
            imap_folder: m.folder.to_string(),
            uidvalidity: 1,
            imap_uid: m.uid,
            rfc_message_id: m.message_id.map(str::to_string),
            date: m.date,
            from_name: m.from_name.map(str::to_string),
            from_addr: m.from_addr.to_string(),
            to_addrs: m.to.to_string(),
            cc_addrs: m.cc.to_string(),
            subject: m.subject.to_string(),
            in_reply_to: m.in_reply_to.map(str::to_string),
            flags: MessageFlags {
                seen: m.seen,
                flagged: m.flagged,
                answered: m.answered,
                draft: m.draft,
                deleted: false,
                color: m.flag_color,
            },
            size_bytes: m.size,
            headers: m
                .headers
                .iter()
                .map(|(name, value)| (name.to_string(), name.to_string(), value.to_string()))
                .chain([
                    (
                        "message-id".to_string(),
                        "Message-Id".to_string(),
                        m.message_id.unwrap_or("<none>").to_string(),
                    ),
                ])
                .chain(m.in_reply_to.into_iter().map(|v| {
                    ("in-reply-to".to_string(), "In-Reply-To".to_string(), v.to_string())
                }))
                .collect(),
            body: format!("{}\r\n", m.body).into_bytes(),
            body_text: m.body.to_string(),
            attachments: m
                .attachments
                .iter()
                .map(|(mime, content)| NewAttachment {
                    mime_type: mime.to_string(),
                    file_name: Some("file.bin".to_string()),
                    content_id: None,
                    size_bytes: content.len() as u64,
                })
                .collect(),
        })
        .collect();
    store.upsert_messages(&parsed).expect("upsert fixture");
}

/// The reference implementation: whole-corpus evaluation, exactly what the
/// GUI search did before the streaming engine.
fn corpus_answer(store: &EmailStore, q: &str, limit: u32, now: i64) -> Vec<i64> {
    let mut corpus: Vec<(i64, MessageFacts)> = store.load_facts_with_state().unwrap();
    corpus.sort_by_key(|(_, facts)| std::cmp::Reverse(facts.date));
    let trimmed = q.trim();
    if trimmed.is_empty() {
        return corpus.iter().take(limit as usize).map(|(id, _)| *id).collect();
    }
    let pred = match parse_query(trimmed) {
        Ok(pred) => pred,
        Err(_) => return Vec::new(),
    };
    let lists = Lists::default();
    let compiled = inboxctl::rules::rules_engine::eval::CompiledPred::compile(&pred, &lists);
    let matched: std::collections::HashSet<i64> =
        compiled.matches_corpus(&corpus, now).into_iter().collect();
    corpus
        .iter()
        .filter(|(id, _)| matched.contains(id))
        .take(limit as usize)
        .map(|(id, _)| *id)
        .collect()
}

fn engine_answer(store: &EmailStore, q: &str, limit: u32) -> Vec<i64> {
    query::run_query(store, q, limit, NOW)
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect()
}

fn fixture(name: &str) -> EmailStore {
    let mut store = temp_store(name);
    store
        .replace_imap_folders("1",
            &[
                "INBOX".into(),
                "Archive/2024".into(),
                "Archive/2025".into(),
                "Sent Items".into(),
                "Faktury/Do Zaplacenia".into(),
            ],
            &[],
            &[],
        )
        .unwrap();
    store
        .replace_imap_folders("2", &["INBOX".into(), "Github".into()], &[], &[])
        .unwrap();

    // Dates are globally unique so newest-first order (and therefore any
    // limit cut) is deterministic.
    let msgs = [
        // Segments vs tokens: hyphens, underscores, case, diacritics.
        Msg {
            uid: 1,
            date: 1_760_100_100,
            from_name: Some("Alice Example"),
            from_addr: "alice@example.com",
            subject: "ZUS Zuschlag arrived",
            body: "Please pay the Zuschlag invoice soon. zus note.",
            ..Default::default()
        },
        Msg {
            uid: 2,
            date: 1_760_100_200,
            from_name: Some("Bob"),
            from_addr: "bob@sample.org",
            to: "alice@example.com, carol@sample.org",
            subject: "foo-bar and foo_bar and FooBar",
            body: "segments: foo-bar foo_bar FooBar foo bar",
            ..Default::default()
        },
        Msg {
            uid: 3,
            date: 1_760_100_300,
            from_addr: "noreply@github.com",
            subject: "[keyframe/app] Run succeeded",
            body: "CI passed with warnings",
            seen: true,
            ..Default::default()
        },
        Msg {
            account: "2".to_string(),
            folder: "Github",
            uid: 4,
            date: 1_760_100_400,
            from_addr: "notifications@github.com",
            subject: "github github github",
            body: "watch out for github mentions",
            ..Default::default()
        },
        Msg {
            uid: 5,
            date: 1_760_100_500,
            from_name: Some("Zażółć Gęślą"),
            from_addr: "unicode@zażółć.pl",
            subject: "Zażółć gęślą jaźń",
            body: "unicode body zażółć",
            ..Default::default()
        },
        Msg {
            uid: 6,
            date: 1_760_100_600,
            from_addr: "mixed@example.com",
            subject: "e-mail addresses",
            body: "contact jane@mac.com or e-mail us",
            ..Default::default()
        },
        Msg {
            uid: 7,
            date: 1_760_100_700,
            from_addr: "shop@shop.example",
            subject: "Your order has shipped",
            body: "order 12345 shipped today",
            size: 250_000,
            attachments: vec![("application/pdf", b"%PDF-1.4 fake")],
            ..Default::default()
        },
        Msg {
            uid: 8,
            date: 1_760_100_800,
            from_addr: "shop@shop.example",
            subject: "Re: Your order has shipped",
            body: "reply: order 12345 is on the way",
            seen: true,
            answered: true,
            message_id: Some("<reply-8@shop.example>"),
            in_reply_to: Some("<order-7@shop.example>"),
            ..Default::default()
        },
        Msg {
            uid: 9,
            date: 1_760_100_900,
            folder: "Archive/2024",
            from_addr: "old@archive.example",
            subject: "archived 2024 invoice",
            body: "old invoice from 2024",
            seen: true,
            size: 5_000_000,
            ..Default::default()
        },
        Msg {
            uid: 10,
            date: 1_760_101_000,
            folder: "Archive/2025",
            from_addr: "old@archive.example",
            subject: "archived 2025 invoice",
            body: "newer archived invoice",
            ..Default::default()
        },
        Msg {
            uid: 11,
            date: 1_760_101_100,
            folder: "Sent Items",
            from_addr: "me@example.com",
            to: "alice@example.com",
            subject: "I sent this",
            body: "outgoing mail",
            seen: true,
            draft: true,
            ..Default::default()
        },
        Msg {
            uid: 12,
            date: 1_760_101_200,
            from_addr: "meta@ads.example",
            subject: "Meta ads receipt",
            body: "your meta ads receipt for ads",
            flagged: true,
            ..Default::default()
        },
        Msg {
            uid: 112,
            date: 1_760_101_250,
            from_addr: "billing@ovh.example",
            subject: "Numbered flag four",
            body: "a message wearing the fourth flag",
            flagged: true,
            flag_color: 4,
            ..Default::default()
        },
        Msg {
            uid: 113,
            date: 1_760_101_260,
            from_addr: "billing@ovh.example",
            subject: "Numbered flag nine",
            body: "a message wearing the ninth flag",
            flagged: true,
            flag_color: 9,
            ..Default::default()
        },
        Msg {
            uid: 13,
            date: 1_760_101_300,
            from_addr: "news@nintendo.example",
            subject: "Nintendo news",
            body: "nintendo direct announced",
            headers: vec![("list-id", "nintendo-news")],
            ..Default::default()
        },
        Msg {
            uid: 14,
            date: 1_760_101_400,
            from_addr: "news@segap.example",
            subject: "SeGap update",
            body: "gap in coverage",
            ..Default::default()
        },
        Msg {
            uid: 15,
            date: 1_760_101_500,
            folder: "Faktury/Do Zaplacenia",
            from_addr: "faktura@firma.pl",
            subject: "Faktura 2025/08/15",
            body: "do zaplacenia 100 PLN",
            size: 2_000,
            ..Default::default()
        },
        Msg {
            account: "2".to_string(),
            folder: "INBOX",
            uid: 16,
            date: 1_760_101_600,
            from_addr: "other-account@example.org",
            subject: "second account invoice",
            body: "from account two",
            ..Default::default()
        },
        Msg {
            uid: 17,
            date: 1_760_101_700,
            from_addr: "carol@sample.org",
            cc: "alice@example.com",
            subject: "carol writes",
            body: "cc'd alice",
            seen: true,
            ..Default::default()
        },
        Msg {
            uid: 18,
            date: 1_760_101_800,
            from_addr: "done@thread.example",
            subject: "task finished",
            body: "all work complete",
            message_id: Some("<done-18@thread.example>"),
            ..Default::default()
        },
        Msg {
            uid: 19,
            date: 1_760_101_900,
            from_addr: "followup@thread.example",
            subject: "Re: task finished",
            body: "follow up on completion",
            message_id: Some("<done-19@thread.example>"),
            in_reply_to: Some("<done-18@thread.example>"),
            attachments: vec![("image/png", b"\x89PNG fake")],
            ..Default::default()
        },
        Msg {
            uid: 20,
            date: 1_760_102_000,
            from_addr: "weird@chars.example",
            subject: "subject with \"quotes\" inside",
            body: "quotes and *stars* and ?question? marks. Merged #42 into main",
            ..Default::default()
        },
    ];
    upsert(&mut store, &msgs);
    store.rebuild_threads().unwrap();

    // Derived state: tags and placements via classification outcomes.
    let outcomes = [
        (
            1i64,
            Outcome {
                placements: BTreeSet::from(["Work/Clients".to_string()]),
                tags: BTreeSet::from(["work".to_string()]),
                ..Default::default()
            },
        ),
        (
            3,
            Outcome {
                placements: BTreeSet::from(["keyframe/app/Run Succeeded".to_string()]),
                tags: BTreeSet::from(["ci".to_string(), "nintendo/sub".to_string()]),
                ..Default::default()
            },
        ),
        (
            13,
            Outcome {
                tags: BTreeSet::from(["done".to_string()]),
                ..Default::default()
            },
        ),
        (
            7,
            Outcome {
                tags: BTreeSet::from(["nintendo".to_string()]),
                ..Default::default()
            },
        ),
    ];
    store.apply_outcomes(&outcomes).unwrap();
    store
}

fn check(name: &str, query_text: &str) {
    let store = fixture(name);
    check_on(&store, query_text, 50);
    check_on(&store, query_text, 3);
    // One row: a match found only in a body sits below the first FTS pass.
    check_on(&store, query_text, 1);
}

fn check_on(store: &EmailStore, query_text: &str, limit: u32) {
    let expected = corpus_answer(store, query_text, limit, NOW);
    let actual = engine_answer(store, query_text, limit);
    assert_eq!(
        actual, expected,
        "query {query_text:?} (limit {limit}): engine {actual:?} != corpus {expected:?}"
    );
}

#[test]
fn words_and_phrases() {
    let test_name = "words_and_phrases";
    for q in [
        "zus",
        "ZUS",
        "zuschlag",
        "github",
        "e-mail",
        "e mail",
        "\"e mail\"",
        "xlii",
        "mac.com",
        "\"meta ads\"",
        "meta ads",
        "foo",
        "bar",
        "foobar",
        "FooBar",
        "foo-bar",
        "foo_bar",
        "zażółć",
    ] {
        check(test_name, q);
    }
}

#[test]
fn field_terms() {
    let test_name = "field_terms";
    for q in [
        "from:alice",
        "from:alice@example.com",
        "from:example.com",
        "from:*example*",
        "subject:invoice",
        "subject:order",
        "subject:\"has shipped\"",
        "subject=Re: task finished",
        "subject:/^Re:/",
        "subject:~/literal-not-regex/",
        "body:invoice",
        "body:zuschlag",
        "body:~/(paid|pay)/",
        "to:alice",
        "to:bob",
        "cc:alice",
        "list-id:nintendo-news",
        "thread:finished",
    ] {
        check(test_name, q);
    }
}

#[test]
fn structural_terms() {
    let test_name = "structural_terms";
    for q in [
        "is:unread",
        "is:read",
        "is:flagged",
        "flag:0",
        "flag:4",
        "flag:9",
        "flag:2",
        "flag:4 or flag:9",
        "is:flagged -flag:4",
        "flag:4 flag:9",
        "flag:4 -is:flagged",
        "is:answered",
        "is:draft",
        "has:attachment",
        "size>100k",
        "size<10k",
        "size>=2000",
        "age>100d",
        "age<10w",
        "date>2026-01-01",
        "date<2026-01-01",
        "date>2020-01-01 date<2027-01-01",
        "account:1",
        "account:2",
        "account:01",
        "tag:work",
        "tag:done",
        "tag:nintendo",
        "tag:nintendo/sub",
        "in:INBOX",
        "in:Archive/2024",
        "in:Work/Clients",
        "in:Nonexistent",
        "folder:INBOX",
    ] {
        check(test_name, q);
    }
}

#[test]
fn combinations() {
    let test_name = "combinations";
    for q in [
        "github is:unread",
        "from:example.com has:attachment",
        "account:1 in:INBOX invoice",
        "subject:report size>1k",
        "invoice account:2",
        "to:bob github",
        "subject:~/^Re:/ from:example.com",
        "is:unread is:flagged",
        "tag:nintendo has:attachment",
        "in:INBOX is:unread from:example.com",
        "age>1d age<1000d",
    ] {
        check(test_name, q);
    }
}

#[test]
fn boolean_and_negation() {
    let test_name = "boolean_and_negation";
    for q in [
        "from:alice or from:bob",
        "not is:read",
        "-is:read",
        "github and not is:read",
        "(from:alice or from:bob) and github",
        "tag:work or tag:done",
        "not (is:read or is:flagged)",
        "in:INBOX not tag:work",
        "from:example.com or in:Archive/2024",
        "from:alice@example.com or folder:Work/Clients",
        "in:INBOX or tag:work",
        "in:Nonexistent or from:alice",
        "subject:\"has shipped\" or in:Archive/2024 or tag:done",
        "(from:example.com or in:INBOX) is:unread",
        "(from:alice or in:Work/Clients) and (tag:work or github)",
        "list-id:nintendo-news or in:Archive/2024",
        "thread:finished or in:INBOX",
        "from:alice or is:unread",
        "from:alice or not in:INBOX",
    ] {
        check(test_name, q);
    }
}

#[test]
fn thread_scopes() {
    let test_name = "thread_scopes";
    for q in [
        "thread:has:attachment",
        "thread:tag:done",
        "thread:is:read",
        "thread:body:invoice",
        "thread:body:zuschlag",
        "thread:body:~/(paid|pay)/",
        "thread:subject:\"has shipped\"",
        "thread:from:*example*",
        "thread:body:invoice is:unread",
        "thread:body:invoice or is:flagged",
        "not thread:body:invoice",
        "thread:body:invoice thread:tag:done",
        "thread:body:invoice -thread:is:read",
    ] {
        check(test_name, q);
    }
}

#[test]
fn header_terms() {
    let test_name = "header_terms";
    for q in [
        "message-id:done-18@thread.example",
        "message-id:\"<done-19@thread.example>\"",
        "message-id=<done-18@thread.example>",
        "message-id:/done-1[89]/",
        "message-id:*thread.example*",
        "message-id:no-such-message",
        "message-id:done-18@thread.example or subject:invoice",
        "-message-id:done-18@thread.example",
        "message-id:*thread.example* is:unread",
        "message-id:*thread.example* has:attachment",
        "in:INBOX message-id:done-19@thread.example",
        "finished message-id:*thread.example*",
        "list-id:nintendo-news message-id:*nintendo*",
        "list-id:nintendo-news message-id:done-18@thread.example",
        "thread:message-id:done-18@thread.example",
        "in-reply-to:done-18@thread.example",
    ] {
        check(test_name, q);
    }
}

#[test]
fn header_names_match_in_any_case() {
    let store = fixture("header_names_match_in_any_case");
    let subjects = |q: &str| -> Vec<String> {
        query::run_query(&store, q, 50, NOW).unwrap().into_iter().map(|row| row.subject).collect()
    };
    assert_eq!(subjects("Message-ID:done-18@thread.example"), ["task finished"]);
    assert_eq!(subjects("LIST-ID:nintendo-news"), ["Nintendo news"]);
    assert_eq!(subjects("From:carol"), subjects("from:carol"));
    // `header:` names no header: the field is the header's own name.
    assert!(subjects("header:Message-ID:done-18@thread.example").is_empty());
}

/// A `thread:` scope is answered from a table of matching threads built
/// before the stream, so the streamed rows never load what the inner term
/// reads: `thread:body:x` must not pull every body in the store.
#[test]
fn a_thread_scope_leaves_the_streamed_rows_bare() {
    let query::Plan::Hybrid { needs, .. } = query::plan_of("thread:body:invoice").unwrap() else {
        panic!("a thread scope is verified per row");
    };
    assert!(needs.threads);
    assert!(!needs.body);
    assert!(!needs.headers);

    let query::Plan::Hybrid { needs, .. } =
        query::plan_of("thread:list-id:x body:~/paid/").unwrap()
    else {
        panic!("a regex is verified per row");
    };
    assert!(needs.body, "the term outside the scope still reads the body");
    assert!(!needs.headers);
}

/// `thread_id:` answers one conversation: the planner's slot returns what
/// the whole-corpus evaluator does, and both return every message the
/// store threaded together, whatever their subjects say.
#[test]
fn a_thread_id_answers_its_whole_conversation() {
    let store = fixture("thread_ids");
    let rows = store.list_recent(200).unwrap();
    let wanted = rows
        .iter()
        .map(|row| row.thread_id)
        .find(|thread| rows.iter().filter(|row| row.thread_id == *thread).count() > 1)
        .expect("the fixture threads a reply onto a message");
    let mut expected: Vec<i64> =
        rows.iter().filter(|row| row.thread_id == wanted).map(|row| row.id).collect();
    expected.sort_unstable();

    let query = format!("thread_id:{wanted}");
    check_on(&store, &query, 50);
    let mut answered = engine_answer(&store, &query, 50);
    answered.sort_unstable();
    assert_eq!(answered, expected, "query {query:?}");
}

/// `id:` answers exactly one message, however it is combined: alone, with a
/// term the row also has to pass, negated, or repeated. The planner's ids
/// slot and the whole-corpus evaluator agree on each.
#[test]
fn an_id_answers_that_one_message() {
    let store = fixture("message_ids");
    let rows = store.list_recent(200).unwrap();
    assert!(rows.len() > 2, "the fixture needs several messages");
    let picked = &rows[1];

    let alone = format!("id:{}", picked.id);
    check_on(&store, &alone, 50);
    assert_eq!(engine_answer(&store, &alone, 50), vec![picked.id]);

    let narrowed = format!("id:{} from:{}", picked.id, picked.from_addr);
    check_on(&store, &narrowed, 50);
    assert_eq!(engine_answer(&store, &narrowed, 50), vec![picked.id]);

    let same_twice = format!("id:{0} id:{0}", picked.id);
    check_on(&store, &same_twice, 50);
    assert_eq!(engine_answer(&store, &same_twice, 50), vec![picked.id]);

    let negated = format!("-id:{}", picked.id);
    check_on(&store, &negated, 50);
    let rest = engine_answer(&store, &negated, 50);
    assert_eq!(rest.len(), rows.len() - 1);
    assert!(!rest.contains(&picked.id));

    let either = format!("id:{} or id:{}", rows[0].id, rows[2].id);
    check_on(&store, &either, 50);
    assert_eq!(engine_answer(&store, &either, 50), vec![rows[0].id, rows[2].id]);

    let unknown = format!("id:{}", rows.iter().map(|row| row.id).max().unwrap() + 1000);
    check_on(&store, &unknown, 50);
    assert!(engine_answer(&store, &unknown, 50).is_empty());
}

/// `date:today` answers the local day holding the run's `now`, the same way
/// in SQL and in the evaluator, whatever the zone the test runs in.
#[test]
fn date_today_answers_the_day_of_now() {
    let store = fixture("date_today");
    let rows = store.list_recent(200).unwrap();
    let picked = &rows[rows.len() / 2];
    let answer = |q: &str, now: i64| -> Vec<i64> {
        let engine: Vec<i64> =
            query::run_query(&store, q, 50, now).unwrap().into_iter().map(|row| row.id).collect();
        assert_eq!(engine, corpus_answer(&store, q, 50, now), "query {q:?} at {now}");
        engine
    };

    for q in ["date:today", "-date:today", "date:today is:unread", "date:today or tag:work"] {
        for now in [NOW, picked.date, picked.date + 12 * 3600, picked.date - 12 * 3600] {
            answer(q, now);
        }
    }
    assert!(answer("date:today", picked.date).contains(&picked.id));
    let two_days_on = rows.iter().map(|row| row.date).max().unwrap() + 2 * 86_400;
    assert!(answer("date:today", two_days_on).is_empty());
    assert_eq!(answer("-date:today", two_days_on).len(), rows.len());
    assert!(answer("date:today date<2000-01-01", picked.date).is_empty());
}

/// Two conversations at once is no conversation, the way two accounts is.
#[test]
fn contradictory_queries_match_nothing() {

    let test_name = "contradictory";
    for q in [
        "is:read is:unread",
        "account:1 account:2",
        "size>10M size<1k",
        "date>2027-01-01 date<2020-01-01",
        "thread_id:1 thread_id:2",
        "id:1 id:2",
    ] {
        check(test_name, q);
    }
}

#[test]
fn empty_and_broken_queries() {
    let test_name = "empty_and_broken";
    check(test_name, "");
    check(test_name, "   ");
    check(test_name, "from:");      // parse error
    check(test_name, "is:whatever"); // parse error
    check(test_name, "(");           // parse error
}

#[test]
fn folder_listing_still_sees_descendants_and_placements() {
    let store = fixture("folder_listing");
    // Descendant folders of Archive (2024 + 2025), newest first.
    let rows = store.list_folder("Archive", 50).unwrap();
    let subjects: Vec<&str> = rows.iter().map(|r| r.subject.as_str()).collect();
    assert_eq!(subjects, ["archived 2025 invoice", "archived 2024 invoice"]);

    // Derived placements appear alongside server folders.
    let rows = store.list_folder("Work", 50).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].subject, "ZUS Zuschlag arrived");

    // Account scoping keeps other accounts out.
    let rows = store.list_account_folder("1", "INBOX", 50).unwrap();
    assert!(rows.iter().all(|r| r.subject != "second account invoice"));
    let rows = store.list_account_folder("2", "INBOX", 50).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].subject, "second account invoice");

    // Limit keeps the newest rows only.
    let rows = store.list_folder("Archive", 1).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].subject, "archived 2025 invoice");
}

#[test]
fn planner_pushes_down_what_sql_can_express() {
    // Pure text + structural terms plan to SQL only.
    assert!(matches!(
        query::plan_of("github is:unread").unwrap(),
        query::Plan::Fast(_)
    ));
    assert!(matches!(
        query::plan_of("from:alice subject:invoice size>1k").unwrap(),
        query::Plan::Fast(_)
    ));
    // Separators between segments need exact residual verification.
    assert!(matches!(
        query::plan_of("from:alice@example.com").unwrap(),
        query::Plan::Hybrid { .. }
    ));
    // to:/cc:/globs/regex stay residual.
    assert!(matches!(
        query::plan_of("to:bob").unwrap(),
        query::Plan::Hybrid { .. }
    ));
    assert!(matches!(
        query::plan_of("from:*example*").unwrap(),
        query::Plan::Hybrid { .. }
    ));
    // An `or` of text terms is one FTS expression.
    assert!(matches!(
        query::plan_of("a or b").unwrap(),
        query::Plan::Fast(_)
    ));
    // An `or` arm FTS cannot see keeps the whole `or` residual, unnarrowed.
    let query::Plan::Hybrid { sql, .. } = query::plan_of("a or is:unread").unwrap() else {
        panic!("expected Hybrid plan");
    };
    assert_eq!(sql.fts, None);
    // A non-exact arm narrows through FTS and stays residual.
    let query::Plan::Hybrid { sql, .. } = query::plan_of("a or mac.com").unwrap() else {
        panic!("expected Hybrid plan");
    };
    assert!(sql.fts.is_some());
}

/// Text `or` groups run through FTS, and must answer what the corpus
/// evaluator answers, at a limit that stops the stream early too.
#[test]
fn or_of_text_terms() {
    let test_name = "or_of_text_terms";
    for q in [
        "github or invoice",
        "zus or zuschlag",
        "foo or bar or foobar",
        "mac.com or github",
        "\"meta ads\" or \"e mail\"",
        "subject:invoice or from:alice",
        "body:zuschlag or subject:order",
        "(github invoice) or zus",
        "(github or invoice) is:unread",
        "(github or invoice) (zus or foo)",
        "github or is:unread",
        "github or not invoice",
        "from:*example* or github",
        "nosuchword or anothermissingword",
    ] {
        check(test_name, q);
    }
}

#[test]
fn fts_terms_are_quoted_and_column_filtered() {
    let plan = query::plan_of("github from:alice subject:invoice").unwrap();
    let query::Plan::Fast(sql) = plan else {
        panic!("expected Fast plan");
    };
    let fts = sql.fts.as_deref().unwrap();
    assert_eq!(fts, "\"github\" {from_name from_addr} : \"alice\" subject : \"invoice\"");
}

#[test]
fn store_search_runs_through_the_same_engine() {
    let store = fixture("store_search");
    // "invoice" appears in bodies as well as subjects; both are indexed.
    let expected = corpus_answer(&store, "invoice", 50, NOW);
    let rows = store.search("invoice", 50).unwrap();
    let ids: Vec<i64> = rows.into_iter().map(|r| r.id).collect();
    assert_eq!(ids, expected);
    assert!(!ids.is_empty());
}

/// A phrase ending or starting in punctuation needs no word boundary at
/// that end: `"Merged #"` finds `Merged #42`, as `"#42 into"` does.
#[test]
fn a_phrase_edge_of_punctuation_needs_no_boundary() {
    let store = fixture("a_phrase_edge_of_punctuation_needs_no_boundary");
    let subjects = |q: &str| -> Vec<String> {
        query::run_query(&store, q, 50, NOW).unwrap().into_iter().map(|row| row.subject).collect()
    };
    let merged = ["subject with \"quotes\" inside"];
    assert_eq!(subjects("\"Merged #\""), merged);
    assert_eq!(subjects("\"#42 into\""), merged);
    assert_eq!(subjects("body:\"Merged #\""), merged);
    assert!(subjects("\"Merged #4\"").is_empty(), "a word edge still needs its boundary");
    for q in ["\"Merged #\"", "\"#42 into\"", "\"Merged #4\"", "thread:body:\"Merged #\""] {
        check("a_phrase_edge_of_punctuation_needs_no_boundary_corpus", q);
    }
}
