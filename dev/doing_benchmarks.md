# Doing benchmarks

The performance goal is smoothness at 144 Hz, which gives a frame **6.94 ms**
to be painted in. That is a small enough number that where you measure it
decides whether the measurement means anything.

## Not on the development machine

Several agents compile in parallel workspaces on it. Measured there during an
ordinary session, the same unchanged code reported 3 ms and 291 ms for the
same frame, and the load average sat between 65 and 108 the whole time. A
number taken under that is a number about the compilers.

The benchmarks say so themselves rather than trusting whoever reads them:
each run reads the load average per core, and over 0.7 it stops judging worst
samples and judges medians instead. It does not disarm entirely — a gate that
switches off whenever the machine is busy never fires under `cargo test`,
which always follows a compile — but a run that prints the busy warning is
not evidence about this program.

## Proxima

`runner@Proxima.local` is the measuring instrument: an idle M1, 8 cores,
17 GB, reachable over ssh without a password. Runs there repeat to a tenth of
a millisecond.

Rust is installed for the `runner` user but is not on the default
non-interactive PATH, so export it:

```
ssh runner@Proxima.local
export PATH=$HOME/.cargo/bin:$PATH
```

Everything lives under `~/inboxctl-bench/`: `src-tree/` is the working copy,
`store/mail.db` the mailbox to measure against.

### The loop

From a workspace on the development machine:

```
rsync -a --exclude target --exclude .jj ./ runner@Proxima.local:~/inboxctl-bench/src-tree/
ssh runner@Proxima.local 'export PATH=$HOME/.cargo/bin:$PATH; cd ~/inboxctl-bench/src-tree && cargo build --release --bin inboxctl-uibench'
ssh runner@Proxima.local 'cd ~/inboxctl-bench && ./src-tree/target/release/inboxctl-uibench --db store/mail.db --shots shots'
```

Metal timestamp queries work over ssh, and so does the offscreen render: it
is the *surface* that needs a window server, not the device. `sips -Z 1500`
shrinks a 3024x1890 shot to something worth copying back.

The tree copies in about a second and a clean release build takes 1m20s;
after that the builds are incremental. `target/` and `.jj` are excluded
deliberately — the first is a different machine's artifacts and the second
would make a second working copy of the repo up there.

**Wait for the machine before believing a run.** The one-minute load average
stays inflated for minutes after a compile, which is exactly when you want to
run:

```
until [ "$(ssh runner@Proxima.local 'sysctl -n vm.loadavg' | cut -d' ' -f2 | cut -d. -f1)" -lt 3 ]; do sleep 20; done
```

A run that prints neither `WARNING` line is one to quote.

### The store

`inboxctl-uibench` measures against a real mailbox by default, because a
synthetic one has none of a real one's size or index shape. Take a copy
rather than pointing it at the live store — `VACUUM INTO` reads through a
read-only connection and writes only the new file, so the running app is
untouched:

```
sqlite3 "file:$HOME/.local/share/inboxctl/mail.db?mode=ro" "VACUUM INTO '/tmp/mail-copy.db';"
rsync -a /tmp/mail-copy.db runner@Proxima.local:~/inboxctl-bench/store/mail.db
```

2.5 GB copies in about 25 seconds, so there is no reason to trim it down.

## What there is to run

- **`inboxctl-uibench`** times the thread that paints. It drives the real
  widgets through typing, walking, scrolling every way the list scrolls,
  threading, marking, display rules, reading a long message, the sidebar and
  the `g` modal, and reports each step as the frame it costs. No window is
  opened: the frame is rasterized into a `Canvas`, and then — where there is
  a GPU to do it on — blitted by `src/gui/gpubench.rs`, which builds the
  presenter's own pipeline against an offscreen texture. That covers every
  part of putting a frame up except the surface itself.

  Two of its options need naming. **`--hold-seconds`** (5 by default) is how
  long the `holding j` scenario holds the key, and that scenario reports the
  whole cycle a repeat runs — the selection move, the repaint, the upload and
  the GPU's own pass — as the time between one message and the next.
  **`--shots <dir>`** writes three frames from that hold as PNGs, read back
  off the render target: the
  only way to see what was drawn on a machine that cannot open a window, and
  the difference between a timing for a frame and a timing for a pass that
  drew nothing.
- **`tests/ui_latency.rs`** runs that harness against the synthetic mailbox
  and fails on a missed frame. Ignored by default, like `perf`: `cargo test
  --release --test ui_latency -- --ignored --nocapture` for the numbers.
- **`inboxctl-bench`** and **`tests/perf.rs`** time the store: folder
  switching and the query planner, against a synthetic mailbox
  `bench_support` builds. `perf` is ignored by default, so a plain
  `cargo test` walks past it; ask for it with `cargo test --release --test
  perf -- --ignored --nocapture`.
- **`inboxctl-bench --rules`** sweeps the other input, the rules file, from
  ten lines to a thousand. A classification pass is reported in its two
  halves — the SQL narrowing, which is a query per rule over the whole
  store, and the fixpoint over what those queries returned — beside the
  display rules the window runs over one loaded list. Every row prints its
  per-rule cost next to its total, and that is the column to read: a
  per-rule number holding steady across the sweep is linear growth, and one
  that climbs is the ruleset costing more than the sum of its rules.

  The rules themselves come from `src/bench_rules.rs`, which reads the
  store's own senders, folders, subject words and tags and writes rules
  about them. A rules file of invented names would narrow to nothing and
  report the cheap case as the cost. `--rule-counts 1,10,100,1000` changes
  the sweep and `--rule-seed` re-rolls which names it draws; both stores
  work, so `--db` measures a real mailbox and the default builds a
  synthetic one.

  `inboxctl-uibench` sweeps the same display-rule counts through the
  widgets, which is the half `inboxctl-bench` cannot see: what a row
  carrying two hundred accumulated prefixes costs to paint, and to keep
  painting while the list scrolls.
- **`inboxctl-bench --mark --db PATH [--rules-file PATH]`** times what one
  `m u` costs the rules worker. It copies the store (the marks write), marks
  a message in INBOX unread and read in turn, and reports each step of the
  delta pass that follows. Without `--rules-file` the ruleset is
  `is:unread -> file Unread`.
- **`src/gui/stall.rs`** is not a benchmark. It wraps every event the live
  window handles and writes `stall: <what> held the window for <n>ms` into
  Developer › Debug messages for anything over 50 ms. It is what catches the
  paths nobody thought to measure.

## Reading the output

Rows are split by which thread runs them, because they fail differently. A
frame row is the window's own thread and is judged against 6.94 ms; miss it
and the display shows the previous frame again. A worker row runs on its own
thread with its own connection and is judged against 250 ms — a query that
takes a second leaves the window responsive and the list stale, which is
worth knowing and is not a stall. `no headroom` marks a frame past three
quarters of the budget: it holds while nothing goes wrong.

Which sample a row is judged on depends on how many it has. Under a couple
of hundred, the worst one counts — a single dropped frame is a single
visible stutter. Above that, the 99th percentile counts instead: a held key
takes a thousand frames in five seconds, and one of those being late is the
machine having a bad moment rather than the program stuttering. The `worst`
column still prints the worst.

The refresh rate is `REFRESH_HZ` in `src/gui/uibench.rs`, and every budget
follows from it. Change that one line to check a 60 Hz external display.

Scenarios run in sequence against one harness, so a new one must set up what
it measures — the search scenario leaves the list holding the handful of rows
its last keystroke matched, and a scroll measured after it is a scroll of an
empty list. Call `fill_list` first and print the row count. The same applies
to the body pane: leave a 632 KB message in it and the next scenario's frames
are about that message.

## What it does not cover

The harness paints the panes and blits them; it does not run the event loop,
the menu bar, the WebKit view that HTML bodies live in, or the surface. That
last one matters for how a blit reads: offscreen there is no swapchain and no
`Fifo` wait on the display's vertical blank, so the GPU numbers are what a
frame costs to produce and not when it appears. Those need the real
application.

Proxima is also the only place to run the live application, and it cannot be
started over ssh. An ssh session on macOS is a background session with no
window server: `launchctl managername` answers `Background`,
`SECURITYSESSIONID` is unset, and anything wanting a display fails outright —
`screencapture` with "could not create image from display". That holds for
every account, so it is not a question of which user owns the console.

Running the app needs a real login session. Connect with Screen Sharing as the
account that should own it and start it there; from a session that account
already holds, `open -a` from ssh hands off to it.

Seeing what that window shows is a second problem, and `screencapture` does
not solve it: it needs Screen Recording permission, which macOS re-asks of
every ssh-spawned process, and it returns black whenever the screen is
locked — which it is, on a machine nobody is sitting at. So the window
photographs itself instead, for a run that asks it to. `INBOXCTL_CAPTURE_DIR`
names a directory it watches; unset, no thread is spawned and nothing polls:

```
INBOXCTL_CAPTURE_DIR=/tmp/shots open -a inboxctl
touch /tmp/shots/now.request        # /tmp/shots/now.png appears beside it
```

It saves what the window rasterizes, which is every pane and modal, and not
what AppKit composites over it: the menu bar, and the WebKit view except
while a take is recording. A running take asks WebKit for a picture of the
HTML pane a dozen times a second and draws it into the frame where the view
stands, so a recording carries the message itself.

One thing Proxima cannot answer: with 17 GB of RAM against a 2.5 GB store,
the mailbox is entirely in the page cache after the first read, and dropping
the cache needs a privilege the `runner` user does not have. The cost of the
first search after a cold launch is unmeasured.

## Embedded editors

`task test:editors` copies this checkout to `~/inboxctl-editor-tests` on
Proxima and runs the adapter unit tests and real Kakoune/Neovim regressions.
It checks disk writes, prompt modes, Unicode input, selection and shutdown.
Both editor executables must be on the remote PATH.

Run the timing test separately after the build and other work have finished:

```
cargo test --lib live_typing_latency -- --ignored --nocapture --test-threads=1
```

Run that command on Proxima. It measures input through the complete buffer
report, with a 6.94ms p99 limit. `inboxctl-uibench` also measures applying and
painting child-editor reports, including cursor-only movement and text edits.
These are separate costs; the adapter test does not include drawing a window.

To measure only editor reports without a mailbox, run on Proxima:

```
cargo test --lib live_editor_report_latency -- --ignored --nocapture
```
