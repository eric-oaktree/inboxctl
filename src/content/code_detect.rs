//! Finding a verification code in a message without a program to ask.
//!
//! Sign-in mail is written to a pattern, because it is written by machines
//! for a reader in a hurry: a sentence that names a code, the code on its
//! own, usually in large type, and little else. This reads that pattern.
//!
//! Every token shaped like a code is a candidate, and each earns or loses
//! points for what surrounds it: a word that introduces a code just before
//! it, a place of its own in large or spaced-out type, the subject line.
//! Order numbers, prices, years and anything inside a link lose. A code is
//! offered only when exactly one value clears the bar. Two plausible codes
//! is a message this cannot read, and offering the wrong one to a browser
//! is worse than offering none.
//!
//! A display rule decides which mail is read this way (`-> code`), so the
//! reader's own query is the first filter and this is the second.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use crate::rules::message_actions::VerificationCode;

/// What the detector reads of a message.
#[derive(Debug, Clone, Copy)]
pub struct Mail<'a> {
    pub subject: &'a str,
    pub from_addr: &'a str,
    pub body_text: &'a str,
    pub body_html: Option<&'a str>,
}

/// Points a candidate needs to be offered.
pub const THRESHOLD: i32 = 4;

/// Words that introduce a code, lowercased. Several languages, since the
/// mail comes in whatever language the account was opened in. A word
/// here is a hint, not a proof: it scores, it does not decide.
const INTRODUCERS: &[&str] = &[
    // English
    "verification code",
    "security code",
    "confirmation code",
    "authentication code",
    "login code",
    "log-in code",
    "sign-in code",
    "sign in code",
    "access code",
    "one-time code",
    "one-time password",
    "one time password",
    "one-time passcode",
    "passcode",
    "otp",
    "2fa",
    "your code",
    "the code",
    "code is",
    "code:",
    "enter code",
    "enter this code",
    "use code",
    "use this code",
    "pin",
    // German
    "bestätigungscode",
    "sicherheitscode",
    "verifizierungscode",
    "anmeldecode",
    "einmalcode",
    "ihr code",
    "dein code",
    // French
    "code de vérification",
    "code de sécurité",
    "code de confirmation",
    "votre code",
    // Spanish, Portuguese
    "código de verificación",
    "código de seguridad",
    "código de verificação",
    "tu código",
    "seu código",
    // Italian
    "codice di verifica",
    "codice di sicurezza",
    "il tuo codice",
    // Dutch
    "verificatiecode",
    "beveiligingscode",
    // Polish
    "kod weryfikacyjny",
    "kod bezpieczeństwa",
    "kod potwierdzający",
    "twój kod",
    "kod:",
    // Swedish, Danish, Norwegian
    "verifieringskod",
    "säkerhetskod",
    "bekræftelseskode",
    "bekreftelseskode",
    // Russian, Ukrainian
    "код подтверждения",
    "код:",
    "ваш код",
    // Japanese, Chinese, Korean
    "認証コード",
    "確認コード",
    "验证码",
    "驗證碼",
    "인증 코드",
    "인증번호",
];

/// The word "code" alone, in the same languages. It names promo codes and
/// postal codes as readily as sign-in codes, so it scores less than a
/// phrase does.
const BARE_CODE_WORDS: &[&str] =
    &["code", "kode", "kod", "código", "codice", "код", "コード", "代码", "代碼", "코드"];

/// Words that say the number beside them is something other than a code.
const DISTRACTORS: &[&str] = &[
    "order", "invoice", "tracking", "receipt", "reference", "ref", "account", "customer",
    "ticket", "case", "booking", "reservation", "confirmation number", "phone", "tel", "call",
    "fax", "zip", "postal", "amount", "total", "price", "bestellung", "rechnung", "commande",
    "facture", "pedido", "factura", "ordine", "zamówienie", "faktura", "заказ",
];

/// A code-shaped token: four to eight digits, possibly in two groups of
/// three or four; or six to eight uppercase letters and digits with at
/// least one digit. The surrounding class keeps parts of longer numbers,
/// dates, times, amounts and addresses out.
static CANDIDATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:^|[^\p{L}\p{N}#$€£¥.,:/@%+_-])(\d{3,4}[ -]\d{3,4}|\d{4,8}|[A-Z0-9]{6,8})(?:$|[^\p{L}\p{N}.,:/@%_-]|[.,:](?:\s|$))",
    )
    .expect("candidate pattern")
});

static URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:https?://|www\.)\S+|\S+@\S+\.\S+").expect("url"));

static LINK_HOST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)https?://([a-z0-9.-]+\.[a-z]{2,})"#).expect("link host")
});

static FONT_SIZE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)font-size\s*:\s*([0-9.]+)\s*(px|pt|em|rem)").expect("font size")
});

static LETTER_SPACING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)letter-spacing\s*:\s*([0-9.]+)").expect("letter spacing")
});

/// Why a candidate scored what it did: one entry per signal, with the
/// points it added or took away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Six digits (+) or a mix of letters and digits (−).
    Shape,
    /// A phrase that introduces a code sits just before it.
    Phrase,
    /// The bare word "code" sits just before it.
    BareWord,
    /// A phrase that introduces a code follows it.
    PhraseAfter,
    /// An order, invoice or tracking word sits nearer than any code phrase.
    Distractor,
    /// It appears in the subject.
    Subject,
    /// It has a line to itself.
    OwnLine,
    /// The HTML draws it in large, bold, monospaced or spaced-out type.
    Emphasized,
}

/// One value the detector considered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub value: String,
    pub score: i32,
    /// The signals behind `score`, in the order they were read. Where a
    /// value occurs more than once, these are its best occurrence's.
    pub reasons: Vec<(Reason, i32)>,
}

/// Everything the detector read in one message, for a reader tuning it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explanation {
    /// The code phrase that let the message through the gate, if any.
    pub phrase: Option<&'static str>,
    /// Every candidate, best first.
    pub candidates: Vec<Candidate>,
    /// What [`detect`] answers.
    pub code: Option<VerificationCode>,
}

/// The code this message carries, when exactly one value reads as one.
pub fn detect(mail: &Mail<'_>) -> Option<VerificationCode> {
    explain(mail).code
}

/// The detector's whole reading of a message: the phrase it passed the
/// gate on, every candidate with its reasons, and the verdict.
pub fn explain(mail: &Mail<'_>) -> Explanation {
    let emphasized = mail.body_html.map(emphasized_runs).unwrap_or_default();
    let body = if mail.body_text.trim().is_empty() {
        mail.body_html.map(html_text).unwrap_or_default()
    } else {
        mail.body_text.to_string()
    };
    let body = URL.replace_all(&body, " ").into_owned();
    let subject = URL.replace_all(mail.subject, " ").into_owned();

    // No sentence anywhere names a code: whatever number is in here is
    // something else. This one gate is what keeps receipts out.
    let lowered = format!("{}\n{}", subject.to_lowercase(), body.to_lowercase());
    let phrase = INTRODUCERS.iter().copied().find(|word| contains_word(&lowered, word));

    let mut found: HashMap<String, Candidate> = HashMap::new();
    for (text, in_subject) in [(subject.as_str(), true), (body.as_str(), false)] {
        for (value, start, end) in candidates(text) {
            let reasons = score_in_context(text, &value, start, end, in_subject);
            let candidate = Candidate { score: total(&reasons), value: value.clone(), reasons };
            match found.get(&value) {
                Some(kept) if kept.score >= candidate.score => {}
                _ => {
                    found.insert(value, candidate);
                }
            }
        }
    }
    for value in &emphasized {
        let candidate = found.entry(value.clone()).or_insert_with(|| {
            // Large type with no sentence around it in the text part: the
            // HTML is the only place the code is drawn.
            let reasons = shape_reason(value).into_iter().collect::<Vec<_>>();
            Candidate { value: value.clone(), score: total(&reasons), reasons }
        });
        candidate.reasons.push((Reason::Emphasized, 3));
        candidate.score += 3;
    }

    let mut candidates: Vec<Candidate> = found.into_values().collect();
    candidates.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.value.cmp(&b.value)));
    let over: Vec<&Candidate> = candidates.iter().filter(|c| c.score >= THRESHOLD).collect();
    let code = match (phrase, over.as_slice()) {
        (Some(_), [only]) => {
            Some(VerificationCode { value: only.value.clone(), domain: bound_domain(mail) })
        }
        _ => None,
    };
    Explanation { phrase, candidates, code }
}

fn total(reasons: &[(Reason, i32)]) -> i32 {
    reasons.iter().map(|(_, points)| points).sum()
}

/// Every code-shaped token in `text`, normalized, with its byte span.
fn candidates(text: &str) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    // The pattern consumes the character after a match, so a scan that
    // resumed past it would skip a code sitting right behind another.
    while let Some(found) = CANDIDATE.captures_at(text, at) {
        let group = found.get(1).expect("the token group");
        let value: String = group.as_str().chars().filter(|c| !matches!(c, ' ' | '-')).collect();
        if is_code_shaped(&value) && !runs_on(text, group.start(), group.end()) {
            out.push((value, group.start(), group.end()));
        }
        at = group.end();
    }
    out
}

/// Whether the token is one group of a longer spaced number: `555 123` in
/// `+1 555 123 4567`, `1234` in `4111 1234 5678`. A code split in two is
/// common; one split in three is a phone or a card.
fn runs_on(text: &str, start: usize, end: usize) -> bool {
    let digit_behind = {
        let mut back = text[..start].chars().rev();
        matches!(back.next(), Some(' ' | '-')) && back.next().is_some_and(|c| c.is_ascii_digit())
    };
    let digit_ahead = {
        let mut ahead = text[end..].chars();
        matches!(ahead.next(), Some(' ' | '-')) && ahead.next().is_some_and(|c| c.is_ascii_digit())
    };
    digit_behind || digit_ahead
}

/// Whether a normalized token can be a code at all.
fn is_code_shaped(value: &str) -> bool {
    let digits = value.chars().filter(char::is_ascii_digit).count();
    let letters = value.chars().filter(char::is_ascii_uppercase).count();
    let len = value.chars().count();
    if digits + letters != len || !(4..=8).contains(&len) {
        return false;
    }
    if letters > 0 {
        // A word in capitals (`SUMMARY`, `ACCOUNT`) is not a code; a
        // code mixes in digits.
        return len >= 6 && digits >= 1;
    }
    // A year: common, and never the code.
    !(len == 4 && matches!(value.parse::<u32>(), Ok(1900..=2099)))
}

/// What the shape alone says: six digits is the overwhelming convention.
fn shape_reason(value: &str) -> Option<(Reason, i32)> {
    let digits_only = value.chars().all(|c| c.is_ascii_digit());
    match (digits_only, value.len()) {
        (true, 6) => Some((Reason::Shape, 1)),
        (true, _) => None,
        // Mixed codes exist, but so do product and booking ids.
        (false, _) => Some((Reason::Shape, -1)),
    }
}

fn score_in_context(
    text: &str,
    value: &str,
    start: usize,
    end: usize,
    in_subject: bool,
) -> Vec<(Reason, i32)> {
    let before = window_before(text, start, 60).to_lowercase();
    let after = window_after(text, end, 40).to_lowercase();

    // Whichever word sits nearer the token speaks for it: "sign in to your
    // account. Your code: 481923" is a code, "your code for order
    // 481923" is an order.
    let strong = last_at(&before, INTRODUCERS);
    let weak = last_at(&before, BARE_CODE_WORDS);
    let introduced = strong.max(weak);
    let distracted = last_at(&before, DISTRACTORS);
    let mut reasons: Vec<(Reason, i32)> = shape_reason(value).into_iter().collect();
    match (introduced, distracted) {
        (Some(intro), Some(distractor)) if distractor > intro => {
            reasons.push((Reason::Distractor, -4));
        }
        (Some(_), _) if strong.is_some() => reasons.push((Reason::Phrase, 3)),
        // "the following code to log in:" names a code without a phrase
        // this list knows; so does "use code SAVE20", which is why it
        // scores less.
        (Some(_), _) => reasons.push((Reason::BareWord, 2)),
        (None, Some(_)) => reasons.push((Reason::Distractor, -4)),
        // "123456 is your code".
        (None, None) if first_at(&after, INTRODUCERS).is_some() => {
            reasons.push((Reason::PhraseAfter, 2));
        }
        (None, None) => {}
    }
    if in_subject {
        reasons.push((Reason::Subject, 1));
    }
    // A line that holds nothing but the token is how the text part of a
    // code mail sets it apart.
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
    if text[line_start..start].trim().is_empty() && text[end..line_end].trim().is_empty() {
        reasons.push((Reason::OwnLine, 2));
    }
    reasons
}

fn window_before(text: &str, at: usize, bytes: usize) -> &str {
    let mut from = at.saturating_sub(bytes);
    while !text.is_char_boundary(from) {
        from -= 1;
    }
    &text[from..at]
}

fn window_after(text: &str, at: usize, bytes: usize) -> &str {
    let mut to = (at + bytes).min(text.len());
    while !text.is_char_boundary(to) {
        to += 1;
    }
    &text[at..to]
}

/// `word` in `text` not as part of a longer word — `pin` is not `shipping`.
/// Phrases ending in punctuation, and scripts written without spaces,
/// match anywhere.
fn contains_word(text: &str, word: &str) -> bool {
    word_ends(text, word).next().is_some()
}

/// Where each whole-word occurrence of `word` in `text` ends.
fn word_ends<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    let bounded_start = word.chars().next().is_some_and(char::is_alphanumeric);
    let bounded_end = word.chars().last().is_some_and(char::is_alphanumeric);
    let spaced = !word.chars().any(is_cjk);
    text.match_indices(word).filter_map(move |(at, _)| {
        let end = at + word.len();
        if !spaced {
            return Some(end);
        }
        let before_ok =
            !bounded_start || text[..at].chars().last().is_none_or(|c| !c.is_alphanumeric());
        let after_ok =
            !bounded_end || text[end..].chars().next().is_none_or(|c| !c.is_alphanumeric());
        (before_ok && after_ok).then_some(end)
    })
}

/// Where the last of `words` in `text` ends.
fn last_at(text: &str, words: &[&str]) -> Option<usize> {
    words.iter().filter_map(|word| word_ends(text, word).last()).max()
}

/// Where the first of `words` in `text` ends.
fn first_at(text: &str, words: &[&str]) -> Option<usize> {
    words.iter().filter_map(|word| word_ends(text, word).next()).min()
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF)
}

/// The site a code is bound to: the sender's domain, but only when the
/// message also links to it. A sender address is easy to borrow; a mail
/// that names `bank.example` and links only to `bank-example.top` is
/// exactly the one whose code must not be bound to the bank.
fn bound_domain(mail: &Mail<'_>) -> Option<String> {
    let sender = mail.from_addr.rsplit_once('@')?.1.trim().trim_end_matches('>').to_lowercase();
    let site = registrable(&sender)?;
    let linked = |text: &str| {
        LINK_HOST.captures_iter(text).any(|found| {
            let host = found[1].to_lowercase();
            host == site || host.ends_with(&format!(".{site}"))
        })
    };
    let links = linked(mail.body_text) || mail.body_html.is_some_and(linked);
    links.then_some(site)
}

/// `accounts.mail.example.co.uk` → `example.co.uk`. Without the public
/// suffix list this is an approximation: a second-level label a country
/// commonly sells under (`co`, `com`, `org`, …) is kept with its TLD.
fn registrable(host: &str) -> Option<String> {
    let labels: Vec<&str> = host.split('.').filter(|label| !label.is_empty()).collect();
    if labels.len() < 2 {
        return None;
    }
    let tld = labels[labels.len() - 1];
    let second = labels[labels.len() - 2];
    let take = if tld.len() == 2
        && labels.len() >= 3
        && matches!(second, "co" | "com" | "org" | "net" | "ac" | "gov" | "edu" | "ne" | "or")
    {
        3
    } else {
        2
    };
    Some(labels[labels.len() - take..].join("."))
}

// ------------------------------------------------------------------ HTML

/// An element on the way down: its name, and whether it draws its text
/// in a way that sets a code apart.
struct Open {
    name: String,
    emphasis: bool,
}

/// The text runs an HTML body draws in large, bold, monospaced or spaced-
/// out type, normalized the way a candidate is. A code mail's HTML almost
/// always puts the code in such a run on its own, and a letter-spaced
/// code often arrives as `4 8 1 9 2 3`, which is still one code.
fn emphasized_runs(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    walk(html, |run, stack| {
        if stack.iter().any(|open| open.emphasis) {
            let squeezed: String = run.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
            if is_code_shaped(&squeezed) && !out.contains(&squeezed) {
                out.push(squeezed);
            }
        }
    });
    out
}

/// The text an HTML body draws, one run per line.
fn html_text(html: &str) -> String {
    let mut out = String::new();
    walk(html, |run, _| {
        out.push_str(run);
        out.push('\n');
    });
    out
}

/// Calls `on_run` for each run of text between tags, with the elements
/// it sits in. Tolerant the way mail HTML needs: an unclosed element is
/// closed by its parent's end tag, and `<script>` and `<style>` content
/// is never text.
fn walk(html: &str, mut on_run: impl FnMut(&str, &[Open])) {
    const VOID: &[&str] =
        &["br", "img", "meta", "hr", "input", "link", "col", "area", "base", "wbr", "source"];
    let mut stack: Vec<Open> = Vec::new();
    let mut rest = html;
    while !rest.is_empty() {
        let Some(open_at) = rest.find('<') else {
            emit(rest, &stack, &mut on_run);
            break;
        };
        emit(&rest[..open_at], &stack, &mut on_run);
        rest = &rest[open_at..];
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map_or("", |end| &rest[end + 3..]);
            continue;
        }
        let Some(close_at) = rest.find('>') else { break };
        let tag = &rest[1..close_at];
        rest = &rest[close_at + 1..];

        if let Some(name) = tag.strip_prefix('/') {
            let name = name.trim().to_lowercase();
            if let Some(depth) = stack.iter().rposition(|open| open.name == name) {
                stack.truncate(depth);
            }
            continue;
        }
        let name: String = tag
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        if name.is_empty() {
            // `<!DOCTYPE>`, `<?xml?>`, or a stray `<`.
            continue;
        }
        if name == "script" || name == "style" {
            let end = format!("</{name}");
            let lowered = rest.to_ascii_lowercase();
            rest = lowered.find(&end).map_or("", |at| &rest[at..]);
            continue;
        }
        if VOID.contains(&name.as_str()) || tag.ends_with('/') {
            continue;
        }
        let emphasis = tag_emphasis(&name, tag);
        stack.push(Open { name, emphasis });
    }
}

fn emit(raw: &str, stack: &[Open], on_run: &mut impl FnMut(&str, &[Open])) {
    let text = decode_entities(raw);
    let text = text.trim();
    if !text.is_empty() {
        on_run(text, stack);
    }
}

/// Whether an element draws its text so a code stands out: a heading or a
/// bold, code or monospaced element; or a style with large type, spaced
/// letters or a monospaced face.
fn tag_emphasis(name: &str, tag: &str) -> bool {
    if matches!(name, "h1" | "h2" | "h3" | "b" | "strong" | "code" | "pre" | "tt" | "kbd") {
        return true;
    }
    let lowered = tag.to_lowercase();
    if let Some(size) = FONT_SIZE.captures(&lowered) {
        let value: f32 = size[1].parse().unwrap_or(0.0);
        let large = match &size[2] {
            "px" => value >= 20.0,
            "pt" => value >= 15.0,
            _ => value >= 1.4,
        };
        if large {
            return true;
        }
    }
    if LETTER_SPACING.captures(&lowered).is_some_and(|spacing| {
        spacing[1].parse::<f32>().unwrap_or(0.0) > 0.0
    }) {
        return true;
    }
    lowered.contains("monospace")
        || lowered.contains("courier")
        || lowered.contains("font-weight:bold")
        || lowered.contains("font-weight: bold")
        || lowered.contains("font-weight:700")
        || lowered.contains("font-weight: 700")
}

/// The entities mail HTML actually uses around a code.
fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    text.replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&zwnj;", "")
        .replace("&#8203;", "")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_domain_is_its_registrable_part() {
        assert_eq!(registrable("accounts.google.com").as_deref(), Some("google.com"));
        assert_eq!(registrable("mail.example.co.uk").as_deref(), Some("example.co.uk"));
        assert_eq!(registrable("example.de").as_deref(), Some("example.de"));
        assert_eq!(registrable("localhost"), None);
    }

    #[test]
    fn a_word_inside_a_longer_one_is_not_the_word() {
        assert!(contains_word("enter the pin below", "pin"));
        assert!(!contains_word("free shipping today", "pin"));
        assert!(contains_word("验证码是", "验证码"));
    }

    #[test]
    fn years_and_capitalized_words_are_not_code_shaped() {
        assert!(!is_code_shaped("2026"));
        assert!(!is_code_shaped("SUMMARY"));
        assert!(is_code_shaped("481923"));
        assert!(is_code_shaped("K7Q2ZP"));
        assert!(!is_code_shaped("123"));
    }

    #[test]
    fn the_walk_skips_style_and_script_and_survives_unclosed_elements() {
        let html = "<style>.x{font-size:40px}</style><div><p>Hello<script>var a=123456</script>\
                    <span style=\"font-size:32px\">481923</div>";
        let text = html_text(html);
        assert!(!text.contains("123456"));
        assert!(!text.contains("font-size"));
        assert_eq!(emphasized_runs(html), vec!["481923".to_string()]);
    }
}
