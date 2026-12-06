<p align="center"><img src="assets/banner.png" alt="Parcel: Code, Build, Ship, Manage."></p>

# Parcel

Write it, merge it, ship it. Parcel is one native home for your projects: the servers they run on, the places they deploy to, their git history and the coding agents that work in them, side by side. Written in Rust with [GPUI](https://www.gpui.rs). macOS first; Windows and Linux are in the code and on the way.

**[Website](https://parcelrs.github.io/)** · [Issues](https://github.com/parcelrs/parcel/issues) · [Relay setup](relay/README.md)

<p align="center"><img src="assets/demo.png" alt="Parcel showing a project dashboard with its apps, servers and git changes"></p>

## What it does

**Ship**
- **One button from change to production.** The ship card under Changes walks the branch forward: commit and push, resolve conflicts, create the pull request, fix CI, answer review comments, update from the base, merge, deploy and clean up. Each step goes to an agent or a dialog of your choice (Settings › Actions).
- **Deploy targets.** Cloudflare Wrangler and Pages, Vercel, Netlify, Firebase, Fly, Render, Heroku, Railway, Supabase, Convex and Docker Compose are found in each folder, with their environments and commands.
- **SFTP, FTP and FTPS** built in: upload what changed, browse and edit remote files, drag and drop, search on the server. Password, private key, passphrase and SSH agent auth; host keys are verified; passwords are saved only if you choose to.

**Review**
- **Changes** shows every changed file as a card, unified or side by side. Stage, unstage or revert a single hunk, tick files off as seen (the toolbar counts them), and open any file in your editor.
- **History** with pushed / unpushed filters, a commit graph, undo of a commit or of one commit's change to one file, and worktrees under each project.

**Agents**
- Terminals for Claude Code, Codex, OpenCode, Copilot, Cursor, Droid, Qwen Code, Kimi, Grok, Antigravity and Kiro in tabs. A tab picks its conversation up where it was left.
- **Second opinion.** When an agent finishes, one click hands its work to a different agent: Codex reviews what Claude Code just did (or Antigravity reviews Codex, any pair you have installed). The reviewer starts beside it with what was asked, what the agent said and which files changed, reads the diff and doesn't edit (Codex runs in a read-only sandbox). From there they go back and forth on their own: the review goes to the first agent, which fixes what holds up and answers, and the answer goes to the reviewer to check again. It ends when the reviewer has nothing left, and stops to ask you when the rounds you set (3 by default) are used up or the agent changed nothing: **One more round** or **Finish**. Typing in either tab, or Stop on the chip, takes over at any point. The phone shows where it stands on both agents and has the same buttons, and tells you when they agree or need you.
- **Agents can read each other.** In any Parcel terminal, `parcel ls` lists the terminals and the agents in them, and `parcel read codex --reply` prints another agent's last reply (or `parcel read term-3 -n 80`, its screen). Read-only: it reads Parcel's own terminals and nothing else, and answers only your user account (the read token is a file only you can read).
- Status at a glance (working, waiting for you, idle), notifications that don't flood, and spend per project and worktree worked out from the agents' own logs.
- A phone companion through **your own relay** ([`relay/`](relay/README.md), set up on a server of yours), end-to-end encrypted: the key lives on your computer and phone only.

**Around the work**
- A project dashboard with the apps in each folder, their dev servers (start, stop, ports) and a menu-bar monitor of everything running: dev servers, watchers, lint and test checks (with where they started and how they ended) and the programs using the most memory.
- Workspaces; import projects from VS Code, Cursor, JetBrains, Zed, Sublime, SourceTree, Claude Code, Codex, Local, Herd, DDEV and other apps, or scan any folder. You pick what comes in.
- Connections from Transmit, FileZilla, ForkLift, Cyberduck, WinSCP and `~/.ssh/config`.
- Disk space and what developer tools left behind.
- Self-update: releases are signed, downloads are checked against their SHA-256, and a version that fails to start is rolled back.

## Your own server, nobody in the middle

The phone companion needs one small relay between your Mac and your phone, and **you run it**. There is no hosted
service, no account and no default address: Settings › Phone stays empty until you enter your own. Nobody can read
the traffic (it is encrypted end to end), switch it off or put a price on it, and your agents and projects stay
yours to manage from anywhere without depending on a company. The relay is one small program that keeps no data;
the [setup guide](relay/README.md) goes from `cargo build` to a paired phone: systemd, TLS with Caddy or nginx,
optional push notifications, updating and troubleshooting.

## Privacy and network

Parcel has no telemetry and no account. It talks to:

| What | Why |
| --- | --- |
| Your servers | SFTP / FTP / SSH, the ones you set up |
| GitHub (`gh` and the API) | pull requests, checks, releases |
| `github.com/parcelrs/parcel/releases` | the signed update manifest and downloads |
| `registry.npmjs.org` and the agents' own release pages | update notices for the CLI tools you have installed |
| `models.dev` | model prices, for spend |
| Your relay, if you set one up | the phone companion |

Agent spend is read from the logs the agents keep on your computer. Parcel never reads another app's sign-in or token.

## Install

Prebuilt releases are coming soon. Until then, build it from source.

## Build from source

Requires [Rust](https://rustup.rs) 1.85 or newer.

```sh
git clone https://github.com/parcelrs/parcel.git
cd parcel
cargo run --release
```

On macOS, create an app bundle in `~/Applications` (or any folder you name):

```sh
./scripts/bundle-macos.sh "$HOME/Applications"
```

On Linux you need the development packages GPUI builds against: fontconfig, Wayland, xkbcommon (with X11), xcb, Vulkan and OpenSSL, the GTK 3 and AppIndicator libraries for the tray icon, plus a C compiler. On Ubuntu:

```sh
sudo apt install build-essential pkg-config libfontconfig-dev libwayland-dev libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev libvulkan-dev libssl-dev libgtk-3-dev libayatana-appindicator3-dev libxdo-dev libdbus-1-dev
```

macOS is the platform Parcel is built and tested on. Windows and Linux are written for and built in CI, but have had far less use: reports and fixes are very welcome.

## Project connections

Parcel reads the same `.vscode/sftp.json` format as the VS Code SFTP extension:

```jsonc
{
  "name": "Production",
  "protocol": "sftp",
  "host": "example.com",
  "port": 22,
  "username": "deploy",
  "privateKeyPath": "~/.ssh/id_ed25519",
  "remotePath": "/var/www/site",
  "context": "dist",
  "ignore": [".git", "node_modules"]
}
```

A file can hold one connection, an array of connections, or `profiles`. Global connections are stored in `connections.json` in the app's data folder (`~/Library/Application Support/Parcel` on macOS).

## Keyboard shortcuts

On Windows and Linux, `⌘` is `Ctrl`.

| Shortcut | Action |
| --- | --- |
| `⌘K` / `⌘P` | Search projects, connections and files |
| `⌘O` | Open folder |
| `⌘N` | New connection |
| `⌘T` | New terminal |
| `⌘S` | Save file |
| `⌘W` | Close tab |
| `⇧⌘G` | Go to folder |
| `⌘B` / `⌥⌘B` | Toggle left / right panel |
| `⌥⌘↑` `⌥⌘↓` | Previous / next project |
| `⌥⌘↩` | Jump to the next session waiting for you |
| `` ⌃` `` | Toggle terminal |
| `⌘,` | Settings |

## Contributing

Issues and pull requests are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems privately, as described in [SECURITY.md](SECURITY.md). Maintainers cutting a release: [docs/RELEASING.md](docs/RELEASING.md).

## Credits

- [GPUI](https://www.gpui.rs) and [gpui-component](https://github.com/longbridge/gpui-component)
- [russh](https://github.com/Eugeny/russh) and [suppaftp](https://github.com/veeso/suppaftp)
- [alacritty_terminal](https://github.com/alacritty/alacritty)
- [Symbol Icons](https://github.com/miguelsolorio/vscode-symbols) by Miguel Solorio (MIT)
- Agent logos from [LobeHub icons](https://github.com/lobehub/lobe-icons) (MIT); the logos are trademarks of their owners and only name the tool
- Editor colours adapted from GitHub's [Primer](https://github.com/primer/github-vscode-theme) themes (MIT)
- Model prices from [models.dev](https://models.dev)

Every crate Parcel is built from, with its licence, is in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## License

[MIT](LICENSE) © [Insya](https://insya.com)
