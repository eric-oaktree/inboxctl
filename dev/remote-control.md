# The control socket

inboxctl listens on a Unix socket. Two things speak to it: `inboxctl-cli`,
which turns a shell line into one request, and the MCP server (see
[MCP server](../docs/mcp.md)).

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
{"command": "wait", "args": ["50ms"]}
```

An answer:

```json
{"ok": true, "result": null}
```

or

```json
{"ok": false, "error": "no such command: fly"}
```

The pauses are taken on the connection's own thread, so the window keeps
painting and answering everything else while a script waits.

## Commands

| Command | What it does |
|---|---|
| `ping` | answers `"pong"` once the window is up |
| `status` | what the window is showing, as JSON |
| `wait <duration>` | pause the script |
| `help` | the commands the socket answers |
| `mcp <json>` | one JSON-RPC message for the MCP server |

`inboxctl-cli` adds `wait-for-start [timeout]`, which is a client-side retry
loop around `ping`: it is how a script that has itself spawned the window
waits for it.

Durations are `50ms`, `1.5s`, `2m`.

## Running a whole instance somewhere disposable

```
inboxctl --sock /tmp/inboxctl-other.sock \
         --config-home /tmp/inboxctl-other \
         --db /tmp/other.db
```

`--config-home` points `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME`
and `XDG_CACHE_HOME` under one directory, so the instance has its own
accounts, folder tree, window geometry and credential cache and leaves the
real ones alone. `--db` opens another store and turns synchronization off
with it.
