# aihubui

A terminal client for the aihub web chat (`~/work/Dev/aihub`). It talks to the same HTTP API as the browser page, so your chats are shared with the web UI, and aihub keeps enforcing its own rules: which models are usable, which keys are set, and the 30-day retention.

```text
┌ Eagle and squirrel ──────────────────────────────────────────────────────────┐
│you                                                                           │
│  draw an eagle                                                               │
┌ Commands ────────────────────────────────────────────────────────────────────┐
│/model [name]     Pick the model, or switch to one by name                    │
│/effort [level]   Set the intensity; no level cycles                          │
│/new              Start a new chat                                            │
│/resume [search]  Open an earlier chat                                        │
│/delete           Delete the open chat (asks first)                           │
│/retry            Reconnect to aihub-web                                      │
│/help             Show the commands and keys                                  │
│/quit             Quit aihubui                                                │
└──────────────────────────────────────────────────────────────────────────────┘
┌──────────────────────────────────────────────────────────────────────────────┐
│/                                                                             │
└──────────────────────────────────────────────────────────────────────────────┘
Up/Down choose   Tab complete   Enter run   Esc close           qwen3:8b [local]
```

## Install

Needs Linux, Rust (built and tested with 1.96.0 on Arch), and a running `aihub-web` (`systemctl --user start aihub-web`).

```bash
cd ~/work/Dev/aihubui
cargo build --release
ln -sfn "$PWD/target/release/aihubui" ~/.local/bin/aihubui   # ~/.local/bin must be on your PATH
```

## Use

```bash
aihubui                          # talks to http://127.0.0.1:8787
aihubui http://127.0.0.1:9000    # another address (plain http only)
```

If the server isn't running, aihubui says so and prints the `systemctl` command to start it; `r` retries and `q` quits.

The screen is one conversation with the message box always active, as in Claude Code. Type a message and press `Enter` to send it. Type `/` to open the command menu: `Up`/`Down` choose, `Tab` completes, `Enter` runs, `Esc` closes.

| Command | Does |
| --- | --- |
| `/model [name]` | open the model picker, or switch by name (`/model opus`; an exact name wins, otherwise one partial match) |
| `/effort [level]` | set the intensity (reasoning effort), or cycle it with no level; alias `/intensity` |
| `/new` | start a new chat; alias `/clear` |
| `/resume [search]` | pick an earlier chat; type to search, `Enter` opens it, `Esc` closes |
| `/delete` | delete the open chat (asks first) |
| `/retry` | reconnect to aihub-web |
| `/help` | list the commands and keys |
| `/quit` | quit; alias `/exit` |

A command that fails (an unknown model, say) keeps its text in the box so you can correct it. While a reply streams, only `/help` and `/quit` run.

To send a message that begins with a slash, start it with `//` (`//help me` sends `/help me`), or press `Esc` to close the menu and then `Enter`. A path such as `/etc/hosts is what?` is already sent as text, and so is anything that spans several lines.

| Key | Action |
| --- | --- |
| `Enter` | send |
| `Alt+Enter`, `Ctrl+J` | newline (pasted text keeps its newlines and is never sent by itself) |
| `Ctrl+O`, `Ctrl+E` | open the model picker, cycle intensity (the same as `/model`, `/effort`) |
| `Ctrl+W`, `Ctrl+U` | delete a word, clear the box |
| `Esc` | stop the reply while one streams |
| `PgUp` / `PgDn` | scroll the conversation |
| `Ctrl+C` | stop a reply, or quit when idle |

## Behavior worth knowing

- **Paid models ask first.** Sending to a paid model, or an Ollama cloud model whose prompt leaves this machine, shows a confirmation. Approval lasts for that model until aihubui restarts. A model whose key is missing is listed but can't be picked; the picker shows the reason, and `/model <name>` reports it.
- **Sending goes to the open chat.** After `/resume` opens a chat, a message appends to it; `/new` starts a fresh one. The footer shows which model, tier and intensity will answer.
- **Stopping keeps the partial reply.** `Esc` cuts the connection; aihub stores what had streamed, and aihubui reloads the chat after a moment to show it.
- **Image models are hidden from the picker**, and images in existing chats show as a `[image WxH, not shown here]` placeholder. Generate images in the web UI.
- **Limits of v1:** the message box has no cursor movement (type at the end, `Backspace`, `Ctrl+W`, `Ctrl+U`), replies are shown as plain text rather than rendered Markdown, and projects and scheduled tasks aren't shown.

## Develop

```bash
cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked
```

`tests/client.rs` runs the real HTTP client against a fake server on a loopback port, including replies split mid-event and mid-character. The wire format comes from `app/aihub_web/chat.py` and `db.py` in the aihub repo.
