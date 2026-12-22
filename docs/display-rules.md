# Display rules

Display rules restyle how messages are listed — the **From** part and the
**message (subject)** part of a message list row — without changing
anything about the stored messages. The reading pane's header lines are
left alone. They live in `$XDG_CONFIG_HOME/inboxctl/display-rules` and are
edited in the GUI with **c d**; **Cmd-S** validates, saves, and
restyles the panes immediately. A line the parser rejects is written with
the rest and underlined in red; the rules in effect stay the last set that
parsed. Rules are evaluated only over the rows the
GUI has loaded (the message list and the shown message).

## Syntax

One rule per line; blank lines and lines starting with `#` are skipped.

```
<query> -> <action>[, <action>]...
```

## Query

- `<query>` — the normal message matcher, the same language as search and
  the rules file (see [Message rules](message-rules.md)): bare words,
  `from:`, `tag:`, `is:flagged`, `and`/`or`/`not`, regexes, named lists, …
  Conditions are joined by `and`, by a space, or by a comma, so
  `view:GitHub, s:"Run failed"` reads as a list. Only `thread:` scopes are
  rejected: a display rule must be answerable from one message's facts.
- `view:<name>`, this file's own term: the rule applies only while the
  message list is showing that view. Each kind of view names itself, so a
  folder and an account called `Fastmail` are two views:

  | view | written |
  | --- | --- |
  | a folder | `view:folder:Work/GitHub`, or bare: `view:GitHub` |
  | an account | `view:account:Fastmail` |
  | a tag | `view:tag:meta` |
  | a search | `view:query:is:unread` |
  | the unscoped list | `view:recent` |
  | any of them | `view:*` |

  A name with no kind is a folder, matched on the whole path or on any run
  of trailing segments, so `view:GitHub` is the GitHub folder wherever it
  hangs in the tree. `*` and `?` glob, so `view:Work/*` takes everything
  under `Work` and `view:tag:*` every tag. Several terms in one rule read
  as a list: the rule applies in any of those views. It selects the view,
  so it stands beside the message conditions and cannot be written under
  `or`, `not` or parentheses. A rule that names nothing else applies to
  every message the view holds.

  A view answers to every name it has. `/` in a folder seeds the search
  box with that folder, and a search names the folders, tags and accounts
  it asks for as well as itself, so `folder:GitHub failed` typed in the
  box is `query:folder:GitHub failed` and `folder:GitHub` both, and a rule
  written `view:GitHub` holds while it is on screen. A term the search
  rules out (`-folder:Archive`) names nothing.

## Actions

The same `<name> <value>` shape as rule actions, comma-separated. Each
takes an optional target, `:from` or `:msg`; without one it styles both
parts:

- `color[:from|:msg] <value>` — text color.
- `background[:from|:msg] <value>` (alias `bg`) — fill behind the text.
- `prefix[:from|:msg] <text>` / `suffix[:from|:msg] <text>` — a
  separating space is added unless the text already touches the
  boundary with whitespace.
- `rsuffix[:from|:msg] <text>`: a word pinned to the right edge of its
  column. Several on one part stack in the
  file's order with one space between. The run is fixed to the column's
  edge, not to the text: when a long subject scrolls sideways it moves
  under the run, and an `align`/`ralign` on the same part measures to
  the run's left edge.
- `match[:from|:msg] /regexp/ <modifier>...` — restyles just the text the
  regexp matches. Case-insensitive; `\/` is a literal slash and `\,` a
  literal comma (bare commas separate actions), like the rule language's
  regexes. One or more modifiers follow, in any order:
  - `color <color>` — the span's text color.
  - `background <color>` (alias `bg`) — fill behind the span.
  - `prefix <text>` / `suffix <text>` — text drawn around the span, as
    written: no separating space is added, and a quoted text may carry
    its own spaces. These two take no `color`/`background` of their own; the
    span's colors cover them.
  - `replace <text>` — what the span is drawn as instead of itself.
    `$1`, `$2`, … stand for the regexp's capture groups and `${name}`
    for a named one, `(?<name>…)`; write `${1}` where a bare `$1` would
    run into the text after it, and `$$` for a literal dollar. A group
    the regexp does not have stands for nothing.
  - `uppercase` / `lowercase` — the case the span is drawn in, applied
    after `replace`.
- `align[:from|:msg] /before/ /after/` — the whitespace between the two
  matches is stretched, so the `after` text starts on one column across
  every row the same action matched. Same regex conventions as `match`.
  A part is stretched once: the first `align`/`ralign` action whose pair
  matches wins.
- `ralign[:from|:msg] /before/ /after/` — the same gap, stretched until
  the `after` text ends at the right edge of its column instead, so
  `ralign /HELLO/ /WORLD/` over `HELLO WORLD` reads
  `HELLO⟨…⟩WORLD` with the `WORLD` against the edge. A row too long to
  fit keeps its own spacing.
- `column :<name> <text>`: what a custom message-list column holds for
  this message. The column is the one `message_list_format` lists as
  `:<name>` (see [Configuration](configuration.md)); capitals do not
  matter on either side, and a name no column carries draws nothing. A
  column no rule fills in the current view takes no width at all, so a
  column written for one folder costs nothing in the others. Last
  matching rule wins. No target.

Every `<text>` above is one token: a word, or a double-quoted string
when it holds spaces. It may be followed by `color <color>` and
`background <color>` (alias `bg`), in either order and each at most
once, and those colors are the text's own: `prefix:from "Hello world"
color red`, `rsuffix:msg "3 files" color green background #222`,
`column :ci FAIL color red`. The first token is always the text, so
`prefix color color red` draws the word `color` in red. A `<color>` is
a palette name, `#rrggbb` or `#rgb`.
- `show <text|html>` — which body version a matching message opens in
  (dual-format messages open in HTML by default). The pane's text/html
  toggle still switches afterwards; a version the message lacks is
  ignored. No target.
- `safe` — a matching message loads its images without the "load images"
  button, even with `block_images` on in the configuration. No target, no
  value. The button comes back for the next message, and a rule that
  stops matching re-blocks the shown one unless the button was already
  pressed for it.
  An image the message sizes one pixel square is held back even here,
  for as long as `block_1px` is on (see
  [Configuration](configuration.md)).
- `code` — a matching message is read for a verification code as it
  arrives, and a code found is handed to the system so the browser asking
  for one can offer it ("What the program answers" below says how it is
  handed over). No target, no value.

  ```
  subject:/(code|verif|sign.?in|log.?in)/ -> code
  ```

  The rule is the first filter; the reading is the second. A code is
  offered only when a sentence in the message names one (`your
  verification code is`, `Ihr Bestätigungscode`, `kod weryfikacyjny`, …)
  and exactly one value reads as it. A value scores for a code phrase
  just before it, for a line of its own, for large, bold, monospaced or
  letter-spaced type in the HTML, and for the subject; it loses for an
  order, invoice or tracking word beside it. Years, prices, dates, times,
  phone and card numbers, and anything in a link are never candidates.
  Two plausible codes offer neither.

  The code is bound to the sender's site only when the message also
  links to that site, so a borrowed sender address cannot bind a code to
  the real one.

  Only mail that arrives while the window is open is read, and only a
  delivery of up to 32 messages at a time. An `action` program that
  answers with a code for the same message is taken over this reading.
- `action <name>`: the program to ask what buttons a matching message
  gets. A bare name is a file in `$XDG_CONFIG_HOME/inboxctl/actions/`; an
  absolute path is used as written. No target. Several rules may name
  programs for one message; each is asked once, in file order. The
  contract is under **Message actions** below.

`<value>` is `#rrggbb` or a name: `red`, `green`, `yellow`, `orange`,
`blue`, `purple`/`magenta`, `cyan`, `pink`, `white`, `black`,
`gray`/`grey`. The names are the theme's — each theme file has a
`[palette]` table saying what its `red` is. `#rrggbb` is exact and never
re-read. Either way, a color the row under it would swallow is deepened as
it is drawn.

Every matching rule applies: prefixes and both kinds of suffix accumulate
in file order, and the last matching `color`/`background` wins per part. A
rule color on the From part overrides a per-address color set in the
address book.

`match` actions run in file order over the text the ones before them
produced, so an action can match what an earlier `replace` left behind:
`match /Re: / replace ""` followed by `match /^\[[^ ]+/ color blue` colors the
bracket the reply marker used to hide. Color is the earlier action's: a
later match falling inside a span already colored still rewrites its text
and keeps that color, and one reaching across such a span's edge is
dropped.

`align` and `ralign` read more than one row: the column is measured over
the rows on screen, like the sideways scrolling extent, so scrolling can
move it.

## Message actions

An `action` rule names a program that reads the message and answers with the
buttons to offer:

```
from:notifications@github.com subject:/^Run failed/ -> action github-ci
```

The buttons are drawn under the message's headers. Clicking one runs its
command; so does the button's number, or `a` followed by it.

The rule language does no capturing here. It decides which program to ask,
and the program decides everything else.

### What the program is asked

The message arrives as one JSON object on stdin:

```json
{ "id": 48213,
  "from": {"name": "GitHub", "addr": "notifications@github.com"},
  "to": [{"name": null, "addr": "me@example.com"}],
  "cc": [],
  "subject": "Run failed: Coverage - main",
  "date": "2026-09-07T17:00:07+02:00",
  "account": "Fastmail",
  "folder": "Fastmail/Github",
  "tags": ["ci"],
  "flags": ["seen"],
  "headers": {"list-id": "...", "message-id": "..."},
  "body_text": "...",
  "attachments": [{"name": "log.txt", "mime_type": "text/plain", "size": 4211}] }
```

`headers` carries every header by lowercased name, with a repeated one
(`Received`) joined by newlines. `flags` holds `seen`, `answered`, `draft`,
`flagged`, and `flagged:<n>` when the flag has a color. Attachments are
described, never carried.

### What the program answers

One JSON object on stdout, exit 0:

```json
{ "buttons": [{"label": "Retry", "command": "gh run rerun -R o/r 34135296307"}],
  "body": [{"text": "coverage failed\n", "color": "red"},
           {"text": "o/r"}, " run ", {"text": "34135296307", "bold": true}] }
```

Every field is optional.

`code` is a one-time code the program read out of the message — the
program's own reading, for a sender the built-in `code` action gets wrong.
When both name a message, the program's answer is taken. It is not
drawn: it is handed to the system, which offers it to the browser asking
for one, the way a code texted to the phone is offered.

```json
{ "code": "481923" }
{ "code": {"value": "481923", "domain": "accounts.example.net"} }
```

The object form binds the code to one site, and a bound code is offered
nowhere else — a page dressed up as that site is never handed it. Write
the bare string when the message does not say which site asked.

A code is a code: blank, longer than 32 characters, or carrying a line
break, it is refused and the program is told so under the message. So is
a `domain` that is not a host name.

macOS reads codes out of the notifications apps post, so this is what
inboxctl posts one for. `general.verification_codes = false` in the
settings file turns that off, and the system asks once whether inboxctl
may notify at all; refused there, no code is offered. Nothing is handed
over on Linux or Windows yet.


`body` is the block drawn under the buttons. It is one string:

```json
{ "body": "coverage fell to 71%\nthe threshold is 80%" }
```

or a flat list of runs, where a run is a string, or an object carrying
`text` and the attributes below:

```json
{ "body": [{"text": "hello", "color": "red"}, " ", {"text": "world", "color": "blue"}] }
```

There is no nesting. The block is one stream of text, and the newlines in
it make the lines, so a run may hold a newline and two runs may sit on one
line.

| attribute | value |
| --- | --- |
| `color` | a palette name or `#rrggbb`, as everywhere else in this file |
| `background` | the same, filled behind the run |
| `bold` | `true` or `false` |

An attribute this release does not know is ignored.

### Escapes

Any string is read for ANSI escapes, so a program can color a line by
printing instead of building objects:

```json
{ "body": "\u001b[31mFAIL\u001b[0m test_foo" }
```

The eight named colors become the theme's, the same `red` a display rule
gets, because a color chosen against one terminal's background need not
read on this one. `38;5;<n>` and `38;2;<r>;<g>;<b>` name a color exactly
and are kept exactly. Bold is read; every other escape is dropped, never
drawn.

This matters most for the other direction. A button's command is a tool the
reader chose, and `gh`, `git` and `cargo` all print their colors this way,
so their output arrives in the block with those colors intact.

Pressing a button replaces the block with what its command printed; a
command that fails shows its complaint there in red. A command that
printed nothing says so, and that stand-in lasts only while the message
stays open: coming back to the message shows the program's own block
again.


### When it runs

For the message the reader opens, and once for every message as it
arrives. The opened message keeps the answer for as long as it stays
remembered. A program that has not
answered within ten seconds is stopped, as is one still running for a
message the reader has moved away from.

Opening a message may run its programs.

Mail that lands runs them too, whether or not anyone is looking at it —
that is the half a code lives in, since the browser has asked for it long
before the message is read. Only `code` is taken from those runs; buttons
and a block are for a message on screen, and are read when it is opened.
Nothing that was already stored when the window opened is read this way,
and a delivery of more than 32 messages at once is a mailbox arriving, not
a code: the programs are not run over it.


Three things ask again. Writing a program does: the open message notices
within a couple of seconds and runs the new one, so a script fixed in an
editor beside the window answers for the message already on screen.
Escape does, when nothing is marked and no search is on screen: it reads the open message over, body
and programs both. Editing this file does, for every message at once.

### When it goes wrong

A program that is missing, is not executable, exits non-zero, or prints
something other than the expected JSON says so in red under the message,
naming the program. A script saved without `chmod +x` is the usual reason
one does nothing.

## Examples

```
nintendo -> color red, background #ffffff
Lion -> prefix:from 🦁
from:nintendo and tag:store -> suffix:msg 💸
from:billing@ or subject:invoice -> color:msg yellow
is:flagged and age:<1d -> prefix 🔥
subject:invoice -> match /\d+[.\,]\d\d/ color green
from:.*@corp.example -> match:from /corp/ color cyan uppercase
subject:release -> match /v\d+\.\d+/ bg #222222 prefix "[" suffix "]"
subject:jira -> match /([A-Z]+)-(\d+)/ replace "$1 #$2" color cyan
subject:"[MY PROJECT]" -> align:msg /\S/ /\[MY PROJECT\]/
tag:jira -> ralign:msg /\S/ /[A-Z]+-\d+$/
tag:github -> rsuffix:msg 🔀, rsuffix:msg "3 files" color green
is:flagged -> prefix:from "Hello world" color red background #222
view:GitHub, s:"Run failed" -> column :github ⤫ color red
view:GitHub, s:"Run succeeded" -> column :github ✓
view:account:Fastmail view:tag:meta -> color:from gray
from:newsletter@ -> show text
from:@github.com or addresslist:trusted -> safe
from:notifications@github.com subject:/^Run failed/ -> action github-ci
subject:/^\[deploy\]/ -> action /opt/ops/bin/deploy-actions
```
