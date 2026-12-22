# Continuous feature demos

`dev/demo_features.rb all` opens one application on one disposable copy of the
source mailbox and configuration. It records ten chapter videos, then creates
`compilation.mp4` with music in the same command. Configuration edits, filing
rules, message changes, and search state remain available to later chapters.
Navigation between chapters is included in the recording.

```sh
task demo:full
```

That builds the demo binaries, records the chapters into `dist/demo` and
writes `dist/demo/compilation.mp4`. `OUT` records somewhere else, `MUSIC`
takes another soundtrack, and `RESUME=1` continues a session already in `OUT`.
The same run without Task:

```sh
ruby dev/demo_features.rb all --out dist/continuous-demo \
  --music assets/KetsaAdvantageSpots.mp3
```

The soundtrack defaults to `assets/KetsaAdvantageSpots.mp3`. `DEMO_MUSIC` or
`--music FILE` selects another path. A missing soundtrack is reported before
the app opens. Use `--record-only` to omit assembly.

| Chapter | What it shows |
|---|---|
| `overview` | Open a newsletter, write `is:unread -> count text blue` and watch the folder counts arrive, then read on down the inbox and switch folders. |
| `search` | Search GitHub mail, append a failed-run filter, then backspace that suffix to broaden the results again. |
| `display-rules` | Rewrite subjects and add colored PASS/FAIL labels, over the results the search left on screen. |
| `columns` | Reorder `message_list_format`, push the folder and date to the right edge, then move the run verdict into a custom column of its own, against that edge. |
| `triage` | Mark, move, flag, archive, undo and inspect the destination. |
| `compose` | Write, save, reopen and update a draft with From already configured. |
| `markup` | Open the HTML message, show the markup it was sent as, then reply to it in Markdown and watch the preview render what is typed. |
| `filing-rules` | Add `from:Alex -> file VIP/Alex`, inspect VIP mail, then add the GitHub repository filing rule. |
| `layouts` | Read the restyled list in four pane arrangements. |
| `themes` | Change colors with the accumulated rules and configuration still present. |

The three chapters that work on GitHub mail are not adjacent by accident.
A search is typed once, in `search`; `display-rules` and `columns` restyle
the list it left up, so the cut between chapters does not open on the
same query being typed again. `filing-rules` searches once more, four chapters
later, to find the mail its rule is about.

The final shot comes from the last chapter. Related searches retain their common
prefix and change the suffix. A different search replaces the previous query.
The composer uses `avery@xlii.space` and saves locally; both saves verify the
recipient, draft flags and body in the snapshot database.

## Before recording

Build the demo binaries, then run the script from your desktop session:

```sh
RUSTFLAGS="--cfg demo" cargo build --profile demo --bin inboxctl --bin inboxctl-cli
ruby dev/demo_features.rb all --dry-run
```

Use the generated bundle from `inboxctl-generator/scenarios/demo.toml`, described
in [Demo stores](../../demo-stores.md). It needs INBOX and Transactional messages,
mail from Alex, and GitHub notifications with successful and failed runs.
`DEMO_SOURCE` defaults to `~/demo`. The script copies that bundle once, clears
the rules, sets the opening layout, and configures a sender identity without
extra headers in the copy. It never changes the source bundle.

The copy's display rules start with one line, `from:nautil.us or the other
two -> safe`.
The three newsletters the inbox opens on carry their pictures inside the
message, and `block_images` holds even those back until a rule says the
sender is safe. The bodies come from mail that arrived in a subscribed
mailbox:
`dev/newsletter_fixtures.rb` takes the HTML out of a subscribed mailbox,
drops the trackers, writes every picture into the file and points every link
at the sender's front page, then `scenarios/demo.toml` names the files with
`html_file`.

The window opens without becoming the active application, so a take can be
recorded while you keep working: the harness drives it over the control socket
and never needs the keyboard. `ACTIVATE=1` brings it to the front instead, for
watching a take as it plays.

`DEMO_SERVER`, `DEMO_CLI`, `FPS` and `GEOMETRY` use the existing harness settings.
The default recording rate is 30 fps. Each chapter has an MP4, PNG and timeline.
The app stays open across chapter boundaries. Its snapshot name includes the
process ID. `KEEP`, `KEEP_WINDOW`, `DEMO_RUN` and `DEMO_SOCK` are unsupported.

Selected chapters can be recorded in one session without automatic assembly:

```sh
ruby dev/demo_features.rb compose filing-rules --out dist/draft-and-rules
```

## Recording on another machine

The takes drive a real window, and an ssh session on macOS has no window
server, so `task demo:full` over ssh fails before the first frame. It has to
run in a login session that account already holds. Write the command to a
`.command` file in that account's home and hand it over from ssh, which is
what `open` is for:

```sh
ssh someone@host 'open ~/run-demo.command'
```

The window records itself, so the screen may be locked and no Screen
Recording permission is asked for. Two accounts recording on one machine
stage under separate roots, and `DEMO_ROOT` moves one of them.

## Resume

```sh
ruby dev/demo_features.rb all --resume --out dist/continuous-demo
```

`session.json` identifies the continuous session and chapter order. Completed
chapters have an `edit-out` cue. On a partial resume, the script replays the
completed prefix without recording it to reconstruct application and mailbox
state, then records the remaining chapters. Later takes following an incomplete
chapter are archived and remade, since they depend on its state. Replaying takes
time, but preserves the completed videos. If every chapter is complete, resume
runs only the missing compilation. An existing completed compilation is kept.

Old independent recordings cannot be resumed into a continuous session. Choose
a new `--out` directory for them, or after changing the scripts or application.

## Automatic compilation

The runner calls the Ruby assembly module after recording. It fits complete
encoded takes to one pass of the soundtrack and prints each playback speed.
Encoded durations are used because dropped recording frames can make wall-clock
cue timestamps exceed the source video's duration. A changed automatic edit
plan is preserved as `.previous` before regeneration.

The output directory contains `compilation.mp4`, `compilation.mp4.edit.json` and
`compilation.mp4.json`. A failed assembly can be retried with the same `all
--resume` command. Completed videos are never overwritten.

To assemble existing chapters without launching the app:

```sh
ruby dev/assemble_demos.rb --compile dist/continuous-demo \
  --music assets/KetsaAdvantageSpots.mp3 \
  --out dist/continuous-demo/compilation.mp4
```

## Custom edits

Use the separate recordings and their `.txt` files in the assembly tool.
It never launches inboxctl.

```sh
ruby dev/assemble_demos.rb --plan dist/feature-demos/take-01 \
  --music assets/KetsaAdvantageSpots.mp3 --out dist/feature-edit.json
```

This writes a plan containing each full take between its edit markers. Review
and shorten those source ranges before fitting the 3:09.264 soundtrack. The
initial full takes may exceed its length. A shot can be repeated, divided into
several ranges, or replaced with a retake by editing its video and timeline paths.
Paths in a plan are relative to that JSON file, unless absolute.

Each shot has `video`, optional `timeline`, `in`, `out`, and `duration`.
`in` and `out` accept seconds or cue names. A repeated cue is addressed as
`{"cue":"verdict-style-key","occurrence":2,"offset":0.04}`. Occurrences start
at one; offsets are seconds. Numeric times need no timestamp file.

`duration` is the output slot length. Optional `speed` sets the playback rate
(1 by default; 2 plays twice as fast). Unused time holds its last frame. An optional `align` holds its first
frame long enough to place a source cue at an absolute music-timeline time:

```json
{
  "video": "feature-demos/take-01/compose.mp4",
  "timeline": "feature-demos/take-01/compose.txt",
  "in": {"cue": "body-written", "offset": -2},
  "out": {"cue": "draft-verified", "offset": 1},
  "duration": 10,
  "align": {"source": "draft-save-key", "at": 97.658}
}
```

This is a shot example, with its start determined by the durations before it.
Choose `at` within that shot's output interval. The check refuses a cue that
would need negative padding or a selected action that exceeds its slot. It
reports the source range, holds and output frames for every shot.

The plan's `music_in` is the soundtrack offset in seconds, initially zero. Its
`fps` is the integer output frame rate, initially 60. Frame positions are rounded
from cumulative output time so rounding errors do not accumulate between shots.
The first source determines output dimensions; later sources are scaled to fit
and padded if their aspect ratios differ. Source video audio is omitted. The
soundtrack is encoded as AAC, without looping or an added fade.

```sh
ruby dev/assemble_demos.rb --render dist/feature-edit.json --out dist/inboxctl-demo.mp4 --check
ruby dev/assemble_demos.rb --render dist/feature-edit.json --out dist/inboxctl-demo.mp4
```

Rendering encodes the selected shots as H.264, concatenates them, and adds the
music. It checks the final video frame count and writes the resolved source
ranges, holds, music offset and frame count to `inboxctl-demo.mp4.json`.

## How the chapters are fitted to the music

Advantage Spots was measured at nine eight-bar phrases and a closing
stretch: `Assembly::PHRASES` holds the phrase lines, `CLOSING` the end of
the track. The grid a chapter is cut to divides each phrase into
`SLOTS_PER_PHRASE` two-bar slots, thirty-six of them before the closing
excerpt.

Each chapter takes whole slots off that grid, as many as its recorded
length earns against the other chapters, with one slot the least any
chapter can have. A chapter twice as long as another gets twice the room,
so the film plays at about one speed throughout instead of holding a still
frame under a short chapter and racing through a long one. The compilation
prints what each one was given:

```
columns: full take at 1.73x in 39.246s music chapter (8 of 36 slots)
```

Chapters can be added or dropped with no edit to the timeline, up to the
thirty-six the grid holds. A chapter that runs long is worth shortening in
its own file: the fit pays for its room out of every other chapter's.

The closing excerpt is the last two seconds of the final chapter, held
over the stretch after the last phrase line.

## Verification

```sh
ruby dev/demo/feature_suite_test.rb
ruby dev/demo/continuous_test.rb
ruby dev/demo/assembly_test.rb
ruby dev/demo/utils_test.rb
ruby dev/demo/editing_test.rb
ruby dev/demo/typing_test.rb
```

The assembly tests encode short synthetic clips and verify cut positions, holds,
frame counts and the audio stream. They require ffmpeg and ffprobe. The feature
tests exercise copied configuration and stored-draft checks using sqlite3.
Live UI validation requires a recording from a desktop session. No application
code or frame-loop work is added by these Ruby tools.

Automatic compilation uses video durations because dropped recording frames can
make wall-clock cue times exceed the encoded video. It regenerates the automatic
edit plan on each run and preserves a changed previous plan as `.previous`. Use
`--render` for manually edited plans.
