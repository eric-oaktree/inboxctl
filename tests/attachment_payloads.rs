//! `attachments` keeps only metadata. The payloads are not stored twice —
//! they stay base64 inside `bodies.raw`, where the message put them — so
//! these tests pin the two things that makes true: the metadata survives
//! ingestion without the bytes, and the bytes are still recoverable from the
//! raw message afterwards.

use inboxctl::content::email::MessageFlags;
use inboxctl::store::{EmailStore, NewAttachment, NewMessage};

fn temp_store(name: &str) -> EmailStore {
    let path =
        std::env::temp_dir().join(format!("inboxctl-attach-{}-{}.db", std::process::id(), name));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

/// A real multipart message carrying "hello attachment" as a base64 part.
const RAW: &str = "From: sender@example.com\r\n\
Subject: With a file\r\n\
Content-Type: multipart/mixed; boundary=\"BOUND\"\r\n\
\r\n\
--BOUND\r\n\
Content-Type: text/plain\r\n\
\r\n\
see attached\r\n\
--BOUND\r\n\
Content-Type: application/pdf\r\n\
Content-Disposition: attachment; filename=\"invoice.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
aGVsbG8gYXR0YWNobWVudA==\r\n\
--BOUND--\r\n";

const PAYLOAD: &[u8] = b"hello attachment";

fn message_with_attachment() -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: 1,
        rfc_message_id: Some("<1@test>".into()),
        date: 1_760_000_001,
        from_name: None,
        from_addr: "sender@example.com".into(),
        to_addrs: "me@example.com".into(),
        cc_addrs: String::new(),
        subject: "With a file".into(),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: RAW.len() as u64,
        headers: vec![("subject".into(), "Subject".into(), "With a file".into())],
        body: RAW.as_bytes().to_vec(),
        body_text: "see attached".into(),
        attachments: vec![NewAttachment {
            mime_type: "application/pdf".into(),
            file_name: Some("invoice.pdf".into()),
            content_id: None,
            size_bytes: PAYLOAD.len() as u64,
        }],
    }
}

#[test]
fn attachment_metadata_survives_without_the_payload() {
    let mut store = temp_store("metadata");
    store.upsert_messages(&[message_with_attachment()]).expect("upsert");

    let (mime, name, size): (String, Option<String>, i64) = store
        .raw_connection()
        .query_row(
            "SELECT mime_type, file_name, size_bytes FROM attachments",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("attachment row");
    assert_eq!(mime, "application/pdf");
    assert_eq!(name.as_deref(), Some("invoice.pdf"));
    assert_eq!(size, PAYLOAD.len() as i64, "the size is recorded, not the bytes");
}

#[test]
fn the_store_keeps_no_second_copy_of_the_payload() {
    let mut store = temp_store("nocopy");
    store.upsert_messages(&[message_with_attachment()]).expect("upsert");

    let columns: Vec<String> = {
        let conn = store.raw_connection();
        let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('attachments')").unwrap();
        stmt.query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    };
    assert!(
        !columns.contains(&"content".to_string()),
        "attachments must not carry the payload: {columns:?}"
    );
}

/// The claim the whole change rests on. If this cannot recover the bytes,
/// dropping the column was data loss rather than deduplication.
#[test]
fn the_payload_is_still_recoverable_from_the_raw_message() {
    let mut store = temp_store("recover");
    store.upsert_messages(&[message_with_attachment()]).expect("upsert");

    let id: i64 =
        store.raw_connection().query_row("SELECT id FROM messages", [], |row| row.get(0)).unwrap();
    let raw: Vec<u8> = store
        .raw_connection()
        .query_row("SELECT raw FROM bodies WHERE message_id = ?1", [id], |row| row.get(0))
        .expect("raw message kept");

    let parsed = mailparse::parse_mail(&raw).expect("parse");
    let recovered = parsed
        .subparts
        .iter()
        .find(|part| {
            part.get_content_disposition().params.get("filename").map(String::as_str)
                == Some("invoice.pdf")
        })
        .expect("the attachment part is still in the raw message")
        .get_body_raw()
        .expect("decode");

    assert_eq!(recovered, PAYLOAD, "the payload decodes back byte for byte");
}

#[test]
fn attachment_queries_still_answer_without_the_payload() {
    let mut store = temp_store("query");
    let mut plain = message_with_attachment();
    plain.imap_uid = 2;
    plain.rfc_message_id = Some("<2@test>".into());
    plain.subject = "No file".into();
    plain.attachments.clear();
    store.upsert_messages(&[message_with_attachment(), plain]).expect("upsert");

    let hits =
        inboxctl::rules::query::run_query(&store, "has:attachment", 10, 1_760_000_100).expect("query");
    assert_eq!(hits.len(), 1, "has:attachment reads the metadata, not the bytes");
    assert_eq!(hits[0].subject, "With a file");
}

/// A message whose MIME tree carries an unnamed attached part between two
/// named ones: the store lists only what it can name, and the payloads must
/// leave out the same part or every index after it names another file.
const RAW_MIXED: &str = "From: sender@example.com\r\n\
Subject: Three parts\r\n\
Content-Type: multipart/mixed; boundary=\"BOUND\"\r\n\
\r\n\
--BOUND\r\n\
Content-Type: text/plain\r\n\
\r\n\
see attached\r\n\
--BOUND\r\n\
Content-Type: application/pdf\r\n\
Content-Disposition: attachment; filename=\"invoice.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
aGVsbG8gYXR0YWNobWVudA==\r\n\
--BOUND\r\n\
Content-Type: application/octet-stream\r\n\
Content-Disposition: attachment\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
dW5uYW1lZA==\r\n\
--BOUND\r\n\
Content-Type: image/png\r\n\
Content-Disposition: attachment; filename=\"chart.png\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
Y2hhcnQgYnl0ZXM=\r\n\
--BOUND--\r\n";

fn stored(store: &mut EmailStore, raw: &str, uid: u32) -> i64 {
    let message = NewMessage::from_raw_email(
        "1",
        "INBOX",
        7,
        uid,
        MessageFlags::default(),
        raw.len() as u64,
        raw.as_bytes(),
    )
    .expect("parse");
    store.upsert_messages(&[message]).expect("upsert");
    store
        .raw_connection()
        .query_row("SELECT id FROM messages WHERE imap_uid = ?1", [uid], |row| row.get(0))
        .expect("stored id")
}

#[test]
fn the_store_hands_over_the_attached_files_with_their_bytes() {
    let mut store = temp_store("payloads");
    let id = stored(&mut store, RAW, 1);

    let files = store.attachment_payloads(id).expect("payloads");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file_name, "invoice.pdf");
    assert_eq!(files[0].mime_type, "application/pdf");
    assert_eq!(files[0].content, PAYLOAD, "decoded out of the base64 the message carried");
}

#[test]
fn a_listed_file_and_its_payload_share_an_index() {
    let mut store = temp_store("indexes");
    let id = stored(&mut store, RAW_MIXED, 1);

    let listed: Vec<String> =
        store.attachments_of(id).expect("listing").into_iter().map(|f| f.file_name).collect();
    let payloads: Vec<String> =
        store.attachment_payloads(id).expect("payloads").into_iter().map(|f| f.file_name).collect();
    assert_eq!(listed, payloads, "an unnamed part shifts neither list");
    assert_eq!(listed.len(), 2);
}

#[test]
fn a_message_whose_raw_copy_is_gone_hands_over_nothing() {
    let mut store = temp_store("noraw");
    let id = stored(&mut store, RAW, 1);
    store.raw_connection().execute("DELETE FROM bodies", []).expect("drop the raw copies");

    assert_eq!(store.attachments_of(id).expect("listing").len(), 1, "the listing outlives it");
    assert!(store.attachment_payloads(id).expect("payloads").is_empty());
}

/// The shape a fair number of invoicing systems send: the disposition says
/// `attachment` and stops there, and the file's name is over on the
/// `Content-Type` where RFC 2045 put it.
const RAW_TYPE_NAMED: &str = "From: sender@example.com\r\n\
Subject: Faktura za zakup\r\n\
Content-Type: multipart/mixed; boundary=\"BOUND\"\r\n\
\r\n\
--BOUND\r\n\
Content-Type: text/html; charset=us-ascii\r\n\
\r\n\
<p>see attached</p>\r\n\
--BOUND\r\n\
Content-Type: application/octet-stream; name=Faktura.pdf\r\n\
Content-Disposition: attachment\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
aGVsbG8gYXR0YWNobWVudA==\r\n\
--BOUND--\r\n";

#[test]
fn a_part_named_by_its_content_type_is_listed_and_handed_over() {
    let mut store = temp_store("typename");
    let id = stored(&mut store, RAW_TYPE_NAMED, 1);

    let listed = store.attachments_of(id).expect("listing");
    assert_eq!(listed.len(), 1, "the name on the Content-Type names the file");
    assert_eq!(listed[0].file_name, "Faktura.pdf");

    let payloads = store.attachment_payloads(id).expect("payloads");
    assert_eq!(payloads.len(), 1, "and the same part is one a save can reach");
    assert_eq!(payloads[0].file_name, "Faktura.pdf");
    assert_eq!(payloads[0].content, PAYLOAD);
}

/// Apple Mail's shape for a PDF dropped into the text: the HTML and the file
/// sit in a `multipart/mixed` inside the `multipart/alternative`, the file
/// marked `inline`, its name split over RFC 2231 continuations. A pasted
/// picture the HTML shows by Content-ID stays body.
const RAW_APPLE_INLINE: &str = "From: sender@example.com\r\n\
Subject: Re: postanowienie\r\n\
Content-Type: multipart/alternative; boundary=\"ALT\"\r\n\
\r\n\
--ALT\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
w zalaczeniu\r\n\
--ALT\r\n\
Content-Type: multipart/mixed; boundary=\"MIX\"\r\n\
\r\n\
--MIX\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p>w zalaczeniu</p><img src=\"cid:pic@x\">\r\n\
--MIX\r\n\
Content-Disposition: inline;\r\n\
\tfilename*0=long_decision_name;\r\n\
\tfilename*1=.pdf\r\n\
Content-Type: application/pdf;\r\n\
\tname=\"long_decision_name.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
aGVsbG8gYXR0YWNobWVudA==\r\n\
--MIX\r\n\
Content-Disposition: inline; filename=\"pic.png\"\r\n\
Content-Type: image/png; name=\"pic.png\"\r\n\
Content-ID: <pic@x>\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
Y2hhcnQgYnl0ZXM=\r\n\
--MIX\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p>signature</p>\r\n\
--MIX--\r\n\
--ALT--\r\n";

#[test]
fn a_named_inline_file_is_listed_and_handed_over() {
    let mut store = temp_store("inline");
    let id = stored(&mut store, RAW_APPLE_INLINE, 1);

    let listed = store.attachments_of(id).expect("listing");
    assert_eq!(listed.len(), 1, "the PDF is a file; the cid picture is body");
    assert_eq!(listed[0].file_name, "long_decision_name.pdf");

    let payloads = store.attachment_payloads(id).expect("payloads");
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0].content, PAYLOAD);
}

#[test]
fn opening_a_store_records_the_inline_files_it_skipped_before() {
    let path = std::env::temp_dir()
        .join(format!("inboxctl-attach-{}-migrate-inline.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let (inline, plain) = {
        let mut store = EmailStore::open(&path).expect("open");
        let inline = stored(&mut store, RAW_APPLE_INLINE, 1);
        let plain = stored(&mut store, RAW_MIXED, 2);
        let conn = store.raw_connection();
        conn.execute("DELETE FROM attachments WHERE message_id = ?1", [inline])
            .expect("the rows an older version wrote");
        conn.execute("DELETE FROM meta WHERE key = 'inline_attachments'", [])
            .expect("forget the migration");
        (inline, plain)
    };

    let store = EmailStore::open(&path).expect("reopen");
    let listed = store.attachments_of(inline).expect("listing");
    assert_eq!(listed.len(), 1, "the inline PDF is re-derived from the raw message");
    assert_eq!(listed[0].file_name, "long_decision_name.pdf");
    assert_eq!(store.attachments_of(plain).expect("listing").len(), 2, "others untouched");
}

#[test]
fn opening_a_store_names_the_attachments_it_could_not_name_before() {
    let path = std::env::temp_dir()
        .join(format!("inboxctl-attach-{}-migrate.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let id = {
        let mut store = EmailStore::open(&path).expect("open");
        let id = stored(&mut store, RAW_TYPE_NAMED, 1);
        // What the store held before it read the Content-Type: the row is
        // there, with nothing to list it by.
        let conn = store.raw_connection();
        conn.execute("UPDATE attachments SET file_name = NULL", []).expect("unname");
        conn.execute("DELETE FROM meta WHERE key = 'attachment_names_from_type'", [])
            .expect("forget the migration");
        id
    };

    let store = EmailStore::open(&path).expect("reopen");
    let listed = store.attachments_of(id).expect("listing");
    assert_eq!(listed.len(), 1, "the name is re-derived from the raw message");
    assert_eq!(listed[0].file_name, "Faktura.pdf");
}
