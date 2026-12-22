//! What the window says about each account's synchronization: the first
//! pass while it runs, the time of the last one that finished, and the
//! error the client reported when one failed.
//!
//! A window with an empty store and no word about a pass looks exactly like
//! a window with an empty mailbox, and a refused password looks like a quiet
//! night's mail. This keeps one [`SyncStage`] per account, picks the one
//! worth showing when several accounts differ, and writes it as a line.
//!
//! Stages arrive on the event loop's existing path. Connecting,
//! authenticating and idle are reported once per pass; downloading is read
//! off the throttled progress summary the worker already sends, so a frame
//! never pays per message.

use chrono::{DateTime, Local};

use crate::sync::{SyncScope, SyncStage};

use super::super::draw::{Canvas, Rect};
use super::super::font::TextRenderer;
use super::super::theme::{palette, paper};
use super::UiMetrics;
use crate::labels::sync as lb;

/// One account's synchronization as the window last heard it.
///
/// Two passes read an account at once, so two stages are held. `latest` is
/// the one a reader waits on; `backfill` is the walk down through older
/// mail, which can run for hours and must not be what the line reports while
/// something is happening in the other.
#[derive(Debug, Clone)]
pub struct AccountSync {
    pub account: String,
    pub latest: SyncStage,
    pub backfill: SyncStage,
    /// When a pass last finished for this account, in local time. `None`
    /// until the first one does.
    pub last_success: Option<DateTime<Local>>,
    /// Whether the store already holds mail for this account. An account
    /// that does is past its first synchronization, and its passes are
    /// routine: nobody is waiting on them, so they are not written where
    /// the rows would be.
    pub established: bool,
    /// The last failure and the pass that hit it, held until that pass
    /// gets through again. The worker reconnects every few seconds, and a
    /// failure that cleared on each attempt would blink the strip that
    /// reports it in and out of the window.
    pub failure: Option<(SyncScope, String)>,
}

/// How urgent a stage is. A failure outranks a running pass, and a running
/// pass outranks a finished one, so one line can stand for several accounts
/// without hiding the account in trouble.
fn rank_of(stage: &SyncStage) -> u8 {
    match stage {
        SyncStage::Failed(_) => 4,
        SyncStage::Downloading { .. } => 3,
        SyncStage::Connecting | SyncStage::Authenticating => 2,
        SyncStage::Idle => 1,
    }
}

impl AccountSync {
    /// The stage this account's line is about, and which pass it came from.
    ///
    /// The latest pass wins a tie: it is the one carrying what the reader
    /// asked for, and its "connecting" says more about whether mail is
    /// arriving than the backfill's does.
    pub fn showing(&self) -> (SyncScope, &SyncStage) {
        if rank_of(&self.backfill) > rank_of(&self.latest) {
            (SyncScope::Backfill, &self.backfill)
        } else {
            (SyncScope::Latest, &self.latest)
        }
    }

    fn rank(&self) -> u8 {
        rank_of(self.showing().1)
    }

    /// Whether this account is between the start of a pass and its end.
    pub fn running(&self) -> bool {
        matches!(
            self.showing().1,
            SyncStage::Connecting | SyncStage::Authenticating | SyncStage::Downloading { .. }
        )
    }

    /// Whether this account has something to say in place of an empty list:
    /// a failure, or a first synchronization the reader is waiting on.
    fn worth_an_empty_list(&self) -> bool {
        self.failed() || (self.running() && !self.established)
    }

    /// Whether the last thing heard from this account was a failure.
    pub fn failed(&self) -> bool {
        matches!(self.showing().1, SyncStage::Failed(_))
    }

    /// The stage alone, without the account it belongs to.
    pub fn stage_label(&self, clock_format: &str) -> String {
        let (scope, stage) = self.showing();
        match stage {
            SyncStage::Connecting => "connecting".to_string(),
            SyncStage::Authenticating => "authenticating".to_string(),
            SyncStage::Downloading { folders_done, folders, messages } => {
                let folder = (folders_done + 1).min((*folders).max(1));
                // Saying which pass is running is what keeps an hours-long
                // walk through old mail from reading as a stalled inbox.
                let mut label = match scope {
                    SyncScope::Latest => String::new(),
                    SyncScope::Backfill => lb::OLDER_MAIL.to_string(),
                };
                label.push_str(&lb::folder_of(folder, (*folders).max(1)));
                if *messages > 0 {
                    label.push_str(&lb::messages(messages));
                }
                label
            }
            SyncStage::Idle => match self.last_success {
                Some(at) => lb::last_sync(at.format(clock_format)),
                None => lb::NO_MESSAGES.to_string(),
            },
            SyncStage::Failed(reason) => reason.clone(),
        }
    }

    /// The stage with the account named ahead of it.
    pub fn label(&self, clock_format: &str) -> String {
        format!("{}: {}", self.account, self.stage_label(clock_format))
    }
}

/// The time format the sync lines write a last-success time in. Short, and
/// unlike the title bar's clock it is not configurable: the line is about
/// the pass, not about the time of day.
pub const TIME_FORMAT: &str = "%H:%M";

/// Every configured account's synchronization state, newest report wins.
#[derive(Debug, Default, Clone)]
pub struct SyncStatuses {
    accounts: Vec<AccountSync>,
    /// Why the last letter the outbox tried did not go, written for the
    /// strip. Held until a letter goes.
    send_failure: Option<String>,
}

impl SyncStatuses {
    pub fn new() -> Self {
        SyncStatuses::default()
    }

    /// Records where an account has got to. `at` is the moment the report
    /// arrived; reaching [`SyncStage::Idle`] stamps it as the last success.
    pub fn note(
        &mut self,
        account: &str,
        scope: SyncScope,
        stage: SyncStage,
        at: DateTime<Local>,
    ) {
        // Only the pass that keeps up with the server stamps a success: a
        // backfill reaching the bottom of the mailbox says nothing about
        // whether the account was reached a moment ago.
        let finished = scope == SyncScope::Latest && stage == SyncStage::Idle;
        let held = match self.accounts.iter_mut().find(|held| held.account == account) {
            Some(held) => held,
            None => {
                self.accounts.push(AccountSync {
                    account: account.to_string(),
                    latest: SyncStage::Idle,
                    backfill: SyncStage::Idle,
                    last_success: None,
                    established: false,
                    failure: None,
                });
                self.accounts.last_mut().expect(lb::JUST_PUSHED)
            }
        };
        match &stage {
            SyncStage::Failed(reason) => held.failure = Some((scope, reason.clone())),
            // Mail coming in, or a pass at its end, is the failed pass
            // getting through. Connecting and authenticating are not yet.
            SyncStage::Downloading { .. } | SyncStage::Idle => {
                if held.failure.as_ref().is_some_and(|(failed, _)| *failed == scope) {
                    held.failure = None;
                }
            }
            SyncStage::Connecting | SyncStage::Authenticating => {}
        }
        match scope {
            SyncScope::Latest => held.latest = stage,
            SyncScope::Backfill => held.backfill = stage,
        }
        if finished {
            held.last_success = Some(at);
        }
    }

    /// Marks the accounts that already hold mail, which the window reads off
    /// the store when it opens and whenever the account set changes. Every
    /// other account is taken to be on its first pass.
    pub fn mark_established(&mut self, accounts: &[String]) {
        for held in self.accounts.iter_mut() {
            held.established = accounts.iter().any(|name| name == &held.account);
        }
        for name in accounts {
            if self.accounts.iter().any(|held| &held.account == name) {
                continue;
            }
            self.accounts.push(AccountSync {
                account: name.clone(),
                latest: SyncStage::Idle,
                backfill: SyncStage::Idle,
                last_success: None,
                established: true,
                failure: None,
            });
        }
    }

    /// Drops every account not in `configured`. A settings apply can retire
    /// an account, and its last stage would otherwise stay on screen.
    pub fn retain_accounts(&mut self, configured: &[String]) {
        self.accounts
            .retain(|held| configured.iter().any(|name| name == &held.account));
    }

    /// The account whose stage the window shows when only one line fits.
    #[cfg(test)]
    pub fn foremost(&self) -> Option<&AccountSync> {
        self.accounts.iter().max_by_key(|held| held.rank())
    }

    /// The strip the window draws over the message list while an account
    /// cannot sync, or `None` when every account is getting through.
    ///
    /// Only a failure is written there. A pass reports its folder and
    /// message counts several times a second, and a strip that rewrites
    /// itself that often while the reader is working the list is movement
    /// with nothing to read in it. The progress is still on screen where it
    /// answers a question: the empty list's line, via
    /// [`SyncStatuses::empty_note`]. A failure gets a strip of its own,
    /// because a note in the title bar was dropped whenever the reason was
    /// longer than the bar had room for, and the mail just stopped.
    pub fn failure_banner(&self) -> Option<String> {
        // A letter that did not go comes first: the composer that could
        // have said so is already closed.
        if let Some(failure) = &self.send_failure {
            return Some(failure.clone());
        }
        let mut failed = self.accounts.iter().filter_map(|held| {
            held.failure.as_ref().map(|(_, reason)| (held.account.as_str(), reason.as_str()))
        });
        let (account, reason) = failed.next()?;
        let others = failed.count();
        Some(lb::cant_sync(account, reason, others))
    }

    /// Records a letter that did not go, as the strip should say it.
    pub fn note_send_failed(&mut self, line: String) {
        self.send_failure = Some(line);
    }

    /// A letter went: the outbox is getting through again.
    pub fn note_sent(&mut self) {
        self.send_failure = None;
    }

    /// The line an empty message list draws in place of its rows. A pass
    /// that has committed nothing yet says so; a failure says what failed
    /// and stays until a pass succeeds.
    pub fn empty_note(&self) -> String {
        match self.reporting() {
            Some(held) => held.label(TIME_FORMAT),
            None => lb::NO_MESSAGES.to_string(),
        }
    }

    /// The account the empty list speaks for: the most urgent of those with
    /// something to say there. An account whose mail is already stored is
    /// not one of them, however far into a pass it is — the list is empty
    /// because of what the reader asked for, not because of the pass.
    fn reporting(&self) -> Option<&AccountSync> {
        self.accounts
            .iter()
            .filter(|held| held.worth_an_empty_list())
            .max_by_key(|held| held.rank())
    }

    /// Whether [`SyncStatuses::empty_note`] is reporting trouble rather than
    /// an empty view, which decides the color it is drawn in.
    pub fn empty_note_failed(&self) -> bool {
        self.reporting().is_some_and(AccountSync::failed)
    }
}

/// Fills `rect` in the theme's red and writes `note` on it. The text is
/// clipped to the strip: the start of the reason names what went wrong, and
/// the full line is in the debug window.
pub fn draw_failure_banner(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    rect: Rect,
    note: &str,
) {
    canvas.fill_rect(rect, palette().red);
    text.draw_text(
        canvas,
        note,
        rect.x + m.pad,
        m.baseline_in(rect.y, rect.h),
        m.font_size,
        paper().bg,
        rect,
    );
}

/// Writes a status line at the top of a pane's content area, where the rows
/// of an empty list would start.
pub fn draw_pane_note(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    content: Rect,
    note: &str,
    failed: bool,
) {
    let paper = paper();
    let color = if failed { palette().red } else { paper.dim_text };
    let baseline = content.y + m.row_height / 2.0 + m.ascent / 2.0;
    text.draw_text(
        canvas,
        note,
        content.x + m.pad,
        baseline,
        m.font_size,
        color,
        content,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(hour: u32, minute: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 3, 4, hour, minute, 0)
            .single()
            .expect("a real local time")
    }

    fn downloading(folders_done: usize, folders: usize, messages: usize) -> SyncStage {
        SyncStage::Downloading { folders_done, folders, messages }
    }

    #[test]
    fn an_empty_view_with_no_account_reported_says_the_view_is_empty() {
        let statuses = SyncStatuses::new();
        assert_eq!(statuses.empty_note(), lb::NO_MESSAGES);
        assert!(!statuses.empty_note_failed());
        assert_eq!(statuses.failure_banner(), None);
    }

    #[test]
    fn a_first_pass_replaces_the_empty_view_line() {
        let mut statuses = SyncStatuses::new();
        statuses.note("work", SyncScope::Latest, SyncStage::Connecting, at(9, 0));
        let connecting = statuses.empty_note();
        assert_ne!(connecting, lb::NO_MESSAGES);
        assert!(connecting.contains("work"));
        assert!(!statuses.empty_note_failed());

        statuses.note("work", SyncScope::Latest, downloading(1, 4, 120), at(9, 0));
        let progress = statuses.empty_note();
        assert!(progress.contains('2') && progress.contains('4'), "{progress}");
        assert!(progress.contains("120"), "{progress}");
    }

    /// The complaint this rule answers: an account whose mail has been on
    /// disk for months walks its folders every poll, and an empty list —
    /// empty because of the query written above it — read as a first sync.
    #[test]
    fn an_established_accounts_pass_is_not_written_where_the_rows_would_be() {
        let mut statuses = SyncStatuses::new();
        statuses.mark_established(&["work".to_string()]);
        statuses.note("work", SyncScope::Latest, downloading(21, 23, 4), at(9, 0));
        assert_eq!(statuses.empty_note(), lb::NO_MESSAGES);

        statuses.note("work", SyncScope::Latest, SyncStage::Connecting, at(9, 1));
        assert_eq!(statuses.empty_note(), lb::NO_MESSAGES);

        statuses.note("work", SyncScope::Backfill, downloading(2, 23, 900), at(9, 2));
        assert_eq!(statuses.empty_note(), lb::NO_MESSAGES);
    }

    /// A failure is the one thing an established account still says there:
    /// nothing else on screen explains why the mail stopped.
    /// The composer is gone by the time a letter fails, so the strip is
    /// where the reader hears of it, until a letter goes.
    #[test]
    fn a_failed_send_holds_the_strip_until_a_letter_goes() {
        let mut statuses = SyncStatuses::new();
        let reason = "connection refused";
        statuses.note_send_failed(lb::send_retrying(reason));
        assert!(statuses.failure_banner().is_some_and(|banner| banner.contains(reason)));
        // A sync failure beside it does not hide the letter.
        statuses.note("work", SyncScope::Latest, SyncStage::Failed("timeout".into()), at(9, 0));
        assert!(statuses.failure_banner().is_some_and(|banner| banner.contains(reason)));
        statuses.note_sent();
        assert!(statuses.failure_banner().is_some_and(|banner| !banner.contains(reason)));
    }

    #[test]
    fn an_established_account_still_reports_a_failure() {
        let mut statuses = SyncStatuses::new();
        statuses.mark_established(&["work".to_string()]);
        statuses.note("work", SyncScope::Latest, SyncStage::Failed("connection refused".into()), at(9, 0));
        assert!(statuses.empty_note().contains("connection refused"));
        assert!(statuses.empty_note_failed());
    }

    /// The account just added is the one the reader is waiting on, however
    /// busy the settled accounts beside it are.
    #[test]
    fn a_new_account_is_reported_past_an_established_one_that_outranks_it() {
        let mut statuses = SyncStatuses::new();
        statuses.mark_established(&["work".to_string()]);
        statuses.note("work", SyncScope::Latest, downloading(1, 9, 300), at(9, 0));
        statuses.note("added", SyncScope::Latest, SyncStage::Connecting, at(9, 0));

        let note = statuses.empty_note();
        assert!(note.contains("added"), "{note}");
        assert!(!note.contains("work"), "{note}");
    }

    /// An account emptied of its mail — or one the store lost — is on a
    /// first pass again, and says so.
    #[test]
    fn an_account_dropped_from_the_stored_set_reports_its_pass_again() {
        let mut statuses = SyncStatuses::new();
        statuses.mark_established(&["work".to_string()]);
        statuses.note("work", SyncScope::Latest, downloading(1, 3, 0), at(9, 0));
        assert_eq!(statuses.empty_note(), lb::NO_MESSAGES);

        statuses.mark_established(&[]);
        assert!(statuses.empty_note().contains("work"));
    }

    #[test]
    fn a_finished_pass_leaves_the_empty_view_line_alone() {
        let mut statuses = SyncStatuses::new();
        statuses.note("work", SyncScope::Latest, downloading(0, 2, 3), at(9, 0));
        statuses.note("work", SyncScope::Latest, SyncStage::Idle, at(9, 5));
        assert_eq!(statuses.empty_note(), lb::NO_MESSAGES);
        assert_eq!(statuses.failure_banner(), None);
    }

    /// The strip sits over the list the reader is working. A pass rewriting
    /// it several times a second is movement in the corner of the eye with
    /// nothing to act on, so only a failure puts it up.
    #[test]
    fn a_running_pass_puts_up_no_strip() {
        let mut statuses = SyncStatuses::new();
        statuses.note("work", SyncScope::Latest, SyncStage::Connecting, at(9, 0));
        assert_eq!(statuses.failure_banner(), None);

        statuses.note("work", SyncScope::Latest, SyncStage::Authenticating, at(9, 0));
        assert_eq!(statuses.failure_banner(), None);

        statuses.note("work", SyncScope::Latest, downloading(20, 23, 4), at(9, 0));
        assert_eq!(statuses.failure_banner(), None);

        // The same pass still answers for an empty list, where the reader is
        // waiting on it and has nothing else to look at.
        let note = statuses.empty_note();
        assert!(note.contains("21") && note.contains("23"), "{note}");
    }

    #[test]
    fn a_finished_pass_is_stamped_and_read_back_in_the_stage_line() {
        let mut statuses = SyncStatuses::new();
        statuses.note("work", SyncScope::Latest, SyncStage::Idle, at(14, 32));
        let held = statuses.foremost().expect("the account was reported");
        assert_eq!(held.last_success, Some(at(14, 32)));
        assert!(held.stage_label(TIME_FORMAT).contains("14:32"));
    }

    #[test]
    fn a_later_pass_moves_the_last_success_forward() {
        let mut statuses = SyncStatuses::new();
        statuses.note("work", SyncScope::Latest, SyncStage::Idle, at(9, 0));
        statuses.note("work", SyncScope::Latest, SyncStage::Connecting, at(9, 30));
        assert_eq!(
            statuses.foremost().and_then(|held| held.last_success),
            Some(at(9, 0)),
            "a running pass must not clear the time the last one finished"
        );
        statuses.note("work", SyncScope::Latest, SyncStage::Idle, at(9, 31));
        assert_eq!(
            statuses.foremost().and_then(|held| held.last_success),
            Some(at(9, 31))
        );
    }

    #[test]
    fn a_failure_carries_what_the_client_reported_and_stays() {
        let mut statuses = SyncStatuses::new();
        statuses.note("work", SyncScope::Latest, SyncStage::Failed("AUTHENTICATE refused".into()), at(9, 0));
        assert!(statuses.empty_note().contains("AUTHENTICATE refused"));
        assert!(statuses.empty_note_failed());
        assert!(statuses
            .failure_banner()
            .is_some_and(|note| note.contains("AUTHENTICATE refused")));

        // A pass that starts again has not succeeded yet, but the account is
        // no longer reporting the failure it last hit.
        statuses.note("work", SyncScope::Latest, SyncStage::Connecting, at(9, 1));
        assert!(!statuses.empty_note_failed());
    }

    /// The worker reconnects every few seconds after a failure. The strip
    /// stays through the attempts and goes only when the failed pass gets
    /// through, so it does not blink in and out of the window.
    #[test]
    fn the_strip_stays_through_reconnects_and_goes_when_the_pass_gets_through() {
        let reason = "credential command exited with status 1";
        let mut statuses = SyncStatuses::new();
        statuses.note("work", SyncScope::Latest, SyncStage::Failed(reason.into()), at(9, 0));
        for stage in [SyncStage::Connecting, SyncStage::Authenticating] {
            statuses.note("work", SyncScope::Latest, stage, at(9, 1));
            assert!(statuses.failure_banner().is_some_and(|note| note.contains(reason)));
        }
        // The other pass getting through says nothing about this one.
        statuses.note("work", SyncScope::Backfill, SyncStage::Idle, at(9, 2));
        assert!(statuses.failure_banner().is_some());

        statuses.note("work", SyncScope::Latest, downloading(0, 3, 0), at(9, 3));
        assert_eq!(statuses.failure_banner(), None);

        statuses.note("work", SyncScope::Latest, SyncStage::Failed(reason.into()), at(9, 4));
        statuses.note("work", SyncScope::Latest, SyncStage::Idle, at(9, 5));
        assert_eq!(statuses.failure_banner(), None);
    }

    /// One strip stands for every failing account: it names the first and
    /// counts the rest, so a second account in trouble is not hidden.
    #[test]
    fn the_strip_names_one_failing_account_and_counts_the_others() {
        let mut statuses = SyncStatuses::new();
        statuses.note("home", SyncScope::Latest, SyncStage::Idle, at(9, 0));
        statuses.note("work", SyncScope::Latest, SyncStage::Failed("refused".into()), at(9, 0));
        let one = statuses.failure_banner().expect("work failed");
        assert_eq!(one, lb::cant_sync("work", "refused", 0));

        statuses.note("club", SyncScope::Backfill, SyncStage::Failed("reset".into()), at(9, 0));
        let two = statuses.failure_banner().expect("two failed");
        assert_eq!(two, lb::cant_sync("work", "refused", 1));

        statuses.retain_accounts(&["home".to_string()]);
        assert_eq!(statuses.failure_banner(), None);
    }

    #[test]
    fn a_failing_account_outranks_a_quiet_one() {
        let mut statuses = SyncStatuses::new();
        statuses.note("quiet", SyncScope::Latest, SyncStage::Idle, at(9, 0));
        statuses.note("broken", SyncScope::Latest, SyncStage::Failed("connection refused".into()), at(9, 0));
        statuses.note("busy", SyncScope::Latest, downloading(0, 3, 10), at(9, 0));
        assert_eq!(
            statuses.foremost().map(|held| held.account.as_str()),
            Some("broken")
        );
    }

    #[test]
    fn a_running_account_outranks_a_quiet_one() {
        let mut statuses = SyncStatuses::new();
        statuses.note("quiet", SyncScope::Latest, SyncStage::Idle, at(9, 0));
        statuses.note("busy", SyncScope::Latest, SyncStage::Authenticating, at(9, 0));
        assert_eq!(
            statuses.foremost().map(|held| held.account.as_str()),
            Some("busy")
        );
    }

    #[test]
    fn folder_counts_are_one_based_and_never_run_past_the_total() {
        let mut statuses = SyncStatuses::new();
        statuses.note("work", SyncScope::Latest, downloading(0, 3, 0), at(9, 0));
        let first = statuses.foremost().expect("reported").stage_label(TIME_FORMAT);
        statuses.note("work", SyncScope::Latest, downloading(3, 3, 0), at(9, 0));
        let last = statuses.foremost().expect("reported").stage_label(TIME_FORMAT);
        assert!(first.starts_with("folder 1 of 3"), "{first}");
        assert!(last.starts_with("folder 3 of 3"), "{last}");
    }

    #[test]
    fn a_downloading_stage_reads_off_a_progress_summary() {
        let summary = crate::sync::SyncSummary {
            folders: 5,
            folders_done: 2,
            new_messages: 41,
            ..crate::sync::SyncSummary::default()
        };
        assert_eq!(SyncStage::downloading(summary), downloading(2, 5, 41));
    }

    #[test]
    fn a_retired_account_stops_being_reported() {
        let mut statuses = SyncStatuses::new();
        statuses.note("gone", SyncScope::Latest, SyncStage::Failed("connection refused".into()), at(9, 0));
        statuses.note("kept", SyncScope::Latest, SyncStage::Idle, at(9, 0));
        statuses.retain_accounts(&["kept".to_string()]);
        assert_eq!(
            statuses.foremost().map(|held| held.account.as_str()),
            Some("kept")
        );
        assert!(!statuses.empty_note_failed());
    }

    /// While the backfill pass walks down through old mail, the line says
    /// which pass it is: an hours-long download of mail from years ago must
    /// not read as an inbox that has stalled.
    #[test]
    fn the_backfill_pass_is_named_in_the_line_it_reports() {
        let mut statuses = SyncStatuses::new();
        statuses.note("work", SyncScope::Latest, SyncStage::Idle, at(9, 0));
        statuses.note("work", SyncScope::Backfill, downloading(2, 17, 2200), at(9, 1));

        let note = statuses.empty_note();
        assert!(note.contains("older mail"), "{note}");
        assert!(note.contains('3') && note.contains("17"), "{note}");
        assert!(note.contains("2200"), "{note}");
    }

    /// The two passes run at once, and the one the reader is waiting on is
    /// the one the line is about.
    #[test]
    fn a_running_latest_pass_is_reported_over_a_running_backfill() {
        let mut statuses = SyncStatuses::new();
        statuses.note("work", SyncScope::Backfill, downloading(2, 17, 2200), at(9, 0));
        statuses.note("work", SyncScope::Latest, downloading(0, 17, 4), at(9, 1));

        let note = statuses.empty_note();
        assert!(!note.contains("older mail"), "{note}");
        assert!(note.contains('4'), "{note}");
    }

    /// A backfill that cannot reach the server is still trouble worth
    /// reporting, even while the latest pass is quiet.
    #[test]
    fn a_failed_backfill_is_reported_while_the_latest_pass_is_quiet() {
        let mut statuses = SyncStatuses::new();
        statuses.note("work", SyncScope::Latest, SyncStage::Idle, at(9, 0));
        statuses.note(
            "work",
            SyncScope::Backfill,
            SyncStage::Failed("connection reset".into()),
            at(9, 1),
        );

        assert!(statuses.empty_note_failed());
        assert!(statuses.empty_note().contains("connection reset"));
    }

    /// Reaching the bottom of the mailbox is not the same as having reached
    /// the server: only the pass that keeps up with it stamps a success.
    #[test]
    fn a_finished_backfill_stamps_no_last_success() {
        let mut statuses = SyncStatuses::new();
        statuses.note("work", SyncScope::Backfill, downloading(0, 2, 9), at(9, 0));
        statuses.note("work", SyncScope::Backfill, SyncStage::Idle, at(9, 5));

        let held = statuses.foremost().expect("the account was reported");
        assert_eq!(held.last_success, None);
    }
}
