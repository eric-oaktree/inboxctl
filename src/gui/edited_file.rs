//! The configuration files the inline editor opens and saves.

use super::*;

/// Each configuration file's text as this process last wrote or applied
/// it. The file watcher's echo of our own save matches and is dropped.
pub(crate) struct AppliedTexts {
    /// The rules text last written or applied by this process; the file
    /// watcher's echo of our own Cmd-S save matches it and is dropped.
    pub(crate) rules: String,
    /// The settings file as it was last read, so the watcher's echo of a
    /// save this window made is dropped instead of applied twice.
    pub(crate) config: String,
    /// The display-rules text last written or applied by this process; the
    /// watcher's echo of our own Cmd-S save matches it and is dropped.
    pub(crate) display_rules: String,
}

/// The files the configured editor is handed, and what applying one means
/// once the editor exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EditedFile {
    Rules,
    DisplayRules,
    Settings,
    /// One address list, by the name the rules call it.
    AddressList(String),
    /// The MCP server's passphrases (`c m`). Sealed on disk: its path is
    /// the working copy [`passphrases::Keeper`] unseals for the editor,
    /// and every save seals it back.
    ///
    /// [`passphrases::Keeper`]: crate::control::mcp::passphrases::Keeper
    Passphrases,
}

impl EditedFile {
    pub(crate) fn path(&self) -> Result<std::path::PathBuf, Box<dyn Error>> {
        match self {
            Self::Rules => rules_file_path(),
            Self::DisplayRules => display_rules::display_rules_file_path(),
            Self::Settings => config::user_config_path(),
            Self::AddressList(name) => crate::rules::addresslists::addresslist_path(name),
            Self::Passphrases => Ok(crate::control::mcp::passphrases::Keeper::installed()?.working_copy().to_path_buf()),
        }
    }

    /// Whether the file is kept sealed, and [`Self::path`] is only the
    /// copy an editor works on.
    pub(crate) fn sealed(&self) -> bool {
        matches!(self, Self::Passphrases)
    }

    /// What a missing file is opened with, so the editor always gets a file
    /// on disk rather than creating one at some path of its own.
    pub(crate) fn template(&self) -> &'static str {
        match self {
            Self::DisplayRules => lb::DISPLAY_RULES_TEMPLATE,
            Self::Rules => lb::RULES_TEMPLATE,
            Self::Settings => "",
            Self::AddressList(_) => crate::rules::addresslists::TEMPLATE,
            Self::Passphrases => crate::control::mcp::passphrases::TEMPLATE,
        }
    }

    pub(crate) fn name(&self) -> String {
        match self {
            Self::Rules => lb::EDITOR_NAME_RULES.to_string(),
            Self::DisplayRules => lb::EDITOR_NAME_DISPLAY_RULES.to_string(),
            Self::Settings => lb::EDITOR_NAME_SETTINGS.to_string(),
            Self::AddressList(name) => lb::editor_name_address_list(name),
            Self::Passphrases => lb::EDITOR_NAME_PASSPHRASES.to_string(),
        }
    }

    /// The editor's normal header; a failed save replaces it with the parse
    /// error until the next successful Cmd-S.
    /// What the log says when the file moved on disk under an editor
    /// holding text the file does not have.
    pub(crate) fn changed_on_disk(&self) -> String {
        let accel = crate::gui::platform::ACCEL;
        match self {
            Self::Rules => lb::rules_changed_on_disk(accel),
            Self::DisplayRules => lb::display_rules_changed_on_disk(accel),
            Self::Settings | Self::AddressList(_) | Self::Passphrases => lb::settings_changed_on_disk(accel),
        }
    }

    pub(crate) fn editor_title(&self, path: &std::path::Path) -> String {

        editor_title(&self.editor_label(), path)
    }

    /// Whether Cmd-S puts the file into effect as well as writing it. The
    /// rules are the exception: reclassifying is asked for on its own.
    pub(crate) fn applies_on_save(&self) -> bool {
        !matches!(self, Self::Rules)
    }

    /// What colors the file's text, for the files that have a syntax.
    pub(crate) fn highlighter(&self) -> Option<widgets::editor::Highlighter> {
        match self {
            Self::Rules => Some(widgets::rules_syntax::spans),
            Self::DisplayRules => Some(widgets::display_rules_syntax::spans),
            Self::Settings | Self::Passphrases => Some(widgets::toml_syntax::spans),
            Self::AddressList(_) => None,
        }
    }

    /// What the remembered places file this editor's cursor under.
    pub(crate) fn view_key(&self) -> String {
        match self {
            Self::Rules => "rules".to_string(),
            Self::DisplayRules => "display-rules".to_string(),
            Self::Settings => "settings".to_string(),
            Self::AddressList(name) => format!("addresslist-{name}"),
            Self::Passphrases => "mcp-passphrases".to_string(),
        }
    }

    /// What a failed save calls the file in the editor's header.
    pub(crate) fn editor_label(&self) -> String {
        match self {
            Self::Rules => lb::EDITOR_LABEL_RULES.to_string(),
            Self::DisplayRules => lb::EDITOR_LABEL_DISPLAY_RULES.to_string(),
            Self::Settings => lb::EDITOR_LABEL_SETTINGS.to_string(),
            Self::AddressList(name) => lb::editor_label_address_list(name),
            Self::Passphrases => lb::EDITOR_LABEL_PASSPHRASES.to_string(),
        }
    }
}

/// What an in-pane editor's text parsed to, on the way from Cmd-S to the
/// part of the session that puts it into effect.
pub(crate) enum ParsedEdit {
    Rules(RuleSet),
    DisplayRules(DisplayRules),
    Settings(Box<Config>),
    /// An address list carries nothing forward: what it changed is read
    /// back off disk by the rules that name it.
    AddressList,
    /// Nor do the passphrases: the MCP server reads them per call.
    Passphrases,
}

/// The first line of a parse error — what fits in an editor's header.
pub(crate) fn first_line(error: &str) -> String {
    error.lines().next().unwrap_or(lb::PARSE_ERROR).to_string()
}

/// The buffer lines (0-based) a parser's error report points at. Both
/// rule parsers head every message with `line N`; a message without one
/// marks no line.
pub(crate) fn error_lines(errors: &str) -> Vec<usize> {
    let mut lines: Vec<usize> = errors
        .lines()
        .filter_map(|error| {
            let rest = error.strip_prefix("line ")?;
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<usize>().ok()?.checked_sub(1)
        })
        .collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}

/// Keeps a timed copy of `file` as it stands on disk, so an edit that
/// empties it has somewhere to be read back from. Whoever wrote the file
/// last — a Cmd-S, a child editor's `:w`, the write a closing pane makes
/// — the copy is of what was there before this program touched it again.
/// A file with no copy is a file the reader still has; the edit carries
/// on either way.
pub(crate) fn keep_backup(file: &EditedFile) {
    // A sealed file is backed up sealed; its working copy never is.
    let path = if file.sealed() {
        crate::control::mcp::passphrases::Keeper::installed()
            .map(|keeper| keeper.path().to_path_buf())
            .map_err(Box::<dyn Error>::from)
    } else {
        file.path()
    };
    let Ok(path) = path else { return };
    if let Err(error) = crate::settings::backups::snapshot(&file.view_key(), &path) {
        crate::debug_log!("no backup of the {}: {error}", file.name());
    }
}

/// Writes an edited configuration file, making its directory on the way.
pub(crate) fn write_edited_file(path: &std::path::Path, text: &str) -> Result<(), Box<dyn Error>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)?;
    Ok(())
}

/// Runs the configured editor over `path` and reports back when it exits,
/// so the edited file is applied the way a Cmd-S in the built-in editor
/// would apply it. Several editors can be open at once — one thread each,
/// idle while the editor runs.
pub(crate) fn spawn_external_editor(
    editor: config::EditorCommand,
    file: EditedFile,
    path: std::path::PathBuf,
    proxy: EventLoopProxy<UserEvent>,
) {
    let spawned = thread::Builder::new().name("external-editor".to_string()).spawn(move || {
        let status = crate::shared::login_env::apply(&mut std::process::Command::new(&editor.program))
            .args(editor.args_for(&path))
            .status();
        match status {
            Ok(status) if status.success() => {
                let _ = proxy.send_event(UserEvent::EditorFinished(file));
            }
            // A non-zero exit is the editor saying it did not finish, so
            // the file on disk is left alone rather than applied.
            Ok(status) => crate::debug_log!("{}", crate::labels::diagnostics::editor_exited_with(&editor.program, status)),
            Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::cannot_run_editor(&editor.program, &error)),
        }
    });
    if let Err(error) = spawned {
        crate::debug_log!("{}", crate::labels::diagnostics::warning_cannot_start_editor_thread(&error));
    }
}

/// An editor's header: the name the window chose for the pane, in the bold
/// capitals every title bar uses, and after it the path the text came from,
/// in the case the filesystem gave it. Upcasing a path would show one no
/// reader could type back.
pub(crate) fn editor_title(label: &str, path: &std::path::Path) -> String {
    format!("{} {}", label.to_uppercase(), path.display())
}

/// The key that saves an editor, named the way the platform names it.
pub(crate) fn save_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd-S"
    } else {
        "Ctrl-S"
    }
}

/// The badge at the right end of an editor's header: what saving does,
/// which for everything but the Rules file is also to apply it.
pub(crate) fn save_badge(applies: bool) -> String {
    if applies {
        lb::saves_and_applies(save_key())
    } else {
        lb::saves(save_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header names the pane in the bar's capitals and then the file, at
    /// the path the filesystem gave it: `/Users/Ann/.config` upcased is not
    /// a path anyone could open, and the name it ends in keeps its
    /// extension.
    #[test]
    fn an_editor_header_upcases_the_name_and_leaves_the_path_alone() {
        let path = std::path::Path::new("/Users/Ann/.config/inboxctl/config.toml");
        let header = editor_title("Settings", path);
        assert!(header.ends_with(&path.display().to_string()), "{header}");
        let name = header.strip_suffix(&format!(" {}", path.display())).unwrap_or(&header);
        assert_eq!(name, name.to_uppercase(), "{header}");
        assert!(!name.is_empty(), "{header}");
    }

    /// Saving is one key on macOS and another everywhere else, and the
    /// badge names the one the reader has.
    #[test]
    fn the_save_badge_names_the_platforms_key() {
        assert!(save_badge(true).starts_with(save_key()));
        assert!(save_badge(false).starts_with(save_key()));
        assert_ne!(save_badge(true), save_badge(false));
        assert_eq!(save_key() == "Cmd-S", cfg!(target_os = "macos"));
    }

    #[test]
    fn a_parser_report_names_the_lines_to_underline() {
        // Both rule parsers head a message with the line it is about, in
        // the two shapes they write it.
        let errors = "line 3, expected `->`\nline 7: `friends` references an undefined list";
        assert_eq!(error_lines(errors), vec![2, 6]);
        // The same line twice is one mark, and a message with no line
        // number marks nothing.
        let errors = "line 4: bad\nline 4: worse\nsomething else entirely";
        assert_eq!(error_lines(errors), vec![3]);
        assert!(error_lines("no line numbers here").is_empty());
    }
}
