# The control socket

inboxctl listens on a Unix socket. Two things speak to it: `inboxctl-cli`,
which turns a shell line into one request, and an MCP server, whose handshake
is stubbed at `src/control/mcp.rs` and whose vocabulary is still to come.

The socket is opened on every startup unless the configuration turns it off:

```toml
[remote]
enabled = true
socket = ""   # $XDG_STATE_HOME/inboxctl/control.sock
```

`--sock <path>` on the command line names a different one and opens it even
where `enabled = false`; `--no-sock` closes it whatever the file says. The
file is created with mode 0600, so only the account running the window can
reach it.

## The wire

One JSON object per line each way. A request:

```json
{"command": "send-keys", "args": ["m", "50ms", "n"]}
```

An answer:

```json
{"ok": true, "result": null}
```

or

```json
{"ok": false, "error": "`wat` is neither a key name nor a single character"}
```

A request may take as long as it likes: `type-natural` is a whole sentence
typed at a hand's pace, and it answers once the last character is in.
The pauses are taken on the connection's own thread, so the window keeps
painting and answering everything else while a script types into it.

## What every build answers

| Command | What it does |
|---|---|
| `ping` | answers `"pong"` once the window is up |
| `status` | what the window is showing, as JSON |
| `wait <duration>` | pause the script |
| `help` | the vocabulary this build answers |
| `mcp <json>` | one JSON-RPC message for the MCP stub |

`inboxctl-cli` adds `wait-for-start [timeout]`, which is a client-side retry
loop around `ping`: it is how a script that has itself spawned the window
waits for it.

Durations are `50ms`, `1.5s`, `2m`. On a key line the unit is required,
because the digits there are keys: in `send-keys m f 3` the `3` colours the
flag the two presses before it set.

## What a demo build adds

Everything that works the window, as opposed to reading it, is compiled only
under `--cfg demo`:

| Command | What it does |
|---|---|
| `send-keys <key\|duration>...` | press keys in order, pausing where a duration appears |
| `send-keys-overlay ...` | the same, with each press drawn on screen |
| `send-keys-quiet ...` | the same, with nothing drawn, whatever `overlay` last said |
| `type <text>` | type as fast as the window takes it |
| `type-natural <text> [wpm <n>]` | type at a hand's rhythm, 160 words a minute unless told otherwise |
| `type-natural-overlay <text> [wpm <n>]` | the same, drawn on screen |
| `click <x> <y>` | click at a point, in logical pixels |
| `click-overlay <x> <y>` | the same, with the point marked |
| `move <x> <y>` | move the pointer without clicking |
| `scroll <dx> <dy>` | scroll the pane under the pointer |
| `screenshot <path>` | write the next frame to a PNG |
| `video start <path> [fps <n>]` | record the window, 30 fps unless told otherwise |
| `video stop` | close the recording and report what it produced |
| `overlay on\|off` | whether presses and clicks are marked unless an action says |

A release binary knows these names and refuses them by saying which build
takes them, so a script run against the wrong binary is told what it wanted.

### Keys

A key is a name (`escape`, `enter`, `tab`, `space`, `up`, `pgdn`, `f7`) or a
single character, with modifiers ahead of it: `cmd-s`, `ctrl-alt-tab`,
`cmd-shift-p`. `M` and `shift-m` are the same press, and both reach the
window as Shift with the M key, which is what the message list reads when it
tells `m` and `M` apart.

A synthetic press is built as a `KeyPress` and handed to the same
`App::key_press` a real one reaches, so every binding, sequence, picker and
text field behaves identically. It goes to whichever window has the keyboard.
A click goes through the same `pressed`/`left_released` pair a mouse button
reaches, after the pointer has been moved there, so a hover is a hover and a
drag is a drag.

### Overlays

A recording of a mail client is watched, and without a mark the selection
moving down a list looks like the window doing things on its own. `send-keys-overlay` writes each press into a plate at the foot of the
window; `click-overlay` leaves a ring where the pointer was. Both fade out
over about a second.

The three spellings differ in who decides. `send-keys-overlay` always draws
and `send-keys-quiet` never does; plain `send-keys` follows whatever `overlay
on` or `overlay off` last said, which starts off. Only the first and the last
answer for themselves, so a press that must not be drawn asks for the quiet
one: typing a folder name into a picker is one press per letter, and under a
standing `overlay on` the bare spelling would bury the window under a plate
per letter. `Demo::Typing::Typist` with `overlay: false` writes the quiet
spelling for that reason, and so does `Demo::Session#press` with
`overlay: false`.

### Recording

`video start demo.mp4` copies the frame at the requested rate and pipes it to
`ffmpeg` as raw RGBA; the file name decides the format, and a `.gif` gets a
palette built from the take itself. Where `ffmpeg` is not installed the
frames are written as a numbered run of PNGs in `demo.mp4.frames/` instead,
which is the same recording in a form anything can assemble later.

The frame is sampled on the recording's own beat, so a still window records
as a still picture. A window resized mid-take is cropped or padded back to
the size the take opened at, because a demo that loses its recording to a
stray drag has lost the take.

`video stop` reports the path, the frame count, the length and what encoded
it.

## Running a whole instance somewhere disposable

```
inboxctl --sock /tmp/inboxctl-demo.sock \
         --config-home /tmp/inboxctl-demo \
         --db /tmp/inbox-demo.db
```

`--config-home` points `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME`
and `XDG_CACHE_HOME` under one directory, so a demo has its own accounts,
folder tree, window geometry and credential cache and leaves the real ones
alone. `--db` opens a curated store and turns synchronization off with it
(see `dev/demo-stores.md`).

## A session

`dev/demo_session.rb` is the smallest worked example: it starts the demo build
on its own socket and plays a script of commands at it. `task demo:play`
builds and runs it.

`dev/demo_inbox_moves.rb` is a real take, recorded against the store in
`~/demo`: it opens the inbox, walks the list, marks three messages, files them
under Transactional, colours a flag, archives one and takes it back.
`task demo:inbox` builds and records it.

### Writing another one

The take itself is all a scenario file holds. `dev/demo/utils.rb` carries the
rest, so a second scenario is a scene list and one call:

```ruby
require_relative "demo/utils"

TYPIST = Demo::Typing::Typist.new(seed: 1979, wpm: 68, overlay: false)

SCENES = [
  Demo::Scene.taken_from(TYPIST, "Write to the list") do |t|
    t.command("send-keys-overlay", "n", "150ms", "n")
    t.wait(0.5)
    t.type("rust-users@example.com")
    t.command("send-keys-overlay", "tab")
  end,
]

Demo.record(name: "demo-list-post", scenes: SCENES)
```

`Scene.taken_from` cuts one typist's run into titled scenes, so the whole take
keeps a single stream of keystrokes and its rhythm carries across the headings
instead of restarting at each one. A scene written by hand takes its script as
text instead: `Demo::Scene.new("Open the inbox", "send-keys-overlay g\nwait
350ms\n")`.

`Demo.record` snapshots what the take runs against before it launches anything,
then turns the overlay on, records, writes a still beside the recording, and
closes the window when the take is over, including when a scene fell over part
way. `dev/demo/utils.rb` heads with the environment switches: `DRY_RUN=1`
prints the scenes without running anything, `STAGE_ONLY=1` prepares the
snapshot and hands back the command to launch it by hand, `KEEP_WINDOW=1`
leaves the window up to poke at, and `OVERLAY=1` draws every press instead of
only the ones a scene marked.

### The timeline

Every take writes a third file next to the recording and the still, named the
same way: `demo-themes.mp4`, `demo-themes.png`, `demo-themes.txt`. It says
which millisecond of the recording each press fell on and what the window was
doing at the time, so a take can be scored, cut to a beat, or read back without
scrubbing through frames:

```
      0  start
    900  scene  Show every theme the snapshot carries
   1200  key    c
   1290  key    c
   3100  key    cmd-s
   3100  theme  tokyonight
```

Zero is the frame the encoder started on. A key line carries its own rests, so
the presses on it are placed by the rests written between them; what the socket
and the window cost is paid by the next command, whose moment is measured
afresh, so nothing accumulates over a take.

The scenes name themselves. Anything else a take wants written down it writes
itself, with `session.mark`:

```ruby
settings.set("theme", name, table: "ui").save
session.mark("theme", name, timed_by: :last_key)
```

`timed_by: :last_key` dates the mark by the press that caused it. A change
the window makes on a key wants that: proving the change arrived takes time of
its own, and none of that time is on screen.

### Snapshots

`dev/demo/snapshot.rb` is what a take runs against. It copies a source
configuration home and its store into a directory of its own and carries the
socket the window on that copy listens on:

```ruby
snapshot = Demo::Snapshot.take(name: "demo-inbox")
snapshot.dir     # /tmp/inboxctl-demo-alex/demo-inbox  -> --config-home
snapshot.db      # .../mail.db                    -> --db
snapshot.sock    # .../control.sock               -> --sock
```

Two things follow. The source store is never written, so a demo cannot damage
the mail it was pointed at. And because the directory is named after the take
and the socket lives inside it, two takes recorded at the same time share
nothing: `task demo:inbox` and `task demo:rule` run side by side without being
told anything about each other. `UNIQUE=1` adds the process id for two takes of
the *same* scenario at once.

The store is copied through `sqlite3 .backup`, since the source may have a
write-ahead log beside it that a plain file copy would leave behind, and the
snapshot resolves its own path, because /tmp is a symlink on macOS and the
window resolves the configuration home it is given.

`task demo:snapshot NAME=scratch` takes one by hand and prints the command to
launch a window on it. `ruby dev/demo/snapshot.rb --name scratch --remove`
throws it away.

### Editing a file in the take

`dev/demo/editing.rb` drives the application's own editor: the shortcut that
opens a file, the walk to a line, the typing, Cmd-S and Escape.

```ruby
Demo::Scene.live("Add a rule for Alex") do |session|
  rules = Demo::Editing.open(session, :rules, typist: TYPIST)
  rules.append_line("from:Alex -> file VIP/Alex")
  rules.save
  rules.close
end
```

`:rules`, `:display_rules` and `:settings` are the three files, opened by
`c r`, `c d` and `c c`. `line_of` and `line_of!` find a line in the file, which
is read from the snapshot the take is running against, so the answer is about
the bytes the window opened. `go_to_line`, `go_to`, `append_line`,
`insert_after`, `replace_line` and `type` do the editing; `save` and `close`
finish it.

`set` writes one `key = "value"` setting into the file and leaves the cursor on
it. A file that already names the key, commented out or not, has that line
backspaced away and written again, so a recording shows the old value leaving
the way a hand takes it out; an example indented under a comment mark, of the
kind the shipped
configuration carries, is passed by. A file that does not name the key at all
gets it written under `set("theme", name, table: "ui")`'s table, and the `[ui]`
header itself at the end of the file when there is no such header. That is what
a configuration written by `inboxctl-generate` needs: it carries the accounts
and nothing else, and the defaults it leaves out are the ones a take is there to
change. A take that writes the same key again, once per theme, walks to the line
once and types the rest at speed.

Finding a line is why this needs the window, and not the file alone. The
editor's Down moves one *wrapped* row, so a long line costs several presses and
a short one costs a single press, and no count worked out from the file can say
how many. `go_to_line` presses the difference, reads the cursor back off
`status`, and repeats: one press crosses at most one line, so it can never go
past the target, and the rounds close whatever the wrapping added. It stops when
a round moves the cursor nowhere, which is the end of the buffer and the only
way it can fail to arrive. `from: :start` or `from: :end` chooses which end to
set off from, for a take that wants the file scrolling past on the way.

The keys it presses are the ones the window is running. The built-in editor
has two presets, and `[general] editor` in the settings file the snapshot was
copied from says which: unset or `internal-standard` is Standard, and
`internal-emacs` is Emacs. `Editing.open` reads that line and holds the
matching keys, since the two barely overlap: Ctrl-A is the head of the line
under Emacs and the whole buffer under Standard, so a take that pressed it for
the one would type over the file under the other. `preset:` names a preset
directly, and a configuration handing the file to an editor of its own is
refused.

`save` checks that the window took the save. A rules file that does not parse is
written to disk all the same, marked and unapplied, so the file having changed
proves nothing; the editor's header is what says, and `status` carries it.

That reading back is what the `editing` object in `status` is for: `file`,
`line`, `column`, `lines`, `title` and `edited`, or null when no file is open
over the message pane.

`task demo:editing` runs the library's tests, which stand the window in with a
buffer that wraps the way the real one does.

A note for anyone scripting a quit: Cmd-Q belongs to AppKit's menu bar, and a
press synthesized into the window never reaches it. SIGTERM is the way to close
a window a script started, and it is what `Demo.record` uses.

## Typing like a hand

`type-natural` types a line at one rhythm, correctly, every time. A take
that wants a hand behind the keyboard, one that hesitates before a subject
line and hits the key beside the one it meant, writes its keystrokes with
`dev/demo/typing.rb` instead:

```ruby
require_relative "demo/typing"

typist = Demo::Typing::Typist.new(seed: "inbox-tour", wpm: 72, error_rate: 0.03)
typist.type("you@email.com")
typist.press("tab", "tab")
typist.type("Hello, this is a note.")
typist.play(cli: CLI, sock: SOCK)      # or: puts typist.to_script
```

What comes out is `send-keys` lines with the pauses written between the
presses, and a `wait` where the pause is long enough to read as a break.
Every wobble, wrong key and hesitation comes from a generator seeded by
hand, so a take recorded a second time types exactly as it typed the first.
The seed may be a number or a name.

`wpm`, `variation`, `error_rate`, `late_notice`, `hesitation_rate` and the
rests after a word, a clause and a sentence are all arguments; the file's
header lists them with their defaults. `ruby dev/demo/typing.rb --seed
inbox-tour --wpm 72 --errors 0.03 "Hello there."` prints a script without
running anything, and `task demo:typing` runs the library's tests.

`wpm` is the whole hand's speed, the gaps between letters among them: the
rests around words, and the backspaces that take a wrong key out, are quoted
at 65 wpm and taken at whatever beat is asked for. Twice the wpm is half the
time over the same line. A take that still plays slower than
`typist.seconds` says is being held up by something other than the typist:
the window applies a key and answers on the spot, so the socket costs one
round trip a press and no frame.

`type-natural`, the window's own typing, keeps its rhythm in
`src/control/demo.rs`. It types at 160 words a minute and takes another
speed at the end of the line: `type-natural "Hello there." wpm 240`. The
base beat, the wobble and the rests around words all scale with it, the
way the typist's do.

A line of presses goes to the window as one run, and the window works
through it on its own clock. That is what makes a fast line play fast: the
window paints when its event queue runs dry, so a line sent press by press
pays a painted frame and a round trip between every two characters, and at
a canvas the size of a recording that is far longer than the rest a hand
would take. A press that falls due while a frame is being painted is made
on the next pass, so the run keeps the pace it was written at instead of
slipping a frame per character. Rests are added to when a press was due,
never to when it was made, so a slow frame is caught up with.

Every take says where its time went, one line per scene:

    4.9s, 3.1s of it asked for; 47 press(es) at 38ms over the script

The durations a script writes are what it meant to spend. What is left is
what the socket and the window cost, and no recording shows it. A press
costing more than a frame is why a take plays slower than the speed it was
written at, and it is the number to bring to that.

## Building

```
task demo:build    # target/demo/inboxctl and target/demo/inboxctl-cli
task demo:test     # the suite, including the demo-only tests
```

`--cfg demo` goes through `RUSTFLAGS`, so the whole dependency graph is built
under it; the `demo` cargo profile keeps those artifacts in `target/demo`,
apart from the release ones. `Cargo.toml` declares the flag under
`[lints.rust] unexpected_cfgs`, so a typo in a `#[cfg(demo)]` is a warning
instead of dead code nobody notices.

## Separate feature recordings

`ruby dev/demo_features.rb all` records complete takes for reading, search,
display rules, message-list columns, triage, composing and draft editing,
filing rules, layouts and themes. Each take starts from its own snapshot and writes an MP4, PNG and cue
file. Pass one feature name to record it separately. The later
`dev/assemble_demos.rb` command cuts selected ranges and aligns results with
music cues. See [Feature demos](demo/features/README.md) for recording,
assembly and the proposed Advantage Spots edit.
