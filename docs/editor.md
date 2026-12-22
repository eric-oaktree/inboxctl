# Editing configuration in your own editor

inboxctl keeps its configuration under `~/.config/inboxctl/` (or
`$XDG_CONFIG_HOME/inboxctl/`):

| file                   | opened with    | language                          |
| ---------------------- | -------------- | --------------------------------- |
| `config.toml`          | `c c`, `Cmd-,` | TOML                              |
| `rules`                | `c r`          | [Message rules](message-rules.md) |
| `display-rules`        | `c d`          | [Display rules](display-rules.md) |
| `addresslists/<NAME>`  | `c a`          | one address per line              |
| `mcp.sealed`           | `c m`          | [MCP passphrases](mcp.md), TOML   |

`c a` lists the address lists the rules name and opens the one you pick.
`c m` is encrypted on disk; the editor works on a copy that is encrypted
back on every save (see [MCP server](mcp.md)).
Each file opens in a built-in editor over the message pane: `Cmd-S` (or
`Ctrl-S` in Standard, `Ctrl-x Ctrl-s` in Emacs) saves and applies it, `Esc` closes it. Opening one again puts the cursor back where
it was left, across restarts too.

A `#rrggbb` anywhere in these files is drawn in the color it
names, and a click on one opens a color picker over it: a palette of
sixteen, a saturation/value square, a hue strip and a hex field. `Enter`
writes the color back over the token as one undo step, `Esc` leaves it as
it was.

A rules file that does not parse is saved anyway: the error heads the pane
and every line it names is underlined in red, and the rules in effect stay
the last set that parsed. `config.toml`, whose errors name no line, is held
back from disk until it parses.

## Built-in presets and search

Set `[general].editor` to `"internal-standard"` or `"internal-emacs"`.
An unset or blank value uses Standard. The earlier `"emacs-internal"`
spelling selects Emacs.

| Action | Standard | Emacs |
| --- | --- | --- |
| Save | Ctrl-S | Ctrl-x Ctrl-s |
| Search forward / backward | Ctrl-F / Ctrl-Shift-F | Ctrl-s / Ctrl-r |
| Paste | Ctrl-V | Ctrl-y |
| Copy selection | Ctrl-C | Alt-w |
| Cut selection | Ctrl-X | Ctrl-w |
| Page down / up | PageDown / PageUp | Ctrl-v / Alt-v |
| Undo | Ctrl-Z | Ctrl-/ |
| Select | Shift with movement | Ctrl-Space, then movement |

Command-S, Command-F, Command-V, Command-C, Command-X, Command-A and
Command-Z remain available in both presets on macOS. Arrow keys and
PageUp/PageDown work in both. Standard also uses Ctrl-Left/Right to move
by words and Ctrl-Home/End to reach the buffer ends.

Search updates while typing, highlights matches and shows the current
match number. It searches literal text: punctuation such as `[` has no
special meaning. Lowercase queries ignore case; an uppercase character
makes the query case-sensitive. Searches wrap at either end of the buffer.

In Standard, Enter and Shift-Enter visit the next and previous matches;
Escape closes search at the current match. In Emacs, Ctrl-s and Ctrl-r
visit matches, Enter accepts the position, and Escape cancels. Ctrl-g
cancels in either preset, restoring the original cursor, selection and
scroll position. Backspace and the arrow keys edit the query. Repeating
Ctrl-s or Ctrl-r at an empty Emacs prompt recalls the previous query.
Search works in message bodies too.

## Using another editor

```toml
[general]
editor = "kak"
```

With `editor` set, the three keys hand their file to that command instead
of opening the editor over the message pane. When the command exits with a
zero status the file is re-read and applied — invalid rules or TOML are
reported on stderr and nothing changes. A non-zero exit leaves the file
alone.

The command line splits on spaces; double quotes group an argument that
contains spaces; `{}`, where present, is where the file path goes instead
of last:

```toml
editor = "kak"                       # kak <file>
editor = "kitty kak"                 # kitty kak <file>
editor = "wezterm start -- hx"       # wezterm start -- hx <file>
editor = "code -w"                   # code -w <file>
editor = "kitty --hold kak {} -e nop"
```

A terminal editor has no terminal of its own here, so name the terminal in
the command as above. The command must also stay in the foreground until
the edit is done: an editor that returns immediately (`code` without `-w`)
reports "finished" before you have typed anything, and the file is applied
when it exits. The `rules` file is the exception — it is watched, so every
save applies whatever the editor is.

## Kakoune or Neovim inside the pane

```toml
[general]
editor = "nvim"                     # or "kak"
editor = "/opt/homebrew/bin/nvim"   # the same, found without a PATH
```

Kakoune and Neovim have no window of their own, so naming either one runs
it headless behind the pane. inboxctl forwards every key to it and draws
what it reports: the text, the cursors and the mode are the editor's, and
so are undo, registers, search and your own `kakrc` or `init.lua`.
`#rrggbb` colors and the red underlines under lines the parser rejected are
still inboxctl's.

Which editor a command names is read off the program's file name, so a full
path works as well as a bare name. Write the full path when the window's
PATH does not carry the editor, which is the case for an application
launched from Finder or the Dock, where the PATH is the system default. A name that only
ends in one of them (`nvim.appimage`, a wrapper called `my-nvim`) counts
too, and `kitty kak` names kitty, so that opens a window as before.

Saving and closing are the editor's own commands:

| | |
| --- | --- |
| `:w` | writes the file, which inboxctl re-reads and applies |
| `:q` | ends the editor, which closes the pane |

`Esc` reaches the editor. `Cmd-S` leaves the current mode and runs `:w`.
`Cmd-A` selects the buffer, `Cmd-C` copies the selection, and `Cmd-Z` /
`Cmd-Shift-Z` undo and redo. `Cmd-V` pastes the system clipboard through
the editor as one undo step. Other Command chords reach Neovim as `<D-...>`
bindings; Kakoune has no Command modifier. In Kakoune, inboxctl maps
`Ctrl-Alt-F12` in normal and insert mode for its own commands, so that
chord is not yours to bind there.

Kakoune's multiple cursors come through: every selection it holds is drawn
in the pane. Neovim draws one cursor with its visual selection around it, and its
command line and messages run along the foot of the pane, so `:` prompts
and errors are visible.

`:!` and anything else that wants a terminal has none. Read a command's
output into the buffer with `:r !cmd`, or filter the selection through one
with `:'<,'>!cmd`.

An editor that will not start leaves the built-in editor in the pane, with
the reason in the header where a parse error would go.

Clicking a `#rrggbb` color opens the picker over it as usual, and what it
writes goes through the editor and is saved.

A search marks its matches in the pane; a pattern written in a dialect this
program cannot read marks nothing.

A file opens with the cursor where it was left, as in the built-in
editor. A message body always starts at the top.

Clicking and dragging place the editor's cursor and selection. Page motions
use the pane's current dimensions. Function keys and composed text reach
the editor too.

Completion candidates and help text appear at the cursor. While a `:` line or
another prompt is open, candidates appear at its cursor, and help text and
questions appear above it. Neovim floating window text is shown there too; its original window geometry and styling
are not reproduced.

Kakoune itself requires a Unix-compatible environment; native Windows users
can choose Neovim.

### Writing a message

The body of a new message runs in the same editor. It starts when the form's
focus reaches the body and takes every key while it is there, so the form's
own keys, Tab and Escape included, reach the editor instead.

Tab, Shift-Tab, Ctrl-N and Ctrl-P are the exception: in the editor's normal
mode nothing is being typed, so they walk the composer's fields the way they
always do. In insert mode, and at a `:` prompt, they are the editor's.

`:q` is what leaves the body: the text the editor holds stays in the
message and the focus moves on to the Send row. After `:q`, focusing the
body starts a fresh editor. Moving focus to another form field keeps the
current editor running and preserves its undo history. The message is in no
file, so `:w` writes only the temporary one the editor was given.

## Kakoune

On every startup inboxctl writes its shipped syntax definitions to
`~/.config/inboxctl/editor/`, overwriting the previous copies:

- `inboxctl-rules.kak`
- `inboxctl-display-rules.kak`

Source them from your `kakrc`:

```kak
source "%val{config}/inboxctl/editor/inboxctl-rules.kak"
source "%val{config}/inboxctl/editor/inboxctl-display-rules.kak"
```

Each sets its filetype from the file's path, so the `rules` and
`display-rules` files highlight on open; a file named `*.inboxctl-rules`
or `*.inboxctl-display-rules` is picked up too. `config.toml` uses
Kakoune's own TOML filetype.
