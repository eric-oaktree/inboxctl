//! Everything that reaches the event loop from another thread.

use super::*;

pub(crate) enum UserEvent {
    SearchFinished(SearchResult),
    CollectionFinished(CollectionResult),
    /// The folder tree and its counts, read ahead of the rows of the same
    /// refresh.
    /// `epoch` is the count epoch the refresh was asked for in: a counter
    /// delta applied since may or may not be in these numbers.
    SidebarRefreshed { epoch: u64, sidebar: Result<SidebarData, String> },
    MessageFinished(Box<MessageResult>),
    /// SQLite has the flag write; the server push may still be running.
    /// `counts` is how far the write moved the sidebar counters, `None`
    /// when that is not known and the sidebar has to be counted again.
    MarkCommitted { result: Result<(), String>, counts: Option<crate::rules::badge::CountDelta> },
    MarkFinished(Result<(), String>),
    /// A rules pass is over. `counts` as for `MarkCommitted`.
    RulesApplied { result: Result<(), String>, counts: Option<crate::rules::badge::CountDelta> },
    /// One chunk of a whole-store pass has committed. The rows it covered
    /// are classified; the ones after it are not yet.
    RulesProgress { done: usize, total: usize },
    /// The Dock badge the display-rule `dot`/`count` rules currently ask for.
    BadgeComputed(Badge),
    /// How the display rules restyle the loaded rows.
    RewritesComputed(RewriteResult),
    /// The buttons a message's action programs offered.
    MessageActionsComputed(ActionsResult),
    /// What a pressed button's command printed.
    ActionCommandFinished(ActionCommandResult),
    /// A verification code an action program read out of a message that
    /// arrived. Boxed: it carries three strings into an enum every event
    /// of the session is one of.
    VerificationCode(Box<FoundCode>),
    /// The rules file changed on disk (carried: its new content).
    RulesFileChanged(String),
    /// The display-rules file changed on disk (carried: its new content).
    DisplayRulesFileChanged(String),
    /// The settings file changed on disk (carried: its new content).
    ConfigFileChanged(String),
    /// A minute has run out under the title bar's clock.
    ClockTick,
    /// Something outside the window asked for the next frame in a file.
    CaptureRequested(PathBuf),
    /// The control socket is asking the window to do something, or to say
    /// what it is showing. See `gui::remote`.
    Control(control::Envelope),
    /// The configured external editor exited; its file is re-read and applied.
    EditorFinished(EditedFile),
    /// Both of an account's servers were asked whether they answer, on a
    /// thread of its own; this is what they said.
    WizardProbed(Result<String, String>),
    /// The wizard's first step was left; this is what the address's own
    /// servers looked up as, on a thread of its own. `None` means no
    /// source answered, which is not an error: the wizard keeps the hosts
    /// derived from the domain.
    WizardDiscovered { address: String, found: Option<Box<autoconfig::Settings>> },
    /// A folder was created, renamed or deleted on the server, or the
    /// attempt failed and says why.
    FolderFinished(Result<FolderOutcome, String>),
    /// The editor running behind the pane has something new to draw, or
    /// has exited. Carries nothing: what it reported is on its channel.
    #[cfg(feature = "external-editors")]
    EditorReported,
    /// The editor running behind a composer's body has something new to
    /// draw, or has quit.
    #[cfg(feature = "external-editors")]
    ComposerReported,
    /// A menu-bar item was picked. AppKit calls back on the main thread
    /// while the event loop owns the app, so the command comes in the same
    /// way a worker's result does.
    Menu(menu::MenuCommand),
    /// The system handed the app an `inboxctl://` URL.
    OpenLink(crate::gui::link::Link),
    SyncUpdated {
        generation: u64,
        account_name: String,
        scope: SyncScope,
        summary: SyncSummary,
    },
    SyncError {
        generation: u64,
        account_name: String,
        scope: SyncScope,
        message: String,
    },
    /// A worker reached a step that commits nothing: opening the socket,
    /// spending the credential, or finishing a pass. Downloading is not
    /// reported here — it is read off `SyncUpdated`, which is already
    /// throttled, so bulk mail costs no extra events.
    SyncStaged {
        generation: u64,
        account_name: String,
        scope: SyncScope,
        stage: SyncStage,
    },
    /// One of the window's own writes has settled.
    StoreWritten(StoreWritten),
    /// The outbox worker made an attempt at a letter.
    Outbox(crate::sync::outbox::Report),
}

impl UserEvent {
    /// Names this event in a stall report. A worker's result is named for
    /// what arriving costs the window, not for the worker that sent it.
    pub(crate) fn label(&self) -> &'static str {
        match self {
            UserEvent::SearchFinished(_) => "search results arriving",
            UserEvent::CollectionFinished(_) => "collection arriving",
            UserEvent::SidebarRefreshed { .. } => "sidebar arriving",
            UserEvent::MessageFinished(_) => "message body arriving",
            UserEvent::MarkCommitted { .. } => "mark committed",
            UserEvent::MarkFinished(_) => "mark pushed",
            UserEvent::RulesApplied { .. } => "rules applied",
            UserEvent::RulesProgress { .. } => "classification progress",
            UserEvent::BadgeComputed(_) => "badge",
            UserEvent::RewritesComputed(_) => "display rewrites arriving",
            UserEvent::MessageActionsComputed(_) => "message actions arriving",
            UserEvent::ActionCommandFinished(_) => "action command finished",
            UserEvent::VerificationCode(_) => "a verification code arriving",
            UserEvent::RulesFileChanged(_) => "rules file changed",
            UserEvent::DisplayRulesFileChanged(_) => "display rules file changed",
            UserEvent::ConfigFileChanged(_) => "settings file changed",
            UserEvent::ClockTick => "clock tick",
            UserEvent::CaptureRequested(_) => "saving a frame",
            UserEvent::Control(_) => "a control request",
            UserEvent::EditorFinished(_) => "editor finished",
            UserEvent::WizardProbed(_) => "connection test finished",
            UserEvent::WizardDiscovered { .. } => "server settings arriving",
            UserEvent::FolderFinished(_) => "folder command finished",
            #[cfg(feature = "external-editors")]
            UserEvent::EditorReported => "editor reported",
            #[cfg(feature = "external-editors")]
            UserEvent::ComposerReported => "composer editor reported",
            UserEvent::Menu(_) => "menu command",
            UserEvent::OpenLink(_) => "link opened",
            UserEvent::SyncUpdated { .. } => "sync update",
            UserEvent::SyncError { .. } => "sync error",
            UserEvent::SyncStaged { .. } => "sync stage",
            UserEvent::Outbox(_) => "outbox delivery attempt",
            UserEvent::StoreWritten(_) => "a window write settled",
        }
    }
}

/// Names a window event in a stall report.
pub(crate) fn window_event_label(event: &WindowEvent) -> &'static str {
    match event {
        WindowEvent::KeyboardInput { .. } => "key press",
        WindowEvent::RedrawRequested => "redraw",
        WindowEvent::Resized(_) => "resize",
        WindowEvent::MouseInput { .. } => "click",
        WindowEvent::MouseWheel { .. } => "scroll",
        WindowEvent::CursorMoved { .. } => "pointer move",
        WindowEvent::CloseRequested => "close",
        _ => "window event",
    }
}
