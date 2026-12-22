# Message rules

Rules live in `$XDG_CONFIG_HOME/inboxctl/rules` (`~/.config/inboxctl/rules`).
**c r** opens the file, **Cmd-S** validates and applies it. Saving
reclassifies the whole store in the background while the panes stay live.
A line the parser rejects is written with the rest and underlined in red;
the rules in effect stay the last set that parsed.

## Syntax

A rule is one line: a query, an arrow, and what to do with what it matched.

```
from:notifications@github.com -> file GitHub, mark read
```

The text left of `->` is the same language the search box speaks. A line
with no arrow is a query, which is what the search box and query folders
use.

## Matching

### Words and phrases

| Written | Matches |
| --- | --- |
| `invoice` | the word *invoice* in the sender, subject or body |
| `"run succeeded"` | that phrase, bounded at both ends — it does not match *run succeeded quickly* |
| `ovh*` | words starting *ovh*; `*` is any run, `?` is one character |

### Fields

| Written | Matches |
| --- | --- |
| `from:ovh` | the whole word *ovh* in the sender |
| `from:ovh*` | *ovhcloud.com* — a glob over the sender |
| `from:"partial text"` | that text anywhere in the sender |
| `from="alerts@example.com"` | the sender, exactly and entirely |
| `from:/^ci-.*@example/` | the sender against a regular expression; the older `from~/…/` still works |

`from`, `to`, `cc`, `subject` and `body` have one-letter forms: `f:`, `t:`,
`c:`, `s:`, `b:`. **Any other name is a header**, matched by its downcased
name — `list-id:rust-users`, `x-mailer:thunderbird*`, `delivered-to:me@`.

`from:` matches the display name as well as the address.

### Flags, folders, tags

| Written | Matches |
| --- | --- |
| `is:unread` `is:read` `is:flagged` `is:answered` `is:draft` | flag state — these five names only |
| `flag:4` `flag:urgent` `flag:0` | one of the nine numbered flags, by digit or by its configured name. `flag:0` is a flag with no number; `is:flagged` matches all of them |
| `has:attachment` | at least one attachment |
| `in:Work` (or `folder:Work`) | that folder and everything under it, in every account that has one — add `account:` to mean one of them |
| `tag:ci` | a tag, whether a rule or you applied it |
| `account:personal` | one account |

### Size, age, date

`size>5M`, `size<500k` — `k` is 1024, `M` is 1024², a bare number is bytes.

`age>7d`, `age<1h` — the suffix is required: `m` minutes, `h` hours, `d`
days, `w` weeks.

`date>2025-01-01` — `YYYY-MM-DD`, read as UTC midnight.

Only `>`, `>=`, `<` and `<=`, and only on these three names.
`size:5M` with a colon is **not** a comparison — it is a search of a header
named *size*, and will quietly match nothing.

`date:today` is the one colon form: mail dated today, midnight to midnight
in the local time zone.

### Ids

`id:<id>` matches one message, by the id the store gave it — the id the
MCP server hands out. `thread_id:<id>` matches the messages of one
conversation, by the id the store gave that thread. It is what the `s t`
key writes into the search bar. A rules file has no use for either, since
the ids are the store's own.

### Threads

`thread:` scopes a term to the whole conversation: it matches when **some**
message in the thread does.

```
is:unread thread:tag:ignore -> mark read, file Muted
```

`thread:tag:x`, `thread:is:flagged`, `thread:from:boss@`,
`thread:size>5M` — anything with a sigil of its own nests after it.
`thread:` does not nest inside itself, and a plain `thread:word` is not a
scope at all: with no second sigil it reads as a search of a header named
*Thread*.

### Combining

Terms side by side mean *and*, and so does a comma between them; `or`
binds looser; `-` or `not` negates; parentheses group.

```
(from:facebook.com or from:meta.com) -is:flagged -> file Noise, mark read
```

`a b or c` reads as `(a and b) or c`. The operators are lowercase — `AND`
and `Or` are ordinary words, so searching for the word *and* needs no
quoting but writing `AND` will not negate or join anything.

### Address lists

A set of senders gets a name once and is used from any number of rules.
The rules file names the list; the senders live in a file of their own,
`$XDG_CONFIG_HOME/inboxctl/addresslists/<NAME>`.

```
addresslist:VIP -> flag, tag vip
```

**c a** lists every address list the rules name and opens the one you pick;
**Cmd-S** saves it and runs the rules again. A name no file backs yet is on
that menu too: picking it writes the file.

One entry per line, `#` for a comment:

```
boss@example.com
Nautilus
*@family.example
"Mindomo Team"
/^ops-\d+@example\.com$/
```

A bare line matches whole words, with the same word and segment rules as
`from:value`, and `*`/`?` glob. A quoted line matches a whole value and
nothing longer. A `/…/` line is a regular expression. All of them match
case-insensitively.

An entry is tried against the same text `from:`, `to:` and `cc:` read: the
sender's **name**, the sender's **address**, and the to and cc headers as
they were written. So `Nautilus` matches a letter from
`Nautilus <newsletters@nautil.us>` on the name, and `"Mindomo Team"`
matches that sender's name exactly.

### Subject lists

A set of subjects is named in the rules file itself, anywhere in it:

```
subjectlist CI = "Run succeeded", build*, /^\[.*\] (Run|Build) failed/

is:unread subjectlist:CI -> mark read, file CI
```

An entry is a substring by default, a glob if it contains `*` or `?`, and a
regular expression between slashes. Entries are separated by commas, may
contain spaces, and all match case-insensitively. Naming a subject list
that is not defined is a file error; so is defining one twice.

## Actions

Comma-separated, after the arrow. A rule needs at least one.

| Action | Effect |
| --- | --- |
| `file <path> [sort <key>] [limit <n>] [color <color>] [background <color>]` | Files the message under a virtual folder. The path names no account: `is:unread -> file Unread` makes one `Unread`, holding what every account filed there, and the folder list draws it beside the accounts rather than under one. A message can be filed in several places, and a literal path is *declared* — the folder is listed even while nothing matches it. `sort` and `limit` order and cap the folders a templated path names. `color` and `background` color the folder's row in the sidebar. |
| `tag <±name>…` | `tag ci`, `tag -ci`, `tag +urgent -needs-review`. Bare or `+` adds, `-` removes. |
| `mark read` / `mark unread` | Sets the seen flag. |
| `flag` / `unflag` | Sets or clears the flagged state. |
| `flag 4` | Flags, and gives it the fourth numbered flag. `flag` on its own leaves the flag unnumbered; `unflag` clears the number with the flag. |
| `move <path>` | Moves the message to that folder on the server, in its own account, from anywhere except trash. The target is a mailbox the account has, checked when the file is saved; a message already in the target stays put, so reclassifying moves it once. |
| `archive` | Moves the message to its account's archive folder — from anywhere except trash, so reclassifying never resurrects deleted mail. |
| `delete` | **Deletes the message permanently. This cannot be undone.** It is not moved to trash: it leaves the store at once and is expunged from the server on the next sync. It works in every folder, trash included. On Gmail an expunge only takes the folder's label off, and the message stays in All Mail. |
| `dot [color] [corner] [size]` | Draws a dot on the Dock icon while anything matches. |
| `thread <key>` | Puts every message with the same key in one conversation. See *Grouping threads by a key*. |
| `priority <n>` | Settles disagreements with other rules. When rules ask for opposite things on one message, the rule with the higher number wins, and the others still do everything else they ask. A rule without `priority` has 0; the number may be negative. See *How rules combine*. |
| `count [icon\|folder\|folder:<path>] [color <color>] [background <color>] [color] [corner] [size]` | Draws the number of matching messages on the Dock icon, beside the sidebar folders holding them, beside one named folder, or on both surfaces. `color` and `background` paint the sidebar's number, and a bare color word styles the icon mark. |

### Coloring a filed folder

`color <color>` colors the folder's name in the sidebar and `background
<color>` fills its whole row, both taking a palette name or `#rrggbb`. A
templated path colors every folder it expands to:

```
from:oncall@corp.example -> file Alerts color red
from:notifications@github.com subject:/^\[(?<org>[^\/]+)\]/ -> file GH/${org} background #303040 sort count
```

Several rules may file into one folder. Each half is the last rule's word
on it, in file order: a rule below one that set `color red background
blue` can say `background green` and the name stays red. A `#rrggbb` here
is a color, and any other `#` after the path still opens a comment.

### The Dock badge and the folder counts

`dot` and `count` are the only actions answered over the **whole store**
rather than per message — the icon and the folder tree report mail no window
is showing — so their queries usually want a narrowing of their own. Writing
one in the display rules file is an error. Mail in a folder the
rules stay out of is left out of both: the trash, the folders
`ui.hidden_folders` keeps off the tree and the ones `ignored_folders` never
syncs.

```
from:boss@corp.example is:unread -> dot
tag:ci is:unread -> dot blue topleft small
from:oncall@corp.example -> dot red border orange
in:INBOX is:unread -> count
is:unread -> count folder
tag:ci is:unread -> count folder:"Work/CI runs"
from:boss@corp.example is:unread -> count folder color white background red
```

`count` names where its number lands, before the style modifiers:

- `icon` — the Dock mark, a dot with digits in it.
- `folder` — the counter beside each sidebar folder holding matching
  messages, and beside the account holding them. `color` and `background`
  are what style it; the corner, size and border modifiers belong to the
  icon mark and say nothing here.
- `folder:<path>` — that one folder takes the number instead, in the
  account each message belongs to, however far from it the mail sits, and
  the account above it does not repeat it. The folder is then that
  counter's row: counters naming no folder stay off it. Quote a path with
  spaces in it.
  The path is a line of the tree — an account's folder, or a `file` folder
  — and a path no account lists has nowhere to draw.

Naming neither asks for both. **The sidebar has no numbers of its own**: every number in the
folder tree comes from a `count` rule, each message counted once per
counter however many rules feed it. `is:unread -> count folder` is the plain
unread count.

### Coloring a folder counter, and lining several up

`color <color>` colors the digits and `background <color>` fills the pill
behind them, both taking a palette name or `#rrggbb`. A color that would
sink into what is behind it is deepened or lit until it reads, the way a
display rule's color is. Naming only a background leaves the digits to the
pane's own ground.

Older files wrote this modifier as `text`; those still read.

What tells two folder counters apart is where their number goes and how it
is drawn, so rules agreeing on both feed one number and anything else stands
beside it:

```
is:unread -> count folder
is:unread from:boss@corp.example -> count folder color white background red
```

`Inbox` then carries two numbers, the plain unread count and the one from
the boss in red. The counters are ordered by the rules that named them, and
every folder lists them in that order, so a counter no message reached
leaves the ones beside it in the column they were already in. A counter at
zero draws nothing.

One number beside a folder follows a read/unread mark straight away; two do
not. The tree waits for the recount instead.

The modifiers come in any order and each is optional: a **color** (a
palette name or `#rrggbb`, default the system notification red), a
**corner** (`topright`, `topleft`, `bottomright`, `bottomleft`), a
**size** (`small`, `medium`, `large`), and a **border** — `border <color>`,
the ring around the mark. Every matching rule draws its own
mark, flush in that corner, three per corner at most. A dot is a counter
without digits; a count is a pill of them, reading `999+` past 999.

## Templated paths

A `file` or `move` path interpolates `${…}`:

```
from:notifications@github.com subject:/^\[(?<org>[^\/]+)\/(?<repo>[^\]]+)\]/ -> file ${org}/${repo}
```

A name is a named capture from one of the rule's regexes, a positional
`${1}`, or one of `from`, `to`, `cc`, `subject`, `body`. Referring to
something no regex in the rule defines is an error when the file is saved.

A capture that lives under `not`, inside `thread:`, or in an `or` arm that
did not match, expands to nothing.

In the literal part of a path, `\/` is a plain slash, `\,` a comma, `\#` a
hash and `\$` a dollar. Repeated and trailing separators collapse, so
`GH/${org}//${repo}` and `GH/${org}/${repo}` file to the same place.

### Sorting and limiting them

A templated path names as many folders as the mail expands it to. `sort`
says how those folders are ordered among themselves, and `limit` how many of
them the folder list keeps:

```
# the five folders holding the most, most first
from:notifications@github.com subject:/^\[(?<org>[^\/]+)\/(?<repo>[^\]]+)\]/ -> file ${org}/${repo} sort count limit 5

# every folder, the busiest first
list-id:/(?<list>.+)\.example\.com/ -> file Lists/${list} sort count

# three folders, and with no sort that means the first three by name
from:/@(?<org>[^.]+)\./ -> file Vendors/${org} limit 3
```

Both are optional and either order is accepted. The keys are `name` (A
first), `date` (the newest message in the folder first) and `count` (the
fullest folder first); a leading `-` turns the key around, so `-date` leads
with the folder nothing has arrived in for longest.

The ranking reaches every level the path expands, each against its own
siblings: `file GH/${org}/${repo} sort count` orders the repos inside each
org and the orgs among themselves. An org is ranked by its largest repo
count; `sort -count` uses its smallest repo count. Date sorting uses the
newest message beneath the org. The levels written out in full, like `GH`, name one folder
each and keep the place their names give them, and folders no rule ranked
follow the ranked ones in name order.

A sorted folder answers to the rule: Shift-Ctrl-J and Shift-Ctrl-K do
nothing on a folder a rule sorts. Everything the rules leave unsorted still
moves.

A `limit` takes the folders past the nth out of the folder list; it unfiles
nothing, so a folder comes back on its own once it holds enough again.

The modifiers are read off the end of an unquoted path, so `file Reports
sort count` files into `Reports`. Quote a folder of that name:
`file "Reports sort count"`.

## Grouping threads by a key

Mail is threaded by its `Message-ID`, `In-Reply-To` and `References`
headers. A shipper, shop or ticket system rarely sets those, but it
repeats a number. `thread` groups by that number:

```
from:inpost.pl body:/(?:Inpost )?(?<n>\d{24})/ -> thread inpost:${n}
```

Every message whose key expands to the same text joins one thread. A
message the headers already thread, a reply or a message with a reply,
keeps its header thread and ignores the key. Only the key has to
match, so several rules can choose the same key from different wording or
different senders:

```
from:inpost.pl body:/(?<n>\d{24})/ -> thread parcel:${n}
from:shop.example subject:/shipped (?<n>\d{24})/ -> thread parcel:${n}
```

- The key is a templated path without the folder
  rules: it is compared as written. A prefix such as `parcel:` keeps
  keys from different rules apart.
- A key whose capture came out empty is skipped, so a rule never joins
  everything it matched into one thread.
- A rule with `thread` matches on what the message says: sender,
  recipients, subject, body, headers, `size`, `date>`, `has:attachment`,
  `account:` and lists. It can also read tags and folders, which lets you
  group mail by hand:

  ```
  tag:trip -> thread trip
  in:Travel/Japan -> thread japan
  ```

  `tag:` sees only the tags you applied, and `in:` only the folder the
  message is in on the server. Tags and folders other rules add don't
  count. Tagging, untagging or moving a message regroups it.
- `age` and `date:today` limit a rule to recent mail:

  ```
  age<7d from:inpost.pl body:/\b(?<n>\d{24})\b/ -> thread inpost:${n}
  ```

  They're checked once, when the rule first sees a message: on arrival,
  or for mail already stored, when you save the file. A message keeps its
  key as it gets older, so the thread stays together.
- A rule with `thread` can't use `is:`, `flag:`, `thread:` or
  `thread_id:`; saving the file reports those as errors. Flags change as
  you read mail, and a thread shouldn't.
- A bare `\d{24}` matches any long number. Scope the rule with `from:` or
  `subject:`.
- `thread` only joins threads. It doesn't split one the headers made.
- In the threaded list, the oldest message opens the thread and the
  messages a key joined hang under it in date order.

Saving the file regroups the store. New mail joins its thread when it
arrives.

## How rules combine

Rules are a set: every rule whose query matches fires.

- A message can be filed in several folders.
- A query may read what another rule produced (`tag:x`, `in:Folder`), so
  evaluation repeats until nothing new appears. Each rule fires at most
  once per message.
- Contradictory actions — `mark read` against `mark unread`, `flag`
  against `unflag` (or `flag 2` against `flag 4`), `tag +x` against `tag -x`,
  and two `move` targets or a `move` against an `archive` — are withheld from both
  sides, and the message gets the built-in `conflict` tag that
  `tag:conflict` finds. A `delete` against a `move` or an `archive` is a
  conflict too, and the message is kept.
- `priority <n>` settles a conflict without rewriting the other rules. Only
  the highest priority among the disagreeing actions counts, so
  `subject:"QA Gate" -> mark read, move Trash, priority 10` moves QA Gate
  mail to Trash even where `from:github.com -> move Github` also matches.
  `move`, `archive` and `delete` compete as one, because each decides where
  the message ends up. Rules of the same priority that disagree are still
  a conflict. Priority settles only conflicts: every matching rule still
  fires, and the lower rule's other actions still apply.
- Tags you apply by hand survive reclassification; rule-produced tags are
  rebuilt each time. A rule's `tag -x` cannot remove a tag you applied
  yourself, and says so as a warning.
- `file` is a virtual placement and `move` is the server folder itself: a
  filed message stays where it is and is listed in the rule's folder as
  well, a moved one leaves. So `file` invents a folder by naming it, while
  `move` can only name one an account already has: a target no mailbox
  matches is a file error on that line, reported like any other, and it
  names the folder differing only in case when there is one. Mailbox names
  are case-sensitive, so `move Github` against a `GitHub` is that error.
  A templated target is not a path until a message expands it, so it is
  checked against nothing; one that comes out naming no mailbox moves the
  message nowhere.
- A message no rule filed keeps the placement mirroring its server folder.
- A mark, a move or new mail reclassifies.

## Writing the file

- `#` starts a comment, to the end of the line.
- Double quotes group a value containing spaces, `)`, `,` or a leading `-`.
  Inside them `\"` and `\\` are escapes; nothing else is.
- Regular expressions sit between slashes, use Rust `regex` syntax, are
  case-insensitive unless you write `(?-i)`, and take `\/` for a literal
  slash.
- One rule per line. A `\` as the very last character continues onto the
  next line — trailing whitespace after it defeats this.
- Identical rules are silently deduplicated.

A file with any error is rejected whole and the previous rules stay
active; errors report the line and column, and the editor window says so
in its title rather than saving.
