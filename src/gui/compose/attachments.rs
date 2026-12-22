//! What rides along with a letter: files picked, pasted or linked from the body.

use super::*;

/// The label of the attachments row.
pub(super) const ATTACHMENTS_LABEL: &str = labels::ATTACHMENTS_LABEL;

/// What each file on that row carries at its end, and what a click on
/// (or Enter over) takes the file off with.
pub(super) const REMOVE_MARK: &str = "×";

/// The name a pasted picture is attached under, numbered from one within
/// the composer it was pasted into. The body names the picture by this,
/// so it has to be something a body can carry and a `cid:` can be made
/// of: no spaces and nothing outside ASCII.
pub(super) fn pasted_name(ordinal: usize, extension: &str) -> String {
    labels::pasted_name(ordinal, extension)
}

/// One file the message will carry.
///
/// A forward lists what came with the message it forwards, and the store
/// hands over the name and the size of those files without their bytes,
/// so such a row carries none and the message cannot yet be sent. Every
/// file attached in the composer itself — dropped on the window, picked
/// from the Send row, or pasted — carries its bytes and goes out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub file: AttachedFile,
    pub bytes: Option<Vec<u8>>,
    /// A picture pasted into the body, which names it. It travels beside
    /// the body rather than as a file to save.
    pub inline: bool,
}

impl Attachment {
    /// A file the composer has the bytes of.
    pub fn held(file_name: String, bytes: Vec<u8>, inline: bool) -> Self {
        Attachment {
            file: AttachedFile {
                mime_type: crate::content::mime::type_of_name(&file_name),
                size_bytes: bytes.len() as i64,
                file_name,
            },
            bytes: Some(bytes),
            inline,
        }
    }

    /// A file a forward listed, whose bytes the store did not hand over.
    pub fn listed(file: AttachedFile) -> Self {
        Attachment { file, bytes: None, inline: false }
    }

    pub fn file_name(&self) -> &str {
        &self.file.file_name
    }
}

/// One `[text](target)` in the body, with the `!` that makes it a picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLink {
    pub row: usize,
    /// The span of the whole link within its line, `!` included.
    pub bytes: std::ops::Range<usize>,
    pub text: String,
    pub target: String,
    pub picture: bool,
}

/// Every inline link in `body` whose target reads as a path rather than
/// an address: no scheme, on one line, with or without the angle brackets
/// Markdown wants around a path with a space in it. A link's brackets do
/// not nest, so the text is what is between the first `[` before `](`
/// and it.
pub fn file_links(body: &str) -> Vec<FileLink> {
    let mut links = Vec::new();
    for (row, line) in body.lines().enumerate() {
        let mut from = 0;
        while let Some(found) = line[from..].find("](") {
            let split = from + found;
            let Some(open) = line[..split].rfind('[') else {
                from = split + 2;
                continue;
            };
            let Some(close) = line[split + 2..].find(')') else { break };
            let end = split + 2 + close + 1;
            let target = line[split + 2..end - 1].trim();
            let target = target
                .strip_prefix('<')
                .and_then(|inner| inner.strip_suffix('>'))
                .unwrap_or(target);
            let picture = line[..open].ends_with('!');
            let start = if picture { open - 1 } else { open };
            if is_path(target) {
                links.push(FileLink {
                    row,
                    bytes: start..end,
                    text: line[open + 1..split].to_string(),
                    target: target.to_string(),
                    picture,
                });
            }
            from = end;
        }
    }
    links
}

/// The names `body` shows as pictures: the targets of its `![...](...)`
/// links. A file named that way travels inline with the HTML.
pub(super) fn pictured_names(body: &str) -> std::collections::HashSet<String> {
    file_links(body)
        .into_iter()
        .filter(|link| link.picture)
        .map(|link| link.target)
        .collect()
}

/// Whether a link target is a file's path rather than an address: not
/// empty, on one line, and no scheme in front of the first slash. A space
/// inside is allowed, since a file name can carry one, and whether the
/// target is on disk is decided afterwards.
pub(super) fn is_path(target: &str) -> bool {
    if target.is_empty() {
        return false;
    }
    let head = target.split('/').next().unwrap_or("");
    !head.contains(':') || target.starts_with("./") || target.starts_with("../")
}

/// The file a link target names, or None where nothing is on disk there.
/// A leading `~` is the home directory; a relative path is read from the
/// program's working directory, which is the home directory too.
pub(super) fn linked_path(target: &str) -> Option<std::path::PathBuf> {
    let path = if let Some(rest) = target.strip_prefix("~/") {
        dirs::home_dir()?.join(rest)
    } else if target == "~" {
        return None;
    } else {
        std::path::PathBuf::from(target)
    };
    path.is_file().then_some(path)
}

impl ComposeState {
    /// Attaches what is on disk at `path`, under the name it has there.
    /// False where the file could not be read, which is what a folder
    /// dropped on the window comes to.
    pub fn attach_path(&mut self, path: &std::path::Path) -> bool {
        self.attach_file(path, false).is_some()
    }

    /// Attaches what is on disk at `path` and hands back the name it was
    /// attached under, or None where the file could not be read.
    pub(super) fn attach_file(&mut self, path: &std::path::Path, inline: bool) -> Option<String> {
        let name = path.file_name().and_then(|name| name.to_str())?;
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::compose_could_not_attached(path.display(), &error));
                return None;
            }
        };
        let name = self.free_attachment_name(name);
        self.attachments.push(Attachment::held(name.clone(), bytes, inline));
        Some(name)
    }

    /// Attaches every file the body links to by path, and rewrites each
    /// link to name the attachment: `[notes](~/notes.md)` becomes
    /// `[notes](notes.md)`, `[](~/notes.md)` becomes `[notes.md](notes.md)`,
    /// and `![](shot.png)` attaches the picture inline, the way a pasted
    /// one is. A link whose target is not a file on disk is left as it is.
    /// True when anything was attached.
    pub fn attach_linked_files(&mut self, editor: &mut EditorView) -> bool {
        let rewrites = self.linked_rewrites(&editor.text());
        for edit in &rewrites {
            editor.replace_span(edit.row, edit.bytes.clone(), &edit.text);
        }
        !rewrites.is_empty()
    }

    /// Attaches every file `body` links to by path, and hands back the
    /// edit that makes each link name its attachment — for whoever holds
    /// the body to apply. The edits come back to front, so applying them
    /// in order moves no span still to be applied. Empty when nothing was
    /// attached.
    pub fn linked_rewrites(&mut self, body: &str) -> Vec<PendingEdit> {
        if !body.contains("](") {
            return Vec::new();
        }
        // Attached in the order they are read, so the first link to a
        // file gets its own name and the second the numbered one.
        let mut named = Vec::new();
        for link in file_links(body) {
            if self.linked.contains(&link.target)
                || self.attachments.iter().any(|file| file.file_name() == link.target)
            {
                continue;
            }
            let Some(path) = linked_path(&link.target) else { continue };
            let Some(name) = self.attach_file(&path, link.picture) else { continue };
            self.linked.insert(name.clone());
            named.push((link, name));
        }
        named
            .into_iter()
            .rev()
            .map(|(link, name)| {
                let text = if link.text.is_empty() { name.as_str() } else { link.text.as_str() };
                let bang = if link.picture { "!" } else { "" };
                let destination = markdown::destination(&name);
                PendingEdit {
                    row: link.row,
                    bytes: link.bytes,
                    text: format!("{bang}[{text}]({destination})"),
                }
            })
            .collect()
    }

    /// Attaches a picture that was pasted, and hands back the Markdown
    /// that names it — what the caller puts in the body, where it reads
    /// as the picture it is.
    pub fn attach_pasted(&mut self, extension: &str, bytes: Vec<u8>) -> String {
        self.pasted += 1;
        let name = self.free_attachment_name(&pasted_name(self.pasted, extension));
        self.attachments.push(Attachment::held(name.clone(), bytes, true));
        format!("![{name}]({name})")
    }

    /// `name`, or `name (2)` where the message already carries a file of
    /// that name — the body points a pasted picture at its name, and two
    /// files sharing one would leave it pointing at either.
    pub(super) fn free_attachment_name(&self, name: &str) -> String {
        if !self.attachments.iter().any(|file| file.file_name() == name) {
            return name.to_string();
        }
        let (stem, extension) = match name.rsplit_once('.') {
            Some((stem, extension)) => (stem, format!(".{extension}")),
            None => (name, String::new()),
        };
        (2..)
            .map(|copy| format!("{stem} ({copy}){extension}"))
            .find(|taken| !self.attachments.iter().any(|file| file.file_name() == taken))
            .expect("the numbering does not run out")
    }

    /// Takes a file off the message. The focus follows the file that
    /// takes its place, or the file picker when the last one goes.
    pub fn remove_attachment(&mut self, index: usize) -> bool {
        if index >= self.attachments.len() {
            return false;
        }
        self.attachments.remove(index);
        if let Focus::Attachment(focused) = self.focus
            && focused >= index
        {
            let left = self.attachments.len();
            self.set_focus(if left == 0 {
                Focus::AddAttachment
            } else if focused > index {
                Focus::Attachment(focused - 1)
            } else {
                Focus::Attachment(index.min(left - 1))
            });
        }
        true
    }

    /// How many of the listed files the composer has no bytes for, which
    /// is what stands between a forward and being sent.
    pub fn unsendable_attachments(&self) -> usize {
        self.attachments.iter().filter(|file| file.bytes.is_none()).count()
    }

    /// Opens the system's file picker and attaches everything chosen in
    /// it. True when anything was.
    pub fn pick_attachments(&mut self) -> bool {
        let mut attached = false;
        for path in crate::gui::open_panel::files() {
            attached |= self.attach_path(&path);
        }
        attached
    }
}
