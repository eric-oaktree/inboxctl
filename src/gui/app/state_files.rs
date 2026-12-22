use super::*;

/// Where each view was left, and whether that has reached the file.
pub(crate) struct Views {
    /// Where each view was left — the editors' cursors, the Help window's
    /// topic, how far each message was read — so opening one again returns
    /// to it.
    pub(crate) state: view_state::ViewState,
    /// True while a remembered place has not reached the file.
    pub(crate) dirty: bool,
}

/// Where a window stands and how large it is, or `None` while it has no
/// size to speak of. In logical points: the global coordinate space is
/// scale-independent, so the position survives a change of primary
/// display or scale.
pub(crate) fn logical_geometry(window: &Window) -> Option<window_state::WindowGeometry> {
    let position = window.outer_position().ok()?;
    let size = window.inner_size();
    if size.width == 0 || size.height == 0 {
        return None;
    }
    let scale = window.scale_factor();
    let position = position.to_logical::<f64>(scale);
    let size = size.to_logical::<f64>(scale);
    Some(window_state::WindowGeometry { x: position.x, y: position.y, width: size.width, height: size.height })
}

impl App {
    pub(crate) fn save_window_geometry(&self) {
        let Some(window) = &self.surface.window else { return };
        let Some(geometry) = logical_geometry(window) else { return };
        if let Err(error) = window_state::save_default(geometry) {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_save_window_geometry(&error));
        }
    }

    pub(crate) fn save_folder_state(&mut self) {
        self.sidebar.state.collapsed = self.sidebar.folders.collapsed_paths();
        self.sidebar.state.order = self.sidebar.folders.order_paths();
        self.write_folder_state();
    }

    pub(crate) fn write_folder_state(&self) {
        if let Err(error) = folder_state::save_default(&self.sidebar.state) {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_save_folder_state(&error));
        }
    }

    /// Reads the pane's hidden and unsynchronized folders onto the accounts
    /// the window runs with, so both sync paths see them where they already
    /// read `ignored_folders` and `ui.hidden_folders`.
    pub(crate) fn apply_folder_choices(&mut self) {
        let state = self.sidebar.state.clone();
        for account in &mut self.config.accounts {
            account.take_folder_choices(
                state.hidden_folders(&account.name),
                state.ignored_folders(&account.name),
            );
        }
    }

    /// Records where the reader left the splitters and the message list's
    /// columns, and whether it groups conversations. Called when a drag
    /// ends, the layout changes or the grouping flips, not while the
    /// pointer moves.
    pub(crate) fn save_layout_state(&self) {
        let (date, from) = self.list.messages.column_fractions();
        let state = layout_state::LayoutState::of(
            &self.layout,
            self.chosen_layout.clone(),
            date,
            from,
            self.list.messages.threaded,
        );
        if let Err(error) = layout_state::save_default(&state) {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_save_layout_state(&error));
        }
    }

    /// Writes the remembered places, when one has changed since the last
    /// write. A place that cannot be written costs nothing this session.
    pub(crate) fn save_view_state(&mut self) {
        if !self.views.dirty {
            return;
        }
        self.views.dirty = false;
        if let Err(error) = view_state::save_default(&self.views.state) {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_save_view_positions(&error));
        }
    }
}
