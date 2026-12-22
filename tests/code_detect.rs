//! The built-in code detector against mail shaped the way sign-in mail and
//! its lookalikes are actually written.
//!
//! Two kinds of case matter equally: a code that must be found, and a
//! number that must not be offered. A missed code costs the reader a
//! glance at the message; a wrong one is typed into a login form.

use inboxctl::content::code_detect::{detect, Mail};

fn text(from: &str, subject: &str, body: &str) -> Option<(String, Option<String>)> {
    detect(&Mail { subject, from_addr: from, body_text: body, body_html: None })
        .map(|code| (code.value, code.domain))
}

fn html(from: &str, subject: &str, body_text: &str, body_html: &str) -> Option<String> {
    detect(&Mail { subject, from_addr: from, body_text, body_html: Some(body_html) })
        .map(|code| code.value)
}

fn code(found: Option<(String, Option<String>)>) -> Option<String> {
    found.map(|(value, _)| value)
}

// ---------------------------------------------------------------- found

#[test]
fn a_sentence_naming_the_code_right_before_it() {
    let found = text(
        "no-reply@accounts.example.com",
        "Sign in to Example",
        "Hi,\n\nYour verification code is 481923. It expires in 10 minutes.\n",
    );
    assert_eq!(code(found).as_deref(), Some("481923"));
}

#[test]
fn a_code_on_a_line_of_its_own_under_the_sentence() {
    let found = text(
        "security@example.org",
        "Your login code",
        "Use the following code to log in:\n\n    739104\n\nIf this wasn't you, ignore it.",
    );
    assert_eq!(code(found).as_deref(), Some("739104"));
}

#[test]
fn a_code_named_after_it_rather_than_before() {
    let found = text("noreply@social.example", "481923 is your code", "481923 is your Example code.");
    assert_eq!(code(found).as_deref(), Some("481923"));
}

#[test]
fn a_code_split_in_two_groups_is_one_code() {
    let found = text("x@example.com", "Security code", "Your security code: 481-923");
    assert_eq!(code(found).as_deref(), Some("481923"));
}

#[test]
fn a_code_in_another_language() {
    let german = text("x@example.de", "Anmeldung", "Ihr Bestätigungscode lautet: 552019");
    assert_eq!(code(german).as_deref(), Some("552019"));
    let polish = text("x@example.pl", "Logowanie", "Twój kod weryfikacyjny to 830122.");
    assert_eq!(code(polish).as_deref(), Some("830122"));
}

#[test]
fn an_html_only_message_with_the_code_in_large_type() {
    let body = r#"<html><head><style>td{font-family:Arial}</style></head><body>
        <table><tr><td>Enter this code to continue:</td></tr>
        <tr><td style="font-size:32px;letter-spacing:6px;font-weight:bold">4 8 1 9 2 3</td></tr>
        <tr><td>Order questions? Call 800 555 1234.</td></tr></table></body></html>"#;
    assert_eq!(html("no-reply@shop.example", "Verify your email", "", body).as_deref(), Some("481923"));
}

#[test]
fn a_letter_and_digit_code_set_apart_in_the_html() {
    let body = r#"<p>Your one-time code:</p><p><code>K7Q2ZP</code></p>"#;
    assert_eq!(
        html("auth@example.com", "One-time code", "Your one-time code:\nK7Q2ZP\n", body).as_deref(),
        Some("K7Q2ZP")
    );
}

#[test]
fn a_distracting_word_earlier_in_the_sentence_does_not_cancel_the_code() {
    let found = text(
        "x@example.com",
        "Sign-in attempt",
        "Someone is signing in to your account. Your code: 481923",
    );
    assert_eq!(code(found).as_deref(), Some("481923"));
}

// ------------------------------------------------------------ not found

#[test]
fn a_receipt_with_numbers_but_no_code_sentence() {
    let found = text(
        "orders@shop.example",
        "Your order 58812340 has shipped",
        "Order 58812340\nTotal: $45.20\nTracking: 1Z999AA10123456784\nDelivered by 16.09.2026",
    );
    assert_eq!(found, None);
}

#[test]
fn an_order_number_beside_a_promo_code_sentence() {
    let found = text(
        "news@shop.example",
        "Thanks for your order",
        "Your order number is 481923. Use code SAVE20 next time for 20% off.",
    );
    assert_eq!(found, None, "neither the order nor the promo is a sign-in code");
}

#[test]
fn a_year_a_price_a_time_and_a_phone_number() {
    let found = text(
        "support@example.com",
        "Your PIN has changed",
        "Your PIN was changed on 16 September 2026 at 10:30.\n\
         If this was not you call +1 555 123 4567 or pay $1999.00 to cancel.",
    );
    assert_eq!(found, None);
}

#[test]
fn two_equally_plausible_codes_are_not_guessed_between() {
    let found = text(
        "x@example.com",
        "Your codes",
        "Your verification code is 481923.\nYour backup code is 773120.",
    );
    assert_eq!(found, None, "offering either could be offering the wrong one");
}

#[test]
fn a_number_inside_a_link_is_not_a_code() {
    let found = text(
        "x@example.com",
        "Confirm your email",
        "Click to confirm: https://example.com/verify?code=481923&user=77",
    );
    assert_eq!(found, None, "the link does the confirming; there is nothing to type");
}

#[test]
fn a_capitalized_word_in_large_type_is_not_a_code() {
    let body = r#"<h1>WELCOME</h1><p>Your verification code will follow.</p>"#;
    assert_eq!(html("x@example.com", "Welcome", "", body), None);
}

// ---------------------------------------------------------------- sites

#[test]
fn the_sender_domain_is_bound_when_the_message_links_to_it() {
    let found = text(
        "no-reply@accounts.example.co.uk",
        "Sign in",
        "Your verification code is 481923.\nManage it at https://www.example.co.uk/security",
    );
    assert_eq!(found, Some(("481923".to_string(), Some("example.co.uk".to_string()))));
}

#[test]
fn a_sender_the_links_do_not_back_up_leaves_the_code_unbound() {
    let found = text(
        "no-reply@bank.example",
        "Sign in",
        "Your verification code is 481923.\nSign in at https://bank-example.top/login",
    );
    assert_eq!(
        found,
        Some(("481923".to_string(), None)),
        "a borrowed sender address must not bind the code to the real bank"
    );
}
