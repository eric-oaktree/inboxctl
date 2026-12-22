# inboxctl

inboxctl is a keyboard-driven email client for macOS. It syncs IMAP, JMAP, and POP3 accounts into a
local database.

![A list of GitHub messages with shortened subjects and colored run results](assets/screenshots/display-rules-after.png)

- **Rules** file, tag, flag, and count your mail.
- **Display rules** change how rows look in the message list.
- **Search** runs locally and uses the same language as the rules.
- **Undo** (`u`) also reverts changes on the server.
- **Kakoune** or **Neovim** can run inside the editor pane.
- **AI agents** can read your mail over MCP, but only the mail that you share.

This rule files GitHub notifications and marks them as read:

```
from:notifications@github.com -> file GitHub, mark read
```

You can write replies in Markdown with a live preview:

![A Markdown reply next to its preview](assets/screenshots/markdown-preview.png)

inboxctl blocks remote images in HTML messages until you load them:

![An HTML invoice with a button that loads images](assets/screenshots/html-message.png)

## Build

To build and start inboxctl, install Rust and run this command:

```sh
cargo run --release --bin inboxctl
```

## Documentation

- [Basics](docs/basics.md)
- [Configuration](docs/configuration.md)
- [Message rules](docs/message-rules.md)
- [Display rules](docs/display-rules.md)
- [Editor](docs/editor.md)
- [MCP server](docs/mcp.md)

## License

[MIT-NoClaude](LICENSE) (MITNC-1.0): MIT terms, with no rights for Anthropic.
