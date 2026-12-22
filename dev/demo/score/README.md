# Keypress-driven GitHub demo music

```sh
pnpm --dir dev/demo/score install --frozen-lockfile --ignore-scripts
ruby dev/score_github_demo.rb
```

Requires Ruby, Node, pnpm, ffmpeg and ffprobe. This tool never launches inboxctl.
It copies the original video stream without re-encoding and adds stereo music.

The score follows the supplied `demo-themes` Strudel example: triangle plucks,
soft triangle chords, sine bass, filtered noise, `setcpm(60)`, and millisecond
`timeCat` proportions. Each Cmd-S changes harmony. Enter submits get chord
accents. Quiet transients follow typing, with melody on selected presses at
least 180 ms apart. Escape after the final save starts the closing chord.
The score does not quantize keypresses to a beat grid.

Outputs in `dist/github-demo/`:

* `keypresses.txt`: every keypress and explicit submit markers, in milliseconds.
* `keypresses.json`: key, context, frame and evidence for each event.
* `github-rules.strudel.js`: editable Strudel score. Stop after one pass.
* `github-rules-with-music.mp4`: original footage plus stereo AAC music.
* `github-rules.wav`: 48 kHz stereo soundtrack.
* `timeline.json`: harmonic changes and recording provenance.
* `audio-events.json`: scheduled Strudel notes for timing verification.
* `audio-check.json`: audio measurements before mastering.

The September 4 recording has no original keypress log. Its fallback extractor
matches visible cursor advances to the strings in `dev/demo_github_rules.rb`,
detects saves when the editor's edited indicator disappears, and uses reviewed
control frames for shortcuts and navigation. All 338 typed characters must
match, and all four saves must be found. The fallback accepts only that video's
SHA-256 checksum. These are first-visible-response times at 30 fps, with about
33 ms frame resolution; they are not OS key-down timestamps. Commands that
share a frame retain script order.

Extract only the timeline:

```sh
ruby dev/score_github_demo.rb --timeline-only
```

Reuse it when changing the composition:

```sh
ruby dev/score_github_demo.rb --timeline dist/github-demo/keypresses.json
```

For a new take, copy its recording and the harness's `.txt` timeline from
Proxima. The harness already logs the individual `send-keys` events and Cmd-S:

```sh
ruby dev/score_github_demo.rb --video /path/to/take.mp4 --timeline /path/to/take.txt --out dist/github-take
```

A matching `.txt` sidecar is selected automatically. Enter is a submit in the
search and folder-chooser scenes; newlines in the editor remain ordinary keys.
The composer requires four rule saves and an Escape after the final save.

Strudel patterns and SuperDough synthesize the music through an offline Web Audio
context. No samples are downloaded. WAV peak scaling and the final fade are
mastering steps outside the editable pattern. Strudel and SuperDough dependencies
are AGPL-3.0-or-later; retain their licensing requirements when distributing
the rendering tool.
