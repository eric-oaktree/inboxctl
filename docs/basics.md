# Basics

inboxctl is a keyboard-driven mail client. It syncs IMAP and JMAP accounts
into a local database.

## The window

### The panes

Three panes, left to right:

- **Folders and tags** — every account's folder tree, then the tags rules
  and hand-tagging have produced. `Ctrl-J` and `Ctrl-K` move between them,
  `Ctrl-H` folds a folder and `Ctrl-L` unfolds it, and `Ctrl-Shift-J` /
  `Ctrl-Shift-K` reorder the selected folder. The number beside a folder is
  whatever the `count` rules count there — `is:unread -> count folder` is
  the unread count; without such a rule the tree carries no numbers (see
  [Message rules](message-rules.md)).
- **Message list** — what the selected folder, tag or search holds. `j`
  and `k` move, `Ctrl-F` and `Ctrl-B` page, `Shift-J` and `Shift-K` jump to
  the ends.
- **Message** — `Alt-J` and `Alt-K` scroll it without moving the
  selection. A message with an HTML part opens in HTML; a `show` display
  rule can ask for the text part instead. The files a message carries are
  listed with its headers, on further rows when there are more names than
  one row holds. Where the message is filed — its folder, its tags and
  those files — moves into a second column against the pane's right edge
  once the pane is wide enough for one, beside who sent the message and
  what it says. Clicking a name opens the save panel on your Downloads
  folder with that file's name in it; clicking `Zipped`, at the end of the
  list, saves all of them as one archive named after the message.

### Where you left off

A message you come back to opens where you stopped reading it, and so do
the Help, Shortcuts and Debug windows and `m i`'s message source. The
places survive a restart. An HTML message keeps its own place only while
it is open.

### Layout

`o t` groups the list into conversation threads. Which panes the window
holds and how they are stacked is `[ui] layout` in `config.toml`, written
as an expression. `( folders / tags ) | ( message_list / message )` is
what it opens with, and saving the file rearranges the window on the
spot. See [Configuration](configuration.md). Dragging a boundary is
remembered per split.

### Folding threads

In the threaded list, `z` folds replies the way vim folds lines. A line
folds the replies drawn deeper than it, right below it; a closed fold
shows how many it hides, as `+3`. `z c` closes the fold the selected
message heads, or the one it sits in. `z o` opens it. `z z` opens a
closed fold and closes an open one. `z m` closes one more level of folds in
every thread, deepest first, and `z r` opens one; either undoes what
`z c` and `z o` did one fold at a time.

### Selecting text

Every text the window draws can be selected and copied: drag across a
sender, a folder name, a header, a column of subjects — through the panes,
if the drag goes that way — and `Cmd-C` (or `Ctrl-C`, or `Alt-W`) takes
what is highlighted. A drag that stays on one spot is still a click.
`Cmd-A` takes the open message, headers and body.

## Getting somewhere

### Jumping and searching

`g` opens a fuzzy filter over every folder and tag. `/` searches instead —
the same query language the rules file uses, so `from:anna is:unread` and
`"quarterly report"` both work. Up and Down (or `Ctrl-P` and `Ctrl-N`)
walk previous searches.

### Links

On macOS, an `inboxctl://` link opens in the window, from a browser, a
note or `open` in a terminal:

- `inboxctl://message/<id>` opens a message by its id or its Message-ID.
- `inboxctl://folder/<account>` shows an account's mail.
- `inboxctl://folder/<account>/<folder>` shows a folder. The folder path
  keeps its slashes: `inboxctl://folder/Work/Archive/2024`.
- `inboxctl://search/<query>` runs a search:
  `inboxctl://search/from:anna%20is:unread`.

Percent-encode spaces and other special characters. A `%2F` keeps a slash
in an account name.

### Searching from the message under the cursor

`s` searches for what the message under the cursor carries, without typing
the query: `s s` its subject, `s f` its sender, `s d` the day it is dated,
`s t` its conversation, and `s c` every message its sender's address is on
either side of. `S` and the same second key add the term to the search the
list is showing instead of replacing it, so `S f` then `S d` is that
sender, on that day. The bar at the foot of the list names the second key,
and the query it runs is written into the title, so it can be reopened
with `/` and narrowed by hand.

## Acting on messages

### The action key

`m` starts an action on the selected message. `m r` marks it read, `m f`
flags it, `m D` moves it to trash, `m a` archives it, `m v` opens a folder
picker, and `m t` tags it — from the existing tags, or as a new one by
typing a name that has none.

### Tags

`m T` opens the message's tag line, written out as you left it. Names on
that line are the tags you put on the message; a name preceded by `-` takes
its tag off and holds it off, so a tag the rules derive can be taken off by
hand. A tag dropped from the line goes back to the rules. `M T` writes one
line onto every message in the view.

### Flags

A digit pressed straight after `m f` gives the flag a color: `m f 4` is the
fourth flag, `m f 0` takes the flag off again. The nine of them are named
and colored under `[flags]` in the config, and `flag:4` — or `flag:` and
the name you gave it — finds them. Flags 1 to 6 travel to other mail
clients in their own color; 7, 8 and 9 look like a plain flag there.

### Source and links

`m i` puts the message's source in the message pane — the headers and
MIME parts as they arrived, read-only. `m i` again, or `Esc`, brings the
message back; while it is up, moving down the list inspects each message
in turn.

`m l` lists what the message points at, in the message pane: one row per
address, each of the first nine behind the number that opens it, and a
click on a row opens it too. `m l` again or `Esc` brings the message back.
An HTML message is read for the links its markup carries, so a row is named
the way the message named it and the address stands under that name; a
message read as text is read for the addresses written in it. The same
address linked twice takes one row. An address too long for the pane wraps
before its `?` and before each `&`.

`m h` switches a message that carries both a text and an HTML part between
the two, the same as the toggle in the pane header. A message with one part
is left as it is.

### Saving to disk

`m S` writes the message, or the marked messages, to disk. It asks for a
folder for the messages first: each lands there as it arrived, an `.eml`
named after its subject. When any of them carry attachments, it asks for a
second folder and writes every attachment into it under the name the
message gave it. Two files with one name are numbered apart, and so is a
file the folder already holds. Cancelling the first panel saves nothing;
cancelling the second leaves the messages saved and the attachments not.
`M S` does the same for every message in the view.

### Several messages at once

`M` runs the same actions over every message in the current view. To act
on several without taking the whole view, press `Space` on each one — it
marks the message and moves down to the next. While anything is marked,
`m` acts on the marked messages instead of the selected one. `Esc` unmarks
them all.

### Undo

`u` takes back the last action that changed a message: a move, a delete, an
archive, a tag or a flag. It pushes that to the server, and pressing it
again reaches the action before. `Ctrl-Z` does the same. `u` steps over a
picker that was cancelled, to the action before it. The list the action
was made in opens again, with the message selected.

`U` (or `Ctrl-Shift-Z`) puts back what `u` took back. A new action ends
what `U` can put back.

## Rules and display rules

### Rules

**Rules** classify mail as it arrives: they tag it, move it, badge the
Dock icon. `c r` opens the rules file, `Cmd-S` validates and applies it.
Saving reclassifies the whole store in the background while the panes stay
live.

### Display rules

**Display rules** restyle rows — colors, prefixes, which body version
opens — without touching the messages themselves. `c d` opens them, and
`Cmd-S` restyles the panes immediately. They see only the rows on screen,
so anything about the whole store — the Dock icon, the folder counts —
belongs in the rules file.

### Address lists

**Address lists** name a set of senders a rule can match with
`addresslist:VIP`. `c a` lists the ones the rules name and opens the one
you pick; the addresses live one per line in a file of their own (see
[Message rules](message-rules.md)).

These files, and the settings, can be edited in your own editor instead
(see [Editor](editor.md)).

## Writing mail

### Opening a composer

`n n` opens a composer — in the message pane, or in a window of its own
where `compose_mail = "window"` (see [Configuration](configuration.md)). A
composer in the pane holds it until the message is sent, saved or
discarded, and `Escape` asks which of those it is to be, as `Cmd-W` does
in a composer window.

`Tab` and `Shift-Tab` move between From, To,
Subject, the headers and the body; on the **Header** row, Enter picks Cc,
Bcc, Reply-To or a custom name. A body that reads as Markdown gets an HTML
preview beside it and is sent as HTML; plain prose — including a reply
whose only markup is the `> ` quoting — stays plain text. While Markdown
is detected a **Send as** row appears under Subject with **HTML** and
**Text** on it: Text sends what was typed, marks and all, and takes the
preview down. `Tab` reaches the row; `Enter` or `Space` flips it, the
left and right arrows pick a side, and a click on a box does the same.
The last choice is what the next composer opens on. The splitter
between the form and the preview drags, and the next composer opens at the
split the last one was left at — one in a window of its own at that
window's size and position too.

### Identities

Typing in **From** offers the identities you configured, each row reading
`Jane Doe <jane@example.com> (identity: work)`. The name finds the row as
readily as the address does. Taking one — or typing its address yourself —
writes its signature under the body and fills its options into the header
rows: `Reply-To`, `Bcc` and `Organization`, whichever it sets. A row you
have edited is left alone when you switch identities; the rest are
rewritten to what the new identity says.

Identities are configured per account (see
[Configuration](configuration.md)). Every enabled account's identities are
offered, so `From` is also how you send from another account without
opening a new composer.

### Recipients

Typing in **To**, **Cc**, **Bcc** or **Reply-To** offers the addresses
you have written to or heard from, matched on either the name or the
address. `Ctrl-N`/`Ctrl-P` walk the offers, `Tab` or `Enter` takes one,
and `Escape` puts them away. The list stays away while you finish the
address you pressed it over. Each recipient is completed on its own, so a
comma starts the next one — and asks again. The offers come from the
address book, which is rebuilt from your stored mail after every sync —
`inboxctl-cli addresses` lists it.

They are ordered by how well they read as what you typed *and* by how
much you use them — with **the addresses you have taken from this list
counting for far more than the ones that merely turned up in your mail**.
Either way the record fades: what has been quiet for half a year stops
being favoured at all. Where none of that separates two offers, the
shorter one leads.

Sending counts as a pick too, for every recipient of the message: an
address you typed out in full is in the book the moment you send to it.

`inboxctl-cli addresses` shows both counts, `seen` and `picked`. Rebuilding
the address book from your mail leaves your picks alone, as it does the
colors.

### Replies and forwards

`n r` answers the open message, `n R` answers everyone it reached, and
`n f` forwards it with its attachments and no recipient. The original is
quoted under an attribution line — an HTML message is converted to
Markdown first, so the quote is text you can edit and goes back out as
HTML. Select part of the body before pressing the keys and the reply
quotes the selection instead of the whole message.

### Attachments

Files go with the message four ways: drop them on the composer, take
**Add Attachment** on the Send row and choose as many as you mean to
send, paste a picture into the body, or link to a file by its path in the
body. Each one takes a box on the row above **Send**, and the `×` at the
end of a box takes that file off again — `Tab` reaches every box, where
`Enter`, `Backspace` or `Delete` does the same thing the `×` does.

A pasted picture is written into the body where the cursor is, as the
Markdown `![pasted-1.png](pasted-1.png)`. It is sent that way too: the
picture travels with the message and the HTML points at it. Nothing is
scaled.

A Markdown link whose target is a file on disk attaches that file as
soon as the link is complete — typed or pasted in the built-in editor,
or written with `:w` in Kakoune or Neovim. `[the notes](~/notes.md)` attaches `notes.md` and becomes
`[the notes](notes.md)`; `[](~/notes.md)` takes the file name as its
text; `![](shot.png)` attaches the picture the way a pasted one is.
Paths start at `~` or `/`, or are read from the home directory, which is
where the program works from. A name with a space in it is written back
in angle brackets, `[a](<Screen Shot.png>)`, which is how Markdown reads
one. A link to something that is not on disk — an address, a name that
is not there — is left as written. Once rewritten, the link names the
attachment: the preview shows the picture, the HTML that goes out points
at the file travelling with the message, and the text keeps the Markdown.
Whether a file goes inline with the HTML or as a file to save follows
the body as it is sent: `![x](shot.png)` is a picture in the message,
`[x](shot.png)` — or no link at all — is a file the reader saves.

### The Send row

The **Send** row runs along the foot of the window: **Save Draft to:**,
the folder it names — written as a path from the root, opening on the
account's own drafts folder — **Add Attachment**, and **Send** at the far
end. `Ctrl-N` on the body's last line steps down into the row and
`Ctrl-P` steps back into the body; the line keys stop at the form's first
and last rows rather than coming out at the other end, which is what
`Tab` is for.
Enter on **Send** asks before the message goes. `Cmd-W` asks whether to
save the draft or discard the message rather than closing on the spot —
press it again while the question is up and the window goes.

### Sending

Answering the question hands the message to the `[accounts.outgoing]`
server of whichever account the **From** address sends through — an
identity of that account, its own address, or one of its aliases. **Send**
reads **Sending…** while the message is on the wire and the form takes
nothing; the window closes once the server has taken the message. A
message the server will not take stays in its composer behind a note of
why, so it can be corrected and sent again. A forward whose original
carried files cannot be sent yet: those are listed from the store, which
keeps their names and sizes and not their bytes. Files you attached
yourself are no obstacle — they go out with the message.

### Drafts

**Save Draft** writes the message into the folder the row names and closes
the composer. The draft is stored here: the folder's next sync leaves it
where it is. A folder your account has not got is made for the draft and
stays in the list with it.

`n e` opens the draft under the cursor in a composer again, with its
recipients, its subject, the Markdown of its body and the files it
carries. Only a draft opens this way: one saved here, or one synced from
the server's drafts folder. `n r` answers anything else. Saving writes
over the row the draft came from, and sending takes that row with it.

`n E` opens a draft the same way as a template. Saving writes a new
draft and sending leaves the template in its folder, ready for the next
use.

`n E` on a message you sent opens it the same way, from the identity it
went out as, so you can send it again. A message somebody else sent does
not open.

## Diagnostics

`o d d` opens the diagnostics the app has written this session.

`o d m` shows, in place of the open message, what the store holds and
works out about it: its IDs, the server folder and other stored copies,
the thread, the folders and tags the rules gave it, the identity it was
addressed to and replies as, and changes not yet on the server. Press it
again, or Esc, to put the message back.
