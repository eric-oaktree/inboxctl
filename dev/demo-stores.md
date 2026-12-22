# Demo stores

A screenshot, a demo or a benchmark wants a mailbox that is neither empty nor
someone's real mail. `--db` opens one.

```
inboxctl --db ~/demo/mail.db
```

Selecting a store this way turns synchronization off. A curated store is
curated: synchronizing the configured accounts into it would overwrite what
was curated and put real mail in a file meant to be shown around. `--online`
alongside `--db` opts back in; `--offline` on its own turns synchronization
off without changing the store.

`inboxctl-cli --db <path>` reads the same store, ahead of the subcommand
(everything after a subcommand is that command's own words). `sync` is
refused there for the same reason.

The switch works by pointing `EmailStore::default_path` somewhere else, once,
before any thread starts. Everything that opens the store goes through that
function — the writable open and the read-only opens the search, collection
and message workers make — so one assignment moves the whole process.

## Building one

The generator is a sibling crate, `../inboxctl-generator`. It lives outside
this directory so it can depend on a MIME writer, an argument parser and a
seeded RNG without any of them reaching this dependency tree, and it depends
on inboxctl with `default-features = false` — the `gui` feature off — so it
links the store without wgpu, winit or AppKit.

```
cd ../inboxctl-generator
cargo run --release -- --scenario scenarios/demo.toml --out ~/demo
XDG_CONFIG_HOME=~/demo/config inboxctl --db ~/demo/mail.db
```

It writes a bundle: the store plus a configuration that owns it, because
inboxctl lists the folders of the accounts its configuration declares and a
store nobody is configured to own opens with an empty sidebar.

Messages are composed as real MIME and written through
`NewMessage::from_raw_email` and `EmailStore::upsert_messages` — the two calls
the IMAP synchronizer makes — so a generated store is migrated, indexed,
threaded and read by exactly the code that handles mail off a server. Nothing
in the generator knows a column name.
