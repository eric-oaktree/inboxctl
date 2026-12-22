use super::*;

/// A code one message gave up, on its way to the system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundCode {
    /// The message it was read out of. Two programs reading the same
    /// message, or the message being opened after it arrived, must not
    /// post the same code twice.
    pub id: i64,
    /// Who the mail is from, as the notification names it.
    pub from: String,
    pub code: crate::rules::message_actions::VerificationCode,
}

/// What the verification-code worker is asked.
pub(crate) enum CodeCommand {
    /// The ruleset the scans that follow read action programs out of.
    Rules(DisplayRules),
    /// Mail has been stored: look at what is new.
    Scan,
}

/// How many newly stored messages one scan hands to the action programs.
/// A first sync stores a mailbox at once, and running every reader
/// program over that backlog would be a fork storm for codes that expired
/// long ago. Anything past this in one batch is mail, not a code on its
/// way to a browser.
pub(crate) const CODE_SCAN_MAX: usize = 32;

/// Reads the messages stored since the last look and hands what their
/// action programs found to the system.
///
/// This is the half of the contract the reader never opens: a code is
/// only useful while the browser is still asking for it, which is well
/// before the message is read. The rules pick the programs the same way
/// they do for an opened message; only `code` is taken from what they
/// answer, since nothing is drawn for a message nobody is looking at.
pub(crate) fn spawn_code_worker(proxy: EventLoopProxy<UserEvent>) -> mpsc::Sender<CodeCommand> {
    spawn_worker("verification-codes", move |receiver: mpsc::Receiver<CodeCommand>| {
        let store = read_only_store();
        let mut rules = DisplayRules::default();
        // What was stored before the window opened is not new mail, so
        // the first scan only writes this down.
        let mut watermark: Option<i64> = None;
        while let Ok(command) = receiver.recv() {
            let mut scan = false;
            let mut absorb = |command| match command {
                CodeCommand::Rules(newer) => rules = newer,
                CodeCommand::Scan => scan = true,
            };
            absorb(command);
            // Progress arrives once per downloaded batch; one look
            // covers every batch that queued up behind it.
            while let Ok(newer) = receiver.try_recv() {
                absorb(newer);
            }
            if !scan {
                continue;
            }
            let store = match &store {
                Ok(store) => store,
                Err(error) => {
                    crate::debug_log!("{}", crate::labels::diagnostics::warning_codes_not_offered(error));
                    continue;
                }
            };
            if let Err(error) = scan_for_codes(store, &rules, &mut watermark, &proxy) {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_codes_not_offered(&error));
            }
        }
    })
}

/// One look at what is new. `watermark` is the highest id already looked
/// at; it moves to the newest stored id whether or not anything was asked
/// of a program, so a quiet ruleset or a big first sync leaves no backlog
/// for a later edit of the rules to walk into.
pub(crate) fn scan_for_codes(
    store: &EmailStore,
    rules: &DisplayRules,
    watermark: &mut Option<i64>,
    proxy: &EventLoopProxy<UserEvent>,
) -> Result<(), String> {
    let newest = store.newest_message_id().map_err(|error| error.to_string())?;
    let Some(after) = watermark.replace(newest) else { return Ok(()) };
    if rules.is_empty() {
        return Ok(());
    }
    let ids = store.message_ids_after(after, CODE_SCAN_MAX).map_err(|error| error.to_string())?;
    if ids.is_empty() {
        return Ok(());
    }
    let rewrites = rules
        .evaluate(store, &ids, chrono::Utc::now().timestamp(), &[])
        .map_err(|error| error.to_string())?;
    // Only a rule naming a program needs the directory; `code` alone reads
    // the message without one.
    let directory = crate::rules::message_actions::actions_dir_path().map_err(|error| error.to_string());
    // Nothing is waiting on these: a program is given its ten seconds and
    // the next message waits its turn.
    let cancel = || false;
    for id in ids {
        let Some(rewrite) = rewrites.get(&id) else { continue };
        let names = rewrite.actions();
        if names.is_empty() && !rewrite.code {
            continue;
        }
        let message = match store.get_message(id) {
            Ok(Some(message)) => message,
            Ok(None) => continue,
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_codes_not_offered(&error));
                continue;
            }
        };
        // A program the reader wrote for this sender knows it better than a
        // pattern does, so what a program answers is taken first and the
        // message is read only when none answered with a code.
        let mut codes = Vec::new();
        if !names.is_empty() {
            let request = directory
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|directory| Ok((directory, action_request_with(store, &message)?)));
            match request {
                Ok((directory, Some(request))) => {
                    let found =
                        crate::rules::message_actions::run_actions(names, directory, &request, &cancel);
                    for note in found.notes {
                        crate::debug_log!("{}", crate::labels::diagnostics::warning_codes_not_offered(&note));
                    }
                    codes = found.codes;
                }
                Ok((_, None)) => {}
                Err(error) => {
                    crate::debug_log!("{}", crate::labels::diagnostics::warning_codes_not_offered(&error));
                }
            }
        }
        if codes.is_empty() && rewrite.code {
            codes.extend(crate::content::code_detect::detect(&crate::content::code_detect::Mail {
                subject: &message.subject,
                from_addr: &message.from_addr,
                body_text: message.body_text.as_deref().unwrap_or_default(),
                body_html: message.body_html.as_deref(),
            }));
        }
        let from = message.from_name.clone().unwrap_or_else(|| message.from_addr.clone());
        for code in codes {
            let event =
                UserEvent::VerificationCode(Box::new(FoundCode { id, from: from.clone(), code }));
            if proxy.send_event(event).is_err() {
                return Ok(());
            }
        }
    }
    Ok(())
}
