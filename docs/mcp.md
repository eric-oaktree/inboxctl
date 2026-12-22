# MCP server

inboxctl answers the Model Context Protocol, so an agent can read and
work mail you let it see. The agent's MCP client starts

```
inboxctl-cli mcp
```

and speaks to it over standard input and output. Each message is carried
to the running window over its control socket, so the window must be
open, with `[remote] enabled = true` (the default). The app carries the
command at `inboxctl.app/Contents/MacOS/inboxctl-cli`. For Claude Code:

```
claude mcp add inboxctl -- /Applications/inboxctl.app/Contents/MacOS/inboxctl-cli mcp
```

## Passphrases

An agent lists and changes mail only through a passphrase you give it.
Each passphrase stands for a search, and the agent lists what that search
finds and nothing else. `c m` opens the passphrase file, one `[[config]]`
block per passphrase:

```toml
[[config]]
passphrase = "violet staple orbit lantern"
query = "from:alice@example.com"

[[config]]
passphrase = "copper finch meadow drum"
query = "tag:travel is:unread"
auto_rotate = true
read_attachments = false
```

| key                | default  | |
| ------------------ | -------- | --- |
| `passphrase`       | random   | What the agent gives. Left out or empty, inboxctl writes a random one into the file. |
| `query`            | `""`     | The search the passphrase shows, written as in the search box. Empty shows everything. |
| `auto_rotate`      | `false`  | `true`: the passphrase lasts thirty minutes from its first use. |
| `read_attachments` | `true`   | `false`: `read_attachments` refuses the message's files. |
| `first_used`       | unset    | Written by inboxctl: when an auto-rotating passphrase was first used. |

A key a block leaves out is written into the file, with its default and
its explanation, the next time inboxctl reads the file: on a save from
`c m`, or on an agent's call. Open `c m` again to see the passphrase
a block was given.

An agent that gives several passphrases at once sees everything any of
them shows, and reads a message's attachments through any of them that
shows the message and allows it. Where a tool takes passphrases, a
message id outside that mail is answered as not found, the same answer an
id that names nothing gets.

Type `mcp:"violet staple orbit lantern"` in the search box to see the
mail that passphrase shows. The window's own search does not start the
passphrase's clock.

### Rotation

A passphrase with `auto_rotate = false` lasts until you change it. One
with `auto_rotate = true` lives thirty minutes from its first use.
inboxctl records the first use as `first_used` in the block; thirty
minutes later it replaces the passphrase with a random one, in the file,
and an agent that gives the old one is told it opens nothing. Delete the
`first_used` line to start that passphrase's clock again. Writing a
passphrase again, the replaced one included, makes it a new passphrase
with a fresh clock.

A passphrase past its time opens nothing from the moment it expires. The
replacement is written the next time the file is read, by the server or
by `c m`.

A file an older release wrote, with `[passphrases]`, `[auto-rotate]` and
`[first-used]` tables, is read as it was and rewritten as `[[config]]`
blocks the next time the file is written.

### Where the file is kept

The file is `~/.config/inboxctl/mcp.sealed`, encrypted with this
installation's id, so an agent that reads the configuration directory
does not read the passphrases out of it. `c m` opens it in the editor the
`editor` key names, like the other files, and saves the same way. An
editor of your own works on a copy in the clear,
`~/.local/state/inboxctl/mcp-passphrases.toml`, readable by you alone.
Each save encrypts it back. The copy is removed when the editor closes;
a copy that does not read is kept until you fix it. Deleting inboxctl's cache
directory gives the installation a new id; the file cannot be read after
that, and has to be written again.

Choose passphrases an agent cannot guess. It can try as many as it likes.

## Tools

Tools that list or change mail, or read attachments, take `passphrases`.
They reach the drafts the agent wrote with no passphrase as well. Every
tool that acts on messages or drafts takes a list, so one call does for
any number.

| tool               | passphrase | does                                                       |
| ------------------ | ---------- | ---------------------------------------------------------- |
| `list_messages`    | yes        | messages the passphrases show, newest first; `query` narrows |
| `read_attachments` | yes        | attachment text or base64; `save` writes them to Downloads |
| `tag_messages`     | yes        | adds and removes manual tags                               |
| `mark_messages`    | yes        | marks read or unread                                       |
| `flag_messages`    | yes        | flags or unflags                                           |
| `move_messages`    | yes        | moves to a folder of the message's own account             |
| `delete_messages`  | yes        | moves to the account's trash                               |
| `archive_messages` | yes        | moves to the account's archive                             |
| `read_documentation` | no       | the manual: search language, rules, display rules, config  |
| `create_drafts`    | no         | writes new drafts                                          |
| `edit_drafts`      | no         | replaces fields of drafts named by `draft_id`              |
| `send_drafts`      | no         | puts drafts in the MCP Send folder for you to send         |
| `list_folders`     | no         | the folder tree of every account                           |
| `list_identities`  | no         | the identities mail can be sent as                         |
| `read_settings`    | no         | `config.toml`, the rules, the display rules, address lists |
| `write_settings`   | no         | replaces those files; none is written if one is wrong      |

A draft is named by its Message-ID, which `create_drafts` and
`start_replies` hand back, random for each draft. Saving the draft in the
window gives it a new Message-ID, which `read_messages` returns as
`message_id`.

An agent always sees the drafts it wrote, with any passphrase or with
none, also after you edit and save them in the window. It sees other
drafts only through a passphrase. A draft you send or put in the outbox
is no longer one of them.

`create_drafts` and `edit_drafts` attach files through `attachments`.
Each file comes from a `path` on this computer, or from `text` or
`base64` with a `file_name`. A file with the name of one the draft has
replaces it. `edit_drafts` takes files off through `remove_attachments`.

### Sending

An agent does not send mail. `send_drafts` moves drafts to the MCP Send
folder, which is in the folder list while drafts wait in it. Read them
there, edit them with `n e`, and delete the ones that should not go. The
Send Drafts button, beside the message count, sends every draft in the
folder. To press it from the keyboard, open the search line with `/`,
then press Tab and Enter.

A draft with no recipient, or from an address no account sends as, is not
moved, and the agent is told why. `edit_drafts` can still change a draft
that waits in MCP Send.

The settings tools reach every settings file but the passphrase file.
They are not limited by a passphrase. An agent that may write them can:

- write a rule that tags or files mail into a passphrase's search, and
  so read it;
- name a `password_command` in `config.toml`, or a program in the display
  rules, which inboxctl then runs as you.

Give an agent the MCP server only if you would give it those.

## Reading by ID

An agent is not told what this section says: `read_documentation` leaves
it out.

`read_messages` returns a message's headers, body, tags and attachment
names, and `start_replies` writes a reply draft to it. Both take the
message's id, and neither needs a passphrase. Give an agent the **ID** or
the **Message-ID** in the message's details (`o d m`).

The numeric IDs are small numbers. An agent that counts through them can
read all your mail, so passphrases do not keep mail from being read. The
`read_bodies` key of an older release limits nothing and is taken out of
the passphrase file.
