# inboxctl rule & query language — design draft

Status: draft for discussion. Nothing here is implemented.

## Goals

- **One line per rule.** A rule must be writable ad hoc, from the client, in
  seconds. No blocks, no `require` preambles.
- **Rules are searches with actions.** The text left of `->` is exactly the
  search-box / query-folder language. The client flow for creating a rule is:
  type a query → see what it matches, live → append `-> <actions>` → save.
- **Client-local.** Rules run in inboxctl at ingest (and on demand for
  reclassification).
- **Everything is text.** Rules live in `~/.config/inboxctl/rules`, one per
  line.

## Non-goals

- Sieve compatibility (import may come later as a converter, not a dialect).
- Turing completeness. If a rule ever needs real logic, the plan of record is
  a separate escape hatch (embedded scripting).

## Examples first

```
# the GitHub example: capture org/repo, file under a templated path
from:notifications@github.com subject:/^\[(?<org>[^\/]+)\/(?<repo>[^\]]+)\] Run succeeded/ -> file ${org}/${repo}/Run Succeeded

# mailing list to its folder, seen
list-id:rust-users -> file Lists/Rust, mark read

# glob on a field plus an FTS bare word; f: shorthand for from:
f:ovh* faktura -> file Finance/OVH

# multiple conditions, or-groups, negation
(from:facebook.com or from:meta.com) -is:flagged -> file Noise/Meta, mark read

# size / age / attachment predicates; tag add/remove in one action
size>5M has:attachment -> tag big
in:Triage is:read -> tag -triage +done

# Dock icon: a dot while the boss has unread mail, unread INBOX as a number
from:boss@corp.example is:unread -> dot
tag:ci is:unread -> dot blue topleft small
from:oncall@corp.example -> dot red border orange
in:INBOX is:unread -> count
tag:work is:unread -> count green bottomleft
# Sidebar only: every folder shows how much unread mail it holds
is:unread -> count folder

# real server-side move, notification with template, future script hook
from=alerts@pagerduty.com -> move Ops/Pages, notify "page: ${subject}", sound alarm
from:billing@example.com subject:faktura -> script "~/bin/file-invoice.rb"

# exact match vs contains vs regex
from=alerts@example.com -> file Alerts
subject:"Run succeeded" -> tag ci
subject:/^\[.*\] (Run|Build) failed/ -> tag ci, flag

# no arrow = not a rule; this is what the search box and query folders use
from:nick@example.com has:attachment
```

## Terms (the condition language)

A line is a sequence of terms. Whitespace between terms means AND.

| Form              | Meaning                                                        |
|-------------------|----------------------------------------------------------------|
| `word`            | full-text match (FTS5, word-boundary) over from/subject/body   |
| `"some phrase"`   | full-text phrase match, word-bounded at both ends (`"your race"` does not match "your races") |
| `field:value`     | case-insensitive **full-word or glob** match on that field: `from:ovh` matches the word `ovh` only; `from:ovh*` matches `ovhcloud.com`. `*` = any run, `?` = one char; a value with no glob chars must match a whole word/segment (address fields segment on `@` and `.`) |
| `field="value"`   | case-insensitive **exact** match (whole field value)           |
| `field:/re/`      | **regex** match (Rust `regex` syntax, named captures allowed); the older `field~/re/` still reads |
| `size>5M` `size<10k` | size comparison (`k`/`M` suffixes)                          |
| `age>7d` `age<1h`  | age relative to now (`m`/`h`/`d`/`w` suffixes)                |
| `date>2026-01-01` | absolute date comparison (RFC 3339 date)                       |
| `date:today`      | the local calendar day holding now; SQL gets it as date bounds bound at run time |
| `is:unread` `is:read` `is:flagged` `is:answered` `is:draft` | flag state       |
| `has:attachment`  | at least one attachment                                        |
| `in:Folder/Path` or `folder:Folder/Path` | in this server folder or a materialized rule placement, in every account holding one |
| `account:name`    | limit to one account — the only term that does                 |
| `addresslist:NAME` | the sender's name or address, or a to/cc header, matches an entry of the named address list, read from its own file (see Named lists) |
| `subjectlist:NAME` | the subject matches an entry of the named subject list         |

**Field names resolve to headers.** `from`, `to`, `cc`, `subject` hit the
promoted columns; any other name (`list-id`, `x-github-repository`,
`delivered-to`, …) falls through to the key-value headers table by its
downcased name. New header in the wild ⇒ new field name, for free. `body`
targets the decoded text.

**One-letter shorthands** for the promoted fields: `f:` = `from:`, `t:` =
`to:`, `c:` = `cc:`, `s:` = `subject:`, `b:` = `body:`. If a future promoted
field clashes on first letter, it gets the shortest unambiguous prefix
instead. Shorthands are pure aliases — all sigils (`:`/`=`) work.

## Named lists

A recurring set of senders or subjects gets a name once and is referenced
from any number of rules or queries.

### Address lists

`addresslist:NAME` matches when an entry of
`$XDG_CONFIG_HOME/inboxctl/addresslists/NAME` matches any of the text
`from:`, `to:` and `cc:` read: the sender's name, the sender's address, and
the to and cc headers as they were written. The rules file names the list
and nothing else:

```
addresslist:VIP -> flag, tag vip
```

The file holds one entry per line; blank lines and `#` lines are skipped:

```
boss@example.com
*@family.example
"jane@corp.example"
/^ops-\d+@example\.com$/
```

- A bare line is a **word match**, the same word/segment semantics as
  `field:value`, and `*`/`?` glob within it.
- A quoted line is an **exact match**: the whole address, and nothing
  longer.
- A `/…/` line is a **regex** (Rust `regex` syntax). A line whose regex the
  engine refuses is matched as the literal text it is, and the editor marks
  it on save.
- All entries are case-insensitive.

A name no file backs is not a file error: the rule parses and matches
nothing, and `c a` is where the file gets written. `c a` lists the names
the rules use together with the files already on disk.

A rules file written by an older version, carrying
`addresslist NAME = a, b, c` lines, is migrated on load: each definition
becomes a file under `addresslists/` (unless one is already there) and the
line is removed from the rules file. Writing such a line now is a file
error naming the directory the entries belong in.

### Subject lists

`subjectlist NAME = …` is defined in the rules file, one per line, anywhere
in it, and `subjectlist:NAME` matches the subject only:

```
subjectlist CI = "Run succeeded", build*, /^\[.*\] (Run|Build) failed/

is:unread subjectlist:CI -> mark read, file CI
```

- Entries are comma-separated and evaluated case-insensitively, each in one
  of three modes: a bare or quoted entry is a **substring partial**
  (`boss@example.com` matches `the-boss@example.com.mx`); an entry with
  `*`/`?` is a **glob** with the same word/segment semantics as
  `field:value`; a `/…/` entry is a **regex**.
- List names share the atom charset with field names; `subjectlist` at the
  start of a line followed by a space reads as a definition, so a bare word
  cannot start a rule with that keyword.
- Referencing an undefined subject list is a file-level error (like any
  parse error); duplicate definitions of the same name are too.

## Operators & grouping

- Juxtaposition and the explicit `and` operator both mean AND. `or` binds
  looser; `-term` (or spelled-out `not`) negates; parentheses group.
- Precedence, tightest first: `-` · `and`/juxtaposition-AND · `or`.
- So `a b or c` parses as `(a AND b) OR c`; write `a (b or c)` for the other
  reading.

## Actions (after `->`)

Comma-separated, applied in order, all optional except that a rule must have
at least one:

| Action               | Effect                                                   |
|----------------------|----------------------------------------------------------|
| `file <path> [sort <key>] [limit <n>] [color <color>] [background <color>]` | place message under a **virtual** folder path (creates folders; templating allowed; a message can be filed many times). The path names no account, so one such folder holds every account's mail and stands beside the accounts in the folder list. A literal path is *declared*: the folder is listed even while nothing matches. `sort`/`limit` order and cap the folders a templated path names — see [Sorting and limiting a templated path](#sorting-and-limiting-a-templated-path). `color`/`background` color the folder's name and fill its sidebar row; when several rules color one folder, each half is the last rule's, in file order |
| `move <path>`        | **actual** IMAP/POP folder move on the server — physical location, so at most one `move` may apply per message |
| `archive`            | **actual** server move of the message to its account's archive folder (recognized by name: Archive, Archives, All Mail) from wherever it currently sits — except trash, so reclassification never resurrects deleted mail; combining with `move` is a conflict |
| `tag <±name>…`       | add/remove tags (m2m, no folder semantics): `tag ci`, `tag -ci`, `tag +urgent -needs-review` — bare or `+` adds, `-` removes |
| `thread <key>`       | messages whose key expands to the same text join one thread; see [Keyed threads](#keyed-threads) |
| `mark read` / `mark unread` | set the seen flag locally                         |
| `flag` / `unflag`    | set/clear the flagged state                              |
| `drop`               | delete the message (normal delete — server-side, to Trash semantics) |
| `priority <n>`       | not an action: the rule's priority (signed integer, default 0), used only to settle conflicts (see Evaluation semantics); a rule still needs a real action beside it |
| `forward <address>`  | forward the message to an address                        |
| `notify [message]`   | desktop notification; optional templated message, defaults to from/subject |
| `sound <name-or-path>` | play a named or file-path sound                        |
| `script <script>`    | run a script with the message; its output may yield further actions dynamically |
| `dot [<color>] [<corner>] [<size>]` | draw a dot on the Dock icon while at least one message matches |
| `count [icon\|folder] [<color>] [<corner>] [<size>]` | draw the number of matching messages on the Dock icon, on the sidebar folders holding them, or on both |

`dot` and `count` are the only actions answered over the **whole corpus**
rather than per classified message: the icon reports mail no window is
showing, so their queries usually want a narrowing of their own
(`is:unread`, `in:INBOX`, …). The marks are recomputed when the rules change
and whenever the sidebar counts refresh (new mail, marks, moves). The
display-rules file takes the same two actions (see `display-rules.md`); both
files mark the one icon and the one sidebar.

## Sorting and limiting a templated path

`file ${org}/${repo}` names as many folders as the mail expands it to, which
is what makes it useful and what makes it long. `sort` says how those
folders are ordered among themselves and `limit` how many of them the folder
list keeps:

```
# the five folders holding the most, most first
from:notifications@github.com subject:/^\[(?<org>[^\/]+)\/(?<repo>[^\]]+)\]/ -> file ${org}/${repo} sort count limit 5

# every folder, the busiest first
list-id:~/(?<list>.+)\.example\.com/ -> file Lists/${list} sort count

# three folders, and with no sort that means the first three by name
from:/@(?<org>[^.]+)\./ -> file Vendors/${org} limit 3
```

Both are optional, either order is accepted, and each may be given once.

**The keys.** `name` is A first, `date` is the newest message in the folder
first, and `count` is the fullest folder first — each key leads with what a
reader is looking for. A `-` turns that around: `-date` puts the folder
nothing has arrived in for longest at the top.

**What is ranked.** Every level the path expands, at each level against its
own siblings. `file GH/${org}/${repo} sort count` orders the repos inside
each org **and** the orgs among themselves. An org is ranked by its largest
repo count; `sort -count` uses its smallest repo count. Date sorting uses the
newest message beneath the org. A level the path spells out names one folder under each
parent and has nothing to order, so `GH` keeps the place its name gives it.
Folders no rule ranked follow the ranked ones, in name order.

**Against the reader's own order.** The sidebar's saved order names every
folder — moving one folder records the whole tree — so it would otherwise
pin the folders a rule sorts to wherever they stood when the reader last
moved something. A ranked folder ignores the saved order and cannot be
moved by hand; everything the rules leave unsorted is the reader's to
arrange.

**What a limit does.** It takes the folders past the nth out of the folder
list. It does not unfile anything — the messages are still filed there and
still answer a search, so the folder comes back on its own as soon as its
mail ranks it high enough again, and dropping the `limit` brings it back
whole. `limit 0` files nowhere at all, so a limit is a count of one or more
and `limit 0` is an error.

**When it is worked out.** Over the whole store, after a classification pass
has written its placements — a delta pass that touched three messages still
ranks against everything, because a folder's place is not something three
messages can settle.

**A path that reads like a modifier.** The modifiers are taken off the end of
an unquoted path, so `file Reports sort count` files into `Reports`. A folder
of that name is written in quotes: `file "Reports sort count"`. A `sort` or
`limit` followed by something that is not a key or a count is an error.

## Where a count lands

`count` writes its number on two surfaces, named as bare words before the
style modifiers:

- `icon` — the Dock mark, drawn like a `dot` with digits in it.
- `folder` — the counter beside each sidebar folder holding matching
  messages, and beside the account holding them. The style modifiers say
  nothing here; the tree draws a plain number.

Naming neither asks for both, so a bare `count` marks the icon and the
tree together. Every folder-counting rule feeds the same tree numbers, each
message counted once, and a folder no rule counts shows nothing — the
sidebar has no numbers of its own, so a rules file without a
folder-counting `count` lists its folders bare.

Both are drawn onto the icon rather than handed to the system badge, which
only takes text and only ever appears red in the top-right. They are drawn
where and how that badge would be — flush in the icon's corner, at its
scale — so a `dot` is simply a counter without the digits, and a `count` is
a pill wide enough for them. The modifiers, in any order and each optional,
say what it looks like:

- `<color>` — a palette name or `#rrggbb`, default the system notification
  red. A `#` that reads as `#rrggbb` is that color; any other `#` still
  starts a comment, so `dot blue # my note` works too.
- `<corner>` — `topright` (default), `topleft`, `bottomright`, `bottomleft`.
- `<size>` — `small`, `medium` (default), `large`.
- `border <color>` — a ring around the mark, in a palette name or
  `#rrggbb`. The one modifier taking an argument, and the one no mark has
  until a rule writes it: a mark that names no border is drawn bare.

Every matching rule contributes its own mark, in file order (the rules
file's first, then the display rules'). Marks sharing a corner line up in a
row growing inward from it, three per corner at most — a fourth match in the
same corner is dropped, so put competing marks in different corners.

Two rules asking for an identical dot draw one. `count` rules asking for an
identical mark share one counter, each message counted once, so several
rules can feed one number — or several numbers, by asking for different
corners or colors. A counter nothing matched is left off the icon, and past
999 one reads `999+`.

Implementation status: `file`, `tag`, `mark`, `flag`, `dot`, `count`, and
`archive` are executed. `move`, `drop`, `forward`, `notify`, `sound`, `script` are
**declared in the grammar and AST from day one but no-ops** until their
subsystems exist (server write-back, notifications, scripting) — parsing and
dry-run preview accept them so rules written today keep working verbatim
later.

`script` contract (future): receives the raw message (and match context) on
stdin or via argv path; exits 0 with a list of actions **in this same action
syntax** on stdout (e.g. `tag ci, file CI/Failures`) — chosen over JSON
because scripts are written by humans and printing an action line is the
easiest thing a script can do, testable by running it in a terminal. This is
also the deep-analysis hook: a script can parse the body, compute something
the grammar can't (e.g. extract an invoice amount) and emit
`file Finance/2026/Q3, tag invoice-large` accordingly. Actions are applied
as if written in the rule — nested `script` excluded to keep evaluation
bounded. Script-produced facts participate in fixpoint evaluation like any
others. Non-zero exit or unparsable output = rule error logged, message
unaffected.

Path templating: `${name}` / `${1}` interpolate named/positional captures from
the rule's regex terms; `${from.domain}`-style field accessors are a possible
later addition. Referencing a capture that no regex in the rule defines is a
**parse-time** error. In a template's literal text, `\/` yields a plain `/`
(so the regex habit of writing `\/` for `/` does what it looks like), `\` a
literal backslash, `\,` and `\#` put those characters in a bare path (they
would otherwise end the action / start a comment), and `\$` a literal `$`.
Unknown escapes keep the backslash, like in quoted strings. Expanded paths
are normalized: repeated `/` collapse and leading/trailing separators fall
away, so `GH/${org}//${repo}` and `GH/${org}/${repo}` file identically.

## Evaluation semantics (unordered, RETE-style)

Rules are an **unordered set**, not a pipeline. There is no rule order, no
`stop`, no first-match-wins: every rule whose condition matches fires, and
the same ruleset produces the same result regardless of how rules are listed
or stored. Filing one message under multiple folders is the normal case.

- **Actions accumulate** across all firing rules (placements are
  many-to-many by design).
- **Derived facts can re-trigger matching.** Conditions may reference
  rule-produced state (`tag:x`, `in:Folder`), so firing a rule can enable
  another. Evaluation runs to a **fixpoint**: repeat until no rule produces a
  new fact. Each (rule, message) pair fires at most once and actions only
  ever *add* facts during a pass, so the fixpoint terminates; the engine
  additionally caps iterations and reports the offending rules if the cap is
  ever hit. Each iteration checks every rule against the same snapshot of
  the facts, then applies what matched; a fact a rule adds is first visible
  to the next iteration. So `-tag:x` reads the same state whether the rule
  that adds `x` is listed above it or below it.
- **Conflicting actions are an error, not a race.** Because there is no
  order to break ties, rules yielding contradictory physical outcomes for
  one message — two different `move` targets, `mark read` + `mark unread`,
  or `tag +x` + `tag -x` — are reported as a classification conflict for
  that message: the conflicting pair is not applied and the message gets the
  built-in `conflict` tag, so a `tag:conflict` query folder surfaces every
  message needing review. Virtual actions (`file`, additive tags) never
  conflict.
- **`priority <n>` settles conflicts, nothing else.** Each rule has a
  priority (default 0). Every contested outcome (the mark, the flag, a
  tag's add/remove, and the message's location, where `move`, `archive` and
  `delete` compete together) weighs only the actions of the highest
  priority that asked for it; a conflict remains only when actions of that
  one priority disagree. Matching is untouched: all rules still fire, the
  fixpoint is the same, and the lower rule's non-conflicting actions apply.
  The outcome still does not depend on rule order: priority is written on
  the rule, not read from its position. Without it, keeping a broad rule
  out of a narrow rule's mail means negating the narrow condition in the
  broad rule, which does not scale.
- **No retraction.** If a rule's condition holds when it is checked during a
  pass, it fires — period; nothing un-fires it later in that pass, even if
  another rule changes the state its condition read. Oscillation ("two rules
  swapping a fact in and out forever") cannot happen within a pass: each
  (rule, message) pair fires at most once and the fact set only grows, so
  evaluation is monotonic. Contradictory writes to mutable state fall under
  the conflict rule above instead of looping.
- If no rule filed the message anywhere, it gets the default placement
  mirroring its server folder (INBOX stays INBOX).
- Editing the ruleset ⇒ reclassify: drop all rule-derived placements/tags
  and re-run to fixpoint over stored messages. Placements are disposable
  derived data; the flat `messages` table is never touched by rules.
- **A `file` target written literally is declared, and a declared folder is
  listed whether or not anything matches** — the folder list reads as the
  filing scheme the rules describe, so `is:unread -> file Unread` shows an
  empty `Unread` when everything is read. Drop the rule and the folder goes
  with it (once nothing is filed there). A templated target
  (`file GH/${owner}/${repo}`) is not a path until a message expands it, so
  those folders still appear with the first message filed into them.
- Anything that changes what the rules read — a mark, a move, a sync that
  brings in mail or fresh flags — triggers a reclassification, so placements
  track the mail rather than the last time the ruleset was edited.
- The same expression grammar evaluated *live* (not at ingest) backs the
  search box and query folders; those never write placements.

**Rule identity.** A rule has no name and no meaningful position: its
identity is a content hash of its normalized text. The client edits rules as
free-floating entities under that ID; a UI page may *display* them in some
order, but order is presentation only. Duplicate rules dedupe naturally.

## Lexical details

- `#` starts a comment (full-line or trailing). Blank lines ignored.
- Double-quoted strings; `\"` and `\\` escapes. Quotes required when a value
  contains whitespace, `)`, `,` or a leading `-`.
- Regexes are `/`-delimited with `\/` escape; Rust `regex` crate semantics,
  case-insensitive by default, `(?-i)` opts out.
- Folder paths in `file` need quotes only if they contain a comma; `/` is the
  hierarchy separator; segments are otherwise free-form UTF-8. Templates use
  the escapes listed under Path templating.
- One rule per line; a trailing `\` continues to the next line for the rare
  long rule (kept out of examples on purpose — the target is one line).

## Errors

- Parse errors report line, column, and a caret with a one-line message
  ("unknown action `flie` — did you mean `file`?"). A rules file with any
  error is rejected as a whole; the previous good ruleset stays active.
- The client validates before saving and previews matches ("would have
  matched 37 of the last 1500") — same evaluator, dry-run mode.

## Grammar (EBNF-ish)

```
line      := comment | listdef | rule | continuation-joined rule
listdef   := "subjectlist" ident "=" entry ( "," entry )*
entry     := bareword | string | regex     (glob chars in a bareword = glob)
rule      := expr "->" actions
query     := expr                          (search box / query folders)

expr      := or
or        := and ( "or" and )*
and       := unary ( "and"? unary )*       (juxtaposition = AND)
unary     := "-" unary | "not" unary | "(" expr ")" | term

term      := comparison | flagterm | "date:today" | fieldterm | word
fieldterm := field ( ":" value | "=" value | "~" regex )
comparison:= ("size"|"age"|"date") (">"|"<"|">="|"<=") scalar
flagterm  := "is" ":" flagname | "has" ":" "attachment"
field     := ident ( "-" ident )*          (header-name charset)
value     := bareword | string
word      := bareword | string

actions   := action ( "," action )*
action    := "file" path filemod* | "move" path | "archive" | "tag" tagspec+
           | "mark" ("read"|"unread") | "flag" | "unflag"
           | "drop" | "forward" address
           | "notify" string? | "sound" (ident | path | string)
           | "script" string
           | "dot" markmod* | "count" (surface | markmod)*
           | "thread" path
           | "priority" signed-digits    (at most once; not an action)
filemod   := "sort" sortkey | "limit" digits    (each at most once)
sortkey   := "-"? ("name" | "date" | "count")
markmod   := color | "topleft" | "topright" | "bottomleft" | "bottomright"
           | "small" | "medium" | "large" | "border" color
surface   := "icon" | "folder"
tagspec   := ( "+" | "-" )? ident          (bare or "+" adds, "-" removes)
path      := pathword | string             (may contain ${capture})
address   := bareword | string
```

Implementation note: single hand-rolled lexer + `winnow` (or recursive
descent) parser into the native `Pred` / `Action` AST; the evaluator consumes
the AST only and never sees this syntax. Everything the grammar can express
must be representable in the AST — the AST, not the text, is what query
folders and reclassification store and replay.

## Resolved decisions

1. `field:value` = full-word or glob (`from:ovh` word-only; `from:ovh*`
   prefix). No bare-substring sigil; regex covers anything glob can't.
2. One-letter shorthands exist for promoted fields; shortest unambiguous
   prefix on clash.
3. Evaluation is unordered and RETE-like (see semantics): no `stop`, no rule
   order, conflicts are errors unless `priority` settles them.
4. No `discard` — every message keeps its default server-mirroring
   placement.
5. Rules have no names or positions; identity is a content hash, ordering is
   presentation-only client concern.

6. Conflicting-action pairs are withheld and the message gets the built-in
   `conflict` tag for review (`tag:conflict` as a query folder).
7. No retraction: a rule that fires, fires. Monotonic single-fire evaluation
   makes in/out oscillation impossible within a pass; contradictions surface
   as conflicts instead.
8. `script` outputs action syntax (not JSON): human-authored, terminal-
   testable, and the hook for deep body analysis (compute invoice amount →
   emit `file` accordingly).

## Thread scope

Motivating rule — mute a thread:

```
is:unread thread:tag:ignore -> mark read, file Muted
```

Cross-message predicates break the "every message is an independent working
memory" property, so they get a contained design of their own.

### Thread identity

- `thread_id` is computed at ingest from `Message-ID` / `References` /
  `In-Reply-To` (union-find over the reference graph; the headers are
  already stored). It is **intrinsic**: a message's thread never changes,
  so it is a plain fact column like `from_addr` — and doubles as the UI's
  auto-group-by-thread key.

### Keyed threads

`thread <key>` adds edges to that graph. The key is a template; every
message whose rules expand the same key is unioned in the same pass as the
header tokens, under a NUL-prefixed token no Message-ID can collide with.
Keys own no message, so they add no `parent_id`.

Headers win over keys. A message with `In-Reply-To` / `References`, or one
in a header component of two or more messages, has its keys ignored. A
number shared by two unrelated conversations (a GitHub badge link holds a
hex run that is all decimal digits) would otherwise merge both threads.

Keys are not classification output. `thread_id` is read by `thread:` and
by the chunker, so keys have to exist before classification runs:

- A rule with a `thread` action may read intrinsic facts, manual tags and
  the server folder, and the clock. The parser rejects `is:`, `flag:`,
  `thread:` and `thread_id:` on it (`thread_key_blocker`).
  Key rules run alone, so `tag:` and `in:` see no rule output: no
  rule-produced tag or placement can feed a key, and no key can depend on
  a `thread:` rule.
- When a key rule reads `tag:` or `in:` (`thread_keys_read_state`), the
  messages on `reclassify_queue` are looked at again: tag edits and moves
  enqueue. `record_thread_keys` replaces a scanned message's keys and bumps
  the generation only on a real change, so the rows rethreading enqueues
  settle after one extra look.
- `refresh_thread_keys` runs those rules alone (`thread_key_rules`) over
  the messages `thread_key_scan` does not list, and stores the result in
  `thread_keys`. `meta.thread_keys_for` holds a fingerprint of the rules
  and the lists they name; a different fingerprint empties both tables.
- A key added or dropped bumps `meta.thread_keys_generation`, which the
  thread marker includes, so the next `ensure_threads` regroups and
  enqueues the rows that moved.
- `age` and `date:today` are judged against `thread_key_scan.scanned_at`,
  the moment the rules first looked at the message. A rescan (a queued tag
  edit or move) reuses that moment, so a key never lapses as mail ages. A
  new fingerprint empties the scan table, so a saved rule judges the whole
  store against the save.
- The rules worker runs `refresh_thread_keys` before `ensure_threads`. A
  sync rethreads without the rules; the Delta job that follows adds the
  new mail's keys and regroups again.

### Scoped predicates

- `thread:<term>` means "**some** message in this thread matches `<term>`":
  `thread:tag:ignore`, `thread:is:flagged`, `thread:has:attachment`,
  `thread:from:boss@example.com`. Any single-message term nests after the
  prefix (the term keeps its own sigils, so colons stack); `thread:` is the
  only scope for now and does not nest into itself. A plain value with no
  further sigil (`thread:foo`) is NOT a scope — it falls through to the
  generic header rule and searches a literal `Thread:` header, like any
  unknown field name.
- `thread_id:<id>` is the whole conversation by the store's own thread id
  (`COALESCE(thread_id, id)`), planned as a SQL slot like `account:`. It is
  what the window writes for the `s t` key; a rules file cannot know the id,
  so nothing there should carry one.
- `id:<id>` is one message by its store id, planned into the `ids` slot the
  MCP server also fills; two different ids in one conjunction match nothing,
  as two `thread_id:`s do. Same caveat: a rules file has no id to write.
- In the search box the same syntax finds thread-mates: `thread:has:attachment`
  returns every message whose thread contains an attachment — i.e. whole
  threads, not just the messages carrying the attachment.
- Scoped terms match against **thread aggregates**, not by re-evaluating
  sibling messages inline.

### Evaluation: rounds with barriers (semi-naive)

Cross-message rules turn the fixpoint into iterated rounds:

1. Compute thread aggregates (which tags/flags/senders exist per thread)
   from current fact state — stored **and** derived-so-far.
2. Classify every message against that **frozen snapshot**. Messages stay
   independent within a round — this is where parallelism lives; the
   barrier between rounds is the only synchronization.
3. Merge newly derived facts into the aggregates; repeat until a round
   derives nothing new. Convergence is bounded by the longest derivation
   chain (2–3 rounds in practice), and guaranteed by the same monotonicity
   rules as today: rules fire at most once, facts only accumulate,
   removals are deferred.

Determinism: because each round reads a frozen snapshot, the result is
independent of evaluation order — same confluence argument as the
single-message engine.

### Negation over thread facts

`-thread:tag:done` is non-monotone: a later round could derive the tag that
would have blocked the rule. Policy (consistent with `is:unread` today):
**negated cross-message predicates read the round-start snapshot, and fired
rules never un-fire.** Deterministic and terminating; occasionally stale
within one run, self-correcting on the next classify/ingest. Contradictory
cross-message outcomes fall under the existing conflict rule.

### Manual vs. derived tags — the real prerequisite

Today every tag is rule-derived and wiped on reclassify. Muting a thread by
hand (`tag:ignore` applied in the client) must **survive** reclassification.
So tags split into two classes:

- **manual** — applied by the user, sacred: never touched by reclassify,
  stored with a `manual` marker (or separate table).
- **derived** — produced by rules, disposable, rebuilt every run.

Predicates (`tag:`, `thread:tag:`) see the union; `tag -x` in a rule cannot
remove a manual tag (that surfaces as a warning in the classify output).
Manual tags are applied with `inboxctl-cli tag <id> <±name>...` (adding
upgrades an existing derived tag to manual; `-name` removes only manual
rows).
