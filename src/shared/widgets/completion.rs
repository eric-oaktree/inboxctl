//! A suggestion list that hangs off the field being typed in — the
//! composer's recipient fields offer known addresses through it. Unlike
//! [`Picker`], it carries no input of its own: the field's own text is
//! the query, and the list is a reading of it.
//!
//! [`Picker`]: the program's own modal picker, which owns a field.

use winit::keyboard::NamedKey;

use super::super::draw::{Canvas, Rect};
use super::super::font::TextRenderer;
use super::super::keys::KeyPress;
use super::choice_list;
use super::fuzzy::fuzzy_score;
use super::modal::draw_outlined;
use super::UiMetrics;
use super::super::draw::Color;

/// The colors the list is drawn in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompletionStyle {
    pub text: Color,
    pub pane_bg: Color,
    pub selected_bg: Color,
    pub selected_text: Color,
    pub splitter: Color,
}

/// Rows shown at once; the window slides to keep the selection visible.
const MAX_VISIBLE: usize = 8;

/// The most appearing in mail can lift a candidate, in the units
/// [`fuzzy_score`] counts in. Deliberately smaller than the distance
/// between a match on consecutive characters and a scattered one: being
/// on a message is weak evidence — most of it is mail that merely
/// arrived — so it settles the plausible readings of what was typed
/// without dragging an implausible one to the top.
const MAX_SEEN_BONUS: usize = 32;

/// The weighted appearances at which half of [`MAX_SEEN_BONUS`] is
/// earned. Three messages in the last day reach it.
const HALF_SEEN_AT: usize = 24;

/// The most being chosen from this list can lift a candidate. Far larger
/// than [`MAX_SEEN_BONUS`], and larger than the spread between the
/// readings of a typical query, because a choice is the one thing in the
/// book that is direct evidence: the user was offered these very rows and
/// picked this one. Having picked it, they expect to find it at the top
/// next time, not fourth.
const MAX_PICKED_BONUS: usize = 128;

/// The weighted choices at which half of [`MAX_PICKED_BONUS`] is earned —
/// one, made today. The second and third then take most of the rest.
const HALF_PICKED_AT: usize = 8;

const DAY: i64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionAction {
    /// The selection moved; repaint.
    Changed,
    /// Put this candidate in the field.
    Accept(Offer),
    Cancel,
    /// Not the list's key; the field should have it.
    Pass,
}

/// What taking a row puts in the field, and the address to credit for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The row as it reads: `Ada Lovelace <ada@example.com>`, a bare
    /// address, or one of those with a note after it.
    pub label: String,
    /// What goes into the field — the label without any note, since a
    /// note names the row rather than belonging in the header.
    pub text: String,
    /// The bare address inside that text.
    pub addr: String,
}

/// One thing the list can offer, with what its use record is worth as a
/// head start over the others.
pub struct Candidate {
    pub offer: Offer,
    record: UseRecord,
    /// The clock the bonus was figured against — the moment the book was
    /// read. Kept so a choice made since can be counted the same way.
    scored_at: i64,
    /// Subtracted from the match score, so a larger bonus is a better
    /// place in the results.
    bonus: usize,
}

/// What the address book knows about how much an address is used: the
/// messages it appeared in, and the times the user chose it in a
/// composer, each with the date of the latest. Times are Unix seconds.
#[derive(Debug, Default, Clone, Copy)]
pub struct UseRecord {
    pub seen_count: u64,
    pub last_seen: i64,
    pub picked_count: u64,
    pub last_picked: i64,
}

impl Candidate {
    pub fn new(label: String, addr: String, record: UseRecord, now: i64) -> Self {
        Candidate {
            offer: Offer { text: label.clone(), label, addr },
            record,
            scored_at: now,
            bonus: frecency_bonus(&record, now),
        }
    }

    /// A candidate whose row says more than it writes: `text` goes into
    /// the field, `note` follows it in parentheses on the row only. The
    /// note is matched against like the rest of the row, so the identity
    /// rows can be found by their name as well as by their address.
    ///
    /// Nothing is known about how such a row is used — the identities are
    /// a short fixed list rather than a book that grows — so it carries no
    /// head start and the query alone orders it.
    pub fn annotated(text: String, note: String, addr: String) -> Self {
        Candidate {
            offer: Offer { label: format!("{text} ({note})"), text, addr },
            record: UseRecord::default(),
            scored_at: 0,
            bonus: 0,
        }
    }

    /// Counts a choice the user has just made. The book on disk is
    /// credited too, but this is the copy the open composer ranks
    /// against, so without it the second recipient of the same message
    /// would still see the old order. Dated at the moment the book was
    /// read — a difference that cannot cross a decay step in one sitting.
    pub fn picked_again(&mut self) {
        self.record.picked_count += 1;
        self.record.last_picked = self.scored_at;
        self.bonus = frecency_bonus(&self.record, self.scored_at);
    }

    /// A candidate with nothing known about its use, for the callers
    /// that only have the string.
    #[cfg(test)]
    pub fn unused(label: &str) -> Self {
        Candidate::new(label.to_string(), label.to_string(), UseRecord::default(), 0)
    }

    pub fn label(&self) -> &str {
        &self.offer.label
    }
}

/// How far a candidate's use record lifts it in the results: frequency
/// and recency in one number, the way an address written to weekly beats
/// one that was copied in twice a year ago.
///
/// Two records go in, and the difference between them is the point.
/// Appearing in mail is what the reaping harvests — it includes every
/// list the user never answered — so it is worth a little. Being chosen
/// from this list is the user answering the question the list asks, so it
/// is worth a lot, and three choices settle the matter.
///
/// Neither count is kept as individual uses, only as a total and a latest
/// date, so each total is weighted by how stale its date is: recent use
/// speaks for the whole count, and mail that has gone quiet for half a
/// year stops counting. Both then run into their cap along a curve that
/// flattens, so no address runs away with every list.
pub fn frecency_bonus(use_record: &UseRecord, now: i64) -> usize {
    let seen = weighted(use_record.seen_count, use_record.last_seen, now);
    let picked = weighted(use_record.picked_count, use_record.last_picked, now);
    saturating_bonus(seen, MAX_SEEN_BONUS, HALF_SEEN_AT)
        + saturating_bonus(picked, MAX_PICKED_BONUS, HALF_PICKED_AT)
}

/// A count discounted by how long ago it was last added to.
fn weighted(count: u64, last: i64, now: i64) -> usize {
    let weight = match (now - last).max(0) / DAY {
        0..=1 => 8,
        2..=7 => 4,
        8..=30 => 2,
        31..=180 => 1,
        _ => return 0,
    };
    // Beyond a few hundred the curve has flattened; the clamp only keeps
    // a pathological count out of the arithmetic.
    (count as usize).saturating_mul(weight).min(10_000)
}

/// `max * n / (n + half)` — nothing at zero, half the cap at `half`, and
/// approaching the cap without reaching it.
fn saturating_bonus(n: usize, max: usize, half: usize) -> usize {
    max * n / (n + half)
}

pub struct Completions {
    /// The matches, best first.
    items: Vec<Offer>,
    selected: usize,
}

impl Completions {
    /// The candidates matching `query`, best first: how well the label
    /// reads as what was typed, lifted by how much the address is used,
    /// and the shorter row first where those two leave a pair even — what
    /// was typed is a larger part of the shorter row, and the longer one
    /// is still within reach of the next character. `candidates` comes
    /// ranked, so a pair none of that separates keeps that order. None
    /// where the query is blank or nothing matches — there is no list to
    /// show.
    pub fn matching(query: &str, candidates: &[Candidate]) -> Option<Self> {
        if query.trim().is_empty() {
            return None;
        }
        let mut scored = candidates
            .iter()
            .enumerate()
            .filter_map(|(rank, candidate)| {
                let score = fuzzy_score(query, candidate.label())?;
                let length = candidate.label().chars().count();
                // Signed, so a bonus past the score keeps its margin: two
                // rows both lifted below zero are still told apart by how
                // far, not handed to the shorter label as a tie.
                Some((score as i64 - candidate.bonus as i64, length, rank))
            })
            .collect::<Vec<_>>();
        scored.sort();
        if scored.is_empty() {
            return None;
        }
        let items = scored
            .into_iter()
            .map(|(_, _, rank)| candidates[rank].offer.clone())
            .collect();
        Some(Completions { items, selected: 0 })
    }

    #[cfg(test)]
    pub fn labels(&self) -> Vec<&str> {
        self.items.iter().map(|offer| offer.label.as_str()).collect()
    }

    /// The row a press of Enter would take.
    #[cfg(test)]
    pub fn selection(&self) -> &Offer {
        &self.items[self.selected]
    }

    fn move_selection(&mut self, step: i64) {
        self.selected = choice_list::stepped(self.selected, step, self.items.len());
    }

    /// Enter and Tab take the selected address, Escape dismisses the
    /// list, and the arrows (or Ctrl-N/P) walk it. Everything else is the
    /// field's to type.
    pub fn key(&mut self, press: &KeyPress) -> CompletionAction {
        match press.named() {
            Some(NamedKey::Escape) => return CompletionAction::Cancel,
            Some(NamedKey::Enter) | Some(NamedKey::Tab) if !press.shift => {
                return CompletionAction::Accept(self.items[self.selected].clone());
            }
            Some(NamedKey::ArrowDown) => {
                self.move_selection(1);
                return CompletionAction::Changed;
            }
            Some(NamedKey::ArrowUp) => {
                self.move_selection(-1);
                return CompletionAction::Changed;
            }
            _ => {}
        }
        // The field is one line, so its Ctrl-N/P have nothing else to do
        // here; Ctrl-K stays the field's kill-to-end.
        if press.ctrl && !press.cmd && !press.alt && !press.shift {
            if press.key_is('n') {
                self.move_selection(1);
                return CompletionAction::Changed;
            }
            if press.key_is('p') {
                self.move_selection(-1);
                return CompletionAction::Changed;
            }
        }
        CompletionAction::Pass
    }

    fn visible_rows(&self) -> usize {
        self.items.len().min(MAX_VISIBLE)
    }

    /// The first row shown, keeping the selection in view.
    fn first_visible(&self) -> usize {
        choice_list::first_visible(self.selected, self.visible_rows())
    }

    /// The list's rect: as wide as the field it completes, hanging below
    /// it — or above, where the rows would fall off the window.
    fn frame(&self, anchor: Rect, window: Rect, m: &UiMetrics) -> Rect {
        let h = self.visible_rows() as f64 * m.row_height;
        let below = anchor.bottom();
        let y = if below + h <= window.bottom() {
            below
        } else {
            (anchor.y - h).max(window.y)
        };
        Rect { x: anchor.x, y, w: anchor.w, h }
    }

    /// A click inside the list: on a row it hands back that address.
    /// None for a click the list still owns (its border, a gap) — the
    /// caller decides what a click outside the frame means.
    pub fn click(
        &mut self,
        x: f64,
        y: f64,
        anchor: Rect,
        window: Rect,
        m: &UiMetrics,
    ) -> Option<Offer> {
        let frame = self.frame(anchor, window, m);
        if !frame.contains(x, y) {
            return None;
        }
        let row = choice_list::row_under(y, frame.y, m.row_height, self.first_visible());
        let chosen = self.items.get(row)?.clone();
        self.selected = row;
        Some(chosen)
    }

    /// True where the point is the list's rather than what it covers.
    pub fn contains(&self, x: f64, y: f64, anchor: Rect, window: Rect, m: &UiMetrics) -> bool {
        self.frame(anchor, window, m).contains(x, y)
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        anchor: Rect,
        window: Rect,
        style: &CompletionStyle,
    ) {
        let frame = self.frame(anchor, window, m);
        draw_outlined(canvas, frame, 1.0 * m.scale, style.splitter, style.pane_bg);
        let first = self.first_visible();
        for slot in 0..self.visible_rows() {
            let row = first + slot;
            let top = frame.y + slot as f64 * m.row_height;
            let row_rect = Rect { x: frame.x, y: top, w: frame.w, h: m.row_height };
            let selected = row == self.selected;
            if selected {
                canvas.fill_rect(row_rect, style.selected_bg);
            }
            let color = if selected { style.selected_text } else { style.text };
            let baseline = m.baseline_in(top, m.row_height);
            text.draw_text(
                canvas,
                &self.items[row].label,
                frame.x + m.pad,
                baseline,
                m.font_size,
                color,
                frame,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{metrics, press_with_ctrl as press};
    use winit::keyboard::Key;

    use super::*;

    /// Addresses nobody has used, so the text alone orders them.
    fn book() -> Vec<Candidate> {
        ["Ada Lovelace <ada@example.com>", "bob@shop.example", "Carol <carol@corp.example>"]
            .iter()
            .map(|label| Candidate::unused(label))
            .collect()
    }

    /// Two candidates a query hits identically, so only the book's order
    /// separates them.
    fn twins() -> Vec<Candidate> {
        ["zed@one.test", "zed@two.test"].iter().map(|l| Candidate::unused(l)).collect()
    }

    /// A fixed "now", and dates a given number of days before it.
    const NOW: i64 = 1_760_000_000;
    fn days_ago(days: i64) -> i64 {
        NOW - days * DAY
    }

    /// A record of appearing in mail, and one of being chosen here.
    fn seen(count: u64, last: i64) -> UseRecord {
        UseRecord { seen_count: count, last_seen: last, ..UseRecord::default() }
    }
    fn picked(count: u64, last: i64) -> UseRecord {
        UseRecord { picked_count: count, last_picked: last, ..UseRecord::default() }
    }

    /// The offer an unused candidate makes: it stands for itself, so the
    /// label is the address too.
    fn bare(label: &str) -> Offer {
        Offer {
            label: label.to_string(),
            text: label.to_string(),
            addr: label.to_string(),
        }
    }

    #[test]
    fn an_annotated_row_reads_its_note_but_writes_only_the_address() {
        let candidates = vec![Candidate::annotated(
            "Jane Doe <jane@example.com>".to_string(),
            "identity: work".to_string(),
            "jane@example.com".to_string(),
        )];
        let list = Completions::matching("work", &candidates).expect("the note matches");
        assert_eq!(list.labels(), ["Jane Doe <jane@example.com> (identity: work)"]);
        assert_eq!(list.items[0].text, "Jane Doe <jane@example.com>");
        // The address finds it too — the note is an addition to the row,
        // not a replacement for what it offers.
        assert!(Completions::matching("jane", &candidates).is_some());
    }

    #[test]
    fn a_name_or_an_address_part_finds_the_entry() {
        let book = book();
        assert_eq!(
            Completions::matching("lovelace", &book).unwrap().labels(),
            ["Ada Lovelace <ada@example.com>"]
        );
        assert_eq!(
            Completions::matching("shop", &book).unwrap().labels(),
            ["bob@shop.example"]
        );
        // A domain three of them share offers all three, closest first.
        assert_eq!(
            Completions::matching("example", &book).unwrap().labels(),
            [
                "bob@shop.example",
                "Carol <carol@corp.example>",
                "Ada Lovelace <ada@example.com>",
            ]
        );
    }

    #[test]
    fn appearing_in_mail_counts_and_stale_appearances_count_less() {
        let bonus = |count, days| {
            frecency_bonus(&seen(count, days_ago(days)), NOW)
        };
        // An address nobody has written to is lifted by nothing.
        assert_eq!(bonus(0, 0), 0);
        // The same handful of messages is worth less the older it is,
        // and past half a year it stops counting.
        let fading: Vec<usize> = [0, 7, 30, 180, 181].iter().map(|&d| bonus(4, d)).collect();
        assert_eq!(fading, vec![18, 12, 8, 4, 0]);
        // More messages at the same age is worth more.
        assert!(bonus(1, 0) < bonus(4, 0) && bonus(4, 0) < bonus(40, 0));
    }

    #[test]
    fn each_lift_is_bounded_by_its_own_cap() {
        // However heavily used, an address earns less than the cap — the
        // curve approaches it rather than reaching it.
        for count in [1, 10, 1_000, u64::MAX] {
            assert!(frecency_bonus(&seen(count, NOW), NOW) < MAX_SEEN_BONUS);
            assert!(frecency_bonus(&picked(count, NOW), NOW) < MAX_PICKED_BONUS);
        }
        assert_eq!(frecency_bonus(&seen(3, NOW), NOW), MAX_SEEN_BONUS / 2);
        assert_eq!(frecency_bonus(&picked(1, NOW), NOW), MAX_PICKED_BONUS / 2);
    }

    #[test]
    fn choosing_an_address_outweighs_merely_being_on_mail_with_it() {
        // A list that copies you daily against an address you have
        // chosen once. Appearing in mail is what arrives; choosing is
        // what you did, and it counts for more.
        let list = frecency_bonus(&seen(200, NOW), NOW);
        let chosen = frecency_bonus(&picked(1, NOW), NOW);
        assert!(chosen > list * 2);
    }

    #[test]
    fn a_few_choices_put_an_address_at_the_top_of_its_list() {
        // Three picks, the complaint that prompted this: the address is
        // fourth on the text alone and has to come first afterwards.
        let mut candidates: Vec<Candidate> = ["bo@a.test", "bo@b.test", "bo@c.test"]
            .iter()
            .map(|label| Candidate::unused(label))
            .collect();
        candidates.push(Candidate::new(
            "Bo Jansson <bo.jansson@some.longer.example.test>".into(),
            "bo.jansson@some.longer.example.test".into(),
            UseRecord::default(),
            NOW,
        ));
        let before = Completions::matching("bo", &candidates).unwrap();
        assert_eq!(before.labels().len(), 4);
        assert_eq!(before.labels()[3], "Bo Jansson <bo.jansson@some.longer.example.test>");

        candidates[3] = Candidate::new(
            "Bo Jansson <bo.jansson@some.longer.example.test>".into(),
            "bo.jansson@some.longer.example.test".into(),
            picked(3, NOW),
            NOW,
        );
        let after = Completions::matching("bo", &candidates).unwrap();
        assert_eq!(after.labels()[0], "Bo Jansson <bo.jansson@some.longer.example.test>");
    }

    #[test]
    fn a_bonus_larger_than_the_score_still_ranks_against_other_lifted_rows() {
        // The sender writes to their own address: the longest label in the
        // list, chosen many times. Its neighbours are shorter, matched
        // near the start, and each carries a small lift of its own —
        // enough to bring every score to or below zero. The margin, not
        // the label length, has to decide.
        let own = "Alexander Przemysław Kamiński <przemyslaw@example.com>";
        let candidates = vec![
            Candidate::new("przemyslaw+ph@example.com".into(), "a".into(), picked(2, NOW), NOW),
            Candidate::new("przemyslaw+pw@example.com".into(), "b".into(), picked(2, NOW), NOW),
            Candidate::new("przemyslaw.k@gmail.test".into(), "c".into(), seen(1000, NOW), NOW),
            Candidate::new(own.into(), "d".into(), UseRecord { seen_count: 9000, last_seen: NOW, picked_count: 3, last_picked: NOW }, NOW),
        ];
        let list = Completions::matching("prz", &candidates).unwrap();
        assert_eq!(list.labels()[0], own);
    }

    #[test]
    fn appearing_in_mail_does_not_lift_a_plainly_worse_match() {
        let candidates = vec![
            Candidate::unused("bob@shop.example"),
            Candidate::new(
                "Beatrice Ortega <beatrice@long.example.test>".into(),
                "beatrice@long.example.test".into(),
                seen(500, NOW),
                NOW,
            ),
        ];
        // The second is read as "bo" only by jumping most of a name. No
        // amount of *arriving* makes that the better reading — only
        // choosing it does, which is the point of the two caps.
        assert_eq!(
            Completions::matching("bo", &candidates).unwrap().labels()[0],
            "bob@shop.example"
        );
    }

    #[test]
    fn the_shorter_row_leads_two_the_query_reads_alike() {
        // Both are read the same way: the query is the whole address up
        // to the domain. The shorter row is more of what was typed, and
        // the longer one is what the next character still reaches.
        let candidates = ["zed@one.test", "zed@a-far-longer.test"]
            .iter()
            .map(|label| Candidate::unused(label))
            .collect::<Vec<_>>();
        let reversed: Vec<Candidate> = candidates.iter().rev().map(|c| Candidate::unused(c.label())).collect();
        for book in [candidates, reversed] {
            assert_eq!(
                Completions::matching("zed", &book).unwrap().labels()[0],
                "zed@one.test"
            );
        }
    }

    #[test]
    fn equally_good_matches_keep_the_books_ranking() {
        let twins = twins();
        assert_eq!(
            Completions::matching("zed", &twins).unwrap().labels(),
            ["zed@one.test", "zed@two.test"]
        );
        let reversed: Vec<Candidate> = twins.into_iter().rev().collect();
        assert_eq!(
            Completions::matching("zed", &reversed).unwrap().labels(),
            ["zed@two.test", "zed@one.test"]
        );
    }

    #[test]
    fn a_blank_or_unmatched_query_offers_no_list() {
        let book = book();
        assert!(Completions::matching("  ", &book).is_none());
        assert!(Completions::matching("zzz", &book).is_none());
    }

    #[test]
    fn enter_takes_the_selection_and_the_arrows_walk_it() {
        let twins = twins();
        let mut list = Completions::matching("zed", &twins).unwrap();
        let down = Key::Named(NamedKey::ArrowDown);
        assert_eq!(list.key(&press(&down, false)), CompletionAction::Changed);
        // The last row holds the selection rather than wrapping.
        assert_eq!(list.key(&press(&down, false)), CompletionAction::Changed);
        assert_eq!(list.selected, 1);

        let enter = Key::Named(NamedKey::Enter);
        assert_eq!(
            list.key(&press(&enter, false)),
            CompletionAction::Accept(bare("zed@two.test"))
        );
    }

    #[test]
    fn tab_accepts_and_escape_dismisses() {
        let book = book();
        let mut list = Completions::matching("lovelace", &book).unwrap();
        let tab = Key::Named(NamedKey::Tab);
        assert_eq!(
            list.key(&press(&tab, false)),
            CompletionAction::Accept(bare("Ada Lovelace <ada@example.com>"))
        );
        // Shift-Tab is the form's, not the list's.
        let shift_tab = KeyPress { shift: true, ..press(&tab, false) };
        assert_eq!(list.key(&shift_tab), CompletionAction::Pass);

        let escape = Key::Named(NamedKey::Escape);
        assert_eq!(list.key(&press(&escape, false)), CompletionAction::Cancel);
    }

    #[test]
    fn typing_keys_are_left_to_the_field() {
        let book = book();
        let mut list = Completions::matching("ada", &book).unwrap();
        let a = Key::Character("a".into());
        assert_eq!(list.key(&press(&a, false)), CompletionAction::Pass);
        // Ctrl-P walks the list; Ctrl-K is still the field's kill.
        let p = Key::Character("p".into());
        let k = Key::Character("k".into());
        assert_eq!(list.key(&press(&p, true)), CompletionAction::Changed);
        assert_eq!(list.key(&press(&k, true)), CompletionAction::Pass);
    }

    #[test]
    fn the_list_hangs_below_the_field_and_flips_up_at_the_bottom() {
        let m = metrics();
        let twins = twins();
        let list = Completions::matching("zed", &twins).unwrap();
        let window = Rect { x: 0.0, y: 0.0, w: 600.0, h: 400.0 };
        let field = Rect { x: 40.0, y: 30.0, w: 300.0, h: 26.0 };
        let frame = list.frame(field, window, &m);
        assert_eq!((frame.x, frame.y, frame.w, frame.h), (40.0, 56.0, 300.0, 44.0));

        // A field near the bottom edge puts its rows above itself.
        let low = Rect { y: 370.0, ..field };
        assert_eq!(list.frame(low, window, &m).y, 326.0);
    }

    #[test]
    fn a_click_on_a_row_takes_that_address() {
        let m = metrics();
        let twins = twins();
        let mut list = Completions::matching("zed", &twins).unwrap();
        let window = Rect { x: 0.0, y: 0.0, w: 600.0, h: 400.0 };
        let field = Rect { x: 40.0, y: 30.0, w: 300.0, h: 26.0 };
        // Rows start at 56; the second one runs from 78.
        assert_eq!(
            list.click(100.0, 80.0, field, window, &m),
            Some(bare("zed@two.test"))
        );
        assert_eq!(list.click(100.0, 10.0, field, window, &m), None);
        assert!(!list.contains(100.0, 10.0, field, window, &m));
        assert!(list.contains(100.0, 80.0, field, window, &m));
    }
}
