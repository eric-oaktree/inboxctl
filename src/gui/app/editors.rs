use super::*;

/// The editor over the message pane, and the external editors standing
/// in for it or for a composer's body.
pub(crate) struct Editors {
    /// The configuration file — or the message source — open over the
    /// message pane, if anything is.
    pub(crate) inline: Option<InlineEditor>,
    /// The editor running behind `inline_editor`, under an `editor` key
    /// that names one. `None` whenever the built-in editor has the pane.
    #[cfg(feature = "external-editors")]
    pub(crate) backend: Option<EditorBackend>,
    /// The editor running behind a composer's body. One composer's body
    /// holds the keyboard at a time, so there is one of these.
    #[cfg(feature = "external-editors")]
    pub(crate) composer_backend: Option<ComposerBackend>,
    #[cfg(feature = "external-editors")]
    pub(crate) ime_windows: std::collections::HashSet<WindowId>,
}

/// Where the composer being acted on is: a window of its own, or the
/// message pane. `ui.compose_mail` decides which one a new message, a
/// reply and a forward open in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComposerAt {
    Window(WindowId),
    Pane,
}

/// Whether a running child editor holds the composer at `at`: it must be
/// the backend for that composer, and that composer must still be open.
///
/// Both halves matter. The press path guards the composer by asking
/// whether the pointer is inside it, and a composer that has gone is
/// nowhere, so a backend still standing for a closed composer would guard
/// the whole window against every click.
#[cfg(any(test, feature = "external-editors"))]
pub(crate) fn backend_holds(composer_open: bool, backend_at: Option<ComposerAt>, at: ComposerAt) -> bool {
    composer_open && backend_at == Some(at)
}

/// A composer written in the message pane: the form and the body editor
/// under it. Only one is open at a time — there is one message pane — and
/// while it is open the pane is its, in place of the message being read.
pub(crate) struct PaneComposer {
    pub(crate) state: ComposeState,
    pub(crate) editor: EditorView,
}

/// What is open over the message pane: a configuration file, or the open
/// message's source (`file: None`), and the editor holding its text. Only
/// one is open at a time — the pane it takes is the one the message would
/// be in.
/// The editor running behind the pane, and what it is editing.
#[cfg(feature = "external-editors")]
pub(crate) struct EditorBackend {
    pub(crate) backend: editor_backend::Backend,
    pub(crate) file: EditedFile,
    /// The file's timestamp as inboxctl last read it. A `:w` in the child
    /// moves it, which is how a save arrives: the child writes the file
    /// and inboxctl applies what is now on disk.
    pub(crate) written: Option<std::time::SystemTime>,
}

/// The editor running behind a composer's body, and the file it was given
/// to edit. A message being written is in no file of its own, so it is put
/// in one under the temporary directory for as long as the child holds it.
#[cfg(feature = "external-editors")]
pub(crate) struct ComposerBackend {
    pub(crate) at: ComposerAt,
    pub(crate) backend: editor_backend::Backend,
    pub(crate) scratch: std::path::PathBuf,
    /// When the file was last written, as far as the composer has seen.
    /// A newer write is the child's `:w`, which is when the links in the
    /// body are read for files to attach.
    pub(crate) saved: Option<std::time::SystemTime>,
}

#[cfg(feature = "external-editors")]
impl ComposerBackend {
    /// True once per write of the file since the last time it was asked.
    pub(crate) fn saved_since(&mut self) -> bool {
        let now = std::fs::metadata(&self.scratch).and_then(|meta| meta.modified()).ok();
        let saved = now.is_some() && now != self.saved;
        if saved {
            self.saved = now;
        }
        saved
    }
}

#[cfg(feature = "external-editors")]
impl Drop for ComposerBackend {
    fn drop(&mut self) {
        if let Some(dir) = self.scratch.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

pub(crate) struct InlineEditor {
    pub(crate) file: Option<EditedFile>,
    /// The message the source belongs to, so its place is filed under the
    /// message it was read in; `None` for a configuration file.
    pub(crate) message: Option<i64>,
    /// The pane holds the message's details (`o d m`), not its source.
    pub(crate) details: bool,
    pub(crate) editor: EditorView,
}

impl InlineEditor {
    /// True while the built-in editor holds text its file does not. The
    /// message source belongs to no file, so it never does.
    pub(crate) fn unwritten(&self) -> bool {
        self.file.is_some() && self.editor.dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writing(body: &str) -> PaneComposer {
        PaneComposer {
            state: ComposeState::new(String::new(), String::new(), Vec::new(), Vec::new(), None),
            editor: EditorView::new(String::new(), body).frameless(),
        }
    }

    fn body(slot: &Option<PaneComposer>) -> Option<String> {
        slot.as_ref().map(|composer| composer.editor.text().trim_end().to_string())
    }

    #[test]
    fn a_typed_file_is_unwritten_and_its_source_view_never_is() {
        let mut file = InlineEditor {
            file: Some(EditedFile::Rules),
            message: None,
            details: false,
            editor: EditorView::new(String::new(), "from:a -> tag a"),
        };
        assert!(!file.unwritten(), "a file only opened has nothing to write");
        assert!(file.editor.replace_span(0, 0..0, "# "));
        assert!(file.unwritten());

        let mut source = InlineEditor {
            file: None,
            message: Some(1),
            details: false,
            editor: EditorView::new(String::new(), "Subject: hi"),
        };
        source.editor.dirty = true;
        assert!(!source.unwritten(), "the source has no file to write");
    }

    #[test]
    fn a_stashed_message_leaves_the_pane_and_comes_back_as_it_was() {
        let (mut open, mut stashed) = (Some(writing("half a letter")), None);
        swap_stash(&mut open, &mut stashed);
        assert!(open.is_none(), "the pane is the window's again");
        swap_stash(&mut open, &mut stashed);
        assert_eq!(body(&open).as_deref(), Some("half a letter"));
        assert!(stashed.is_none());
    }

    #[test]
    fn a_message_begun_over_a_stashed_one_trades_places_with_it() {
        let (mut open, mut stashed) = (Some(writing("second")), Some(writing("first")));
        swap_stash(&mut open, &mut stashed);
        assert_eq!(body(&open).as_deref(), Some("first"));
        assert_eq!(body(&stashed).as_deref(), Some("second"));
    }

    /// The press path asks this before measuring the pointer against the
    /// composer's rect, so it must be false the moment the composer goes:
    /// a closed composer occupies no rect, and a guard around no rect
    /// swallows every click in the window.
    #[test]
    fn a_child_editor_holds_nothing_once_its_composer_has_closed() {
        let at = ComposerAt::Pane;
        assert!(backend_holds(true, Some(at), at), "the composer is open and the child is its");
        assert!(!backend_holds(false, Some(at), at), "the composer has gone");
        assert!(!backend_holds(true, None, at), "no child is running");
    }

    /// One composer's child says nothing about another's: a backend
    /// running for a composer window leaves the pane's presses alone.
    #[test]
    fn a_child_editor_holds_only_the_composer_it_runs_for() {
        // The id is only ever compared here, never used to reach a window.
        let elsewhere = Some(ComposerAt::Window(WindowId::from(1)));
        assert!(!backend_holds(true, elsewhere, ComposerAt::Pane));
    }
}
