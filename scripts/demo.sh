#!/bin/sh
# Opens Parcel on a set of example projects, for screenshots and demos. Your own projects, connections
# and settings are not touched: the demo uses its own data folder and its own project folders.
#
#   scripts/demo.sh            build the demo (if needed) and open Parcel on it
#   scripts/demo.sh --reset    recreate the example projects first
#   scripts/demo.sh --off      delete the demo folders
set -eu
DEMO="${PARCEL_DEMO_DIR:-$HOME/Parcel Demo}"
DATA="$DEMO/.parcel-data"
APP="${APP:-$HOME/Applications/Parcel.app}"

if [ "${1:-}" = "--off" ]; then rm -rf "$DEMO"; echo "Demo removed."; exit 0; fi
if [ "${1:-}" = "--reset" ]; then rm -rf "$DEMO"; fi
# A demo folder made before goals (or worktrees, wordiz) existed is rebuilt, so every screen has something on it.
if [ -d "$DEMO/acme-store" ] && { [ ! -f "$DEMO/acme-store/.parcel/goal.md" ] || [ ! -d "$DEMO/wordiz" ]; }; then echo "Old demo folder; rebuilding it."; rm -rf "$DEMO"; fi

file() { mkdir -p "$(dirname "$1")"; cat > "$1"; }
# A date N days from today (negative: in the past), so the demo's goals never go stale. BSD date, then GNU.
day() {
  case $1 in -*) v=$1 ;; *) v=+$1 ;; esac
  date -v"${v}d" +%Y-%m-%d 2>/dev/null || date -d "$1 days" +%Y-%m-%d
}
repo() { # repo <dir> <commit message>...
  dir=$1; shift
  git -C "$dir" init -q -b main
  git -C "$dir" add -A
  commit "$dir" "$@"
}
commit() { # commit <dir> <commit message>...: commits everything in <dir>, one commit per message
  dir=$1; shift
  git -C "$dir" add -A
  for msg in "$@"; do git -C "$dir" -c user.name="Demo" -c user.email="demo@example.com" commit -q --allow-empty -m "$msg"; done
}
# A worktree of <dir> on a new <branch> started from main, with optional commits. Its folder is
# "$DEMO/.worktrees/<project>/<branch with / as ->", like Parcel's own (~/.parcel/worktrees/<project>/<branch>)
# but inside the demo folder, so --reset and --off remove it too. Sets W to the new folder.
worktree() { # worktree <dir> <branch> [<commit message>...]
  wdir=$1; branch=$2; shift 2
  W="$DEMO/.worktrees/$(basename "$wdir")/$(printf '%s' "$branch" | tr '/' '-')"
  mkdir -p "$(dirname "$W")"
  git -C "$wdir" worktree add -q -b "$branch" "$W" main
  [ $# -eq 0 ] || commit "$W" "$@"
}

if [ ! -d "$DEMO/acme-store" ]; then
  mkdir -p "$DEMO"

  # Monorepo: Next.js storefront on Vercel, a Cloudflare Worker API, a Laravel admin.
  P="$DEMO/acme-store"
  file "$P/package.json" <<'EOF'
{ "name": "acme-store", "private": true, "workspaces": ["apps/*"], "packageManager": "pnpm@9.12.0" }
EOF
  : > "$P/pnpm-lock.yaml"
  file "$P/apps/web/package.json" <<'EOF'
{ "name": "@acme/web", "scripts": { "dev": "next dev", "build": "next build", "start": "next start", "lint": "next lint" },
  "dependencies": { "next": "15.2.0", "react": "19.0.0", "react-dom": "19.0.0" } }
EOF
  file "$P/apps/web/next.config.mjs" <<'EOF'
export default { reactStrictMode: true };
EOF
  file "$P/apps/web/vercel.json" <<'EOF'
{ "framework": "nextjs" }
EOF
  file "$P/apps/web/app/page.tsx" <<'EOF'
export default function Home() { return <main>Acme Store</main>; }
EOF
  file "$P/apps/web/app/checkout/page.tsx" <<'EOF'
export default function Checkout() { return <section>Checkout</section>; }
EOF
  file "$P/apps/api/package.json" <<'EOF'
{ "name": "@acme/api", "scripts": { "dev": "wrangler dev", "deploy": "wrangler deploy", "test": "vitest" },
  "devDependencies": { "wrangler": "3.90.0", "vitest": "2.1.0" } }
EOF
  file "$P/apps/api/wrangler.toml" <<'EOF'
name = "acme-api"
main = "src/index.ts"
compatibility_date = "2026-10-01"

[env.staging]
name = "acme-api-staging"
EOF
  file "$P/apps/api/src/index.ts" <<'EOF'
export default { async fetch(): Promise<Response> { return Response.json({ ok: true }); } };
EOF
  file "$P/apps/admin/artisan" <<'EOF'
#!/usr/bin/env php
<?php
EOF
  file "$P/apps/admin/composer.json" <<'EOF'
{ "name": "acme/admin", "require": { "php": "^8.3", "laravel/framework": "^11.0" } }
EOF
  file "$P/apps/admin/app/Exports/OrderExport.php" <<'EOF'
<?php
namespace App\Exports;
class OrderExport {}
EOF
  file "$P/.vscode/sftp.json" <<'EOF'
[
  { "name": "Production", "protocol": "sftp", "host": "acme.example.com", "port": 22, "username": "deploy",
    "remotePath": "/var/www/acme", "context": "apps/web" },
  { "name": "Staging", "protocol": "sftp", "host": "staging.acme.example.com", "port": 22, "username": "deploy",
    "remotePath": "/var/www/staging", "context": "apps/admin" }
]
EOF
  # Goals (.parcel/goal.md): done steps are named like the commits below, so the Goals screen shows their
  # hashes; open steps named like an agent's title ("Apple Pay checkout") show that agent next to them.
  file "$P/.parcel/goal.md" <<EOF
# Ship the storefront on Vercel
Started: $(day -12)
Due: $(day 9)
Budget: \$60

## Done when
- [x] Orders export to CSV for accounting
- [x] API holds up under per-key rate limits
- [ ] Lighthouse score above 90 on product pages

## Steps
- [x] Initial storefront
- [x] Admin: CSV order export
- [x] API: rate limit per key
- [x] Product pages with image zoom
- [x] Checkout: Apple Pay button
- [ ] Apple Pay checkout
- [ ] Order confirmation email
- [ ] Cache order totals at the edge

## Later
- Gift cards
- Saved carts across devices
- Klarna at checkout
- Admin: refunds from the order page
EOF
  repo "$P" "Initial storefront" "Admin: CSV order export" "API: rate limit per key" "Product pages with image zoom" "Checkout: Apple Pay button"
  echo "export const applePay = true;" >> "$P/apps/web/app/checkout/page.tsx"
  file "$P/apps/web/components/pay-button.tsx" <<'EOF'
export function PayButton() { return <button>Pay</button>; }
EOF
  echo "// cache order totals" >> "$P/apps/api/src/index.ts"
  # Two worktrees beside the main folder (whose edits above stay uncommitted there).
  worktree "$P" feature/apple-pay-checkout
  file "$W/apps/web/components/apple-pay-button.tsx" <<'EOF'
export function ApplePayButton({ total }: { total: number }) {
  return <button className="apple-pay" aria-label={`Pay ${total} with Apple Pay`} />;
}
EOF
  commit "$W" "Checkout: Apple Pay button component"
  file "$W/apps/web/app/checkout/actions.ts" <<'EOF'
export async function validateMerchant(url: string) { return fetch("/api/apple-pay/session", { method: "POST", body: url }); }
EOF
  commit "$W" "Checkout: validate the Apple Pay merchant"
  file "$W/apps/api/src/apple-pay.ts" <<'EOF'
export async function session(req: Request): Promise<Response> { return Response.json({ merchantSession: null }); }
EOF
  worktree "$P" chore/upgrade-next-15
  file "$W/apps/web/package.json" <<'EOF'
{ "name": "@acme/web", "scripts": { "dev": "next dev --turbopack", "build": "next build", "start": "next start", "lint": "next lint" },
  "dependencies": { "next": "15.5.4", "react": "19.1.0", "react-dom": "19.1.0" } }
EOF
  commit "$W" "Upgrade to Next.js 15.5 and React 19.1"

  # Classic PHP site uploaded over SFTP / FTP.
  P="$DEMO/studio-site"
  file "$P/index.php" <<'EOF'
<?php include 'header.php'; ?>
<h1>Studio</h1>
EOF
  file "$P/header.php" <<'EOF'
<!doctype html><title>Studio</title>
EOF
  file "$P/assets/css/site.css" <<'EOF'
body { font-family: system-ui; }
EOF
  file "$P/assets/css/layout.css" <<'EOF'
.portfolio { display: flex; flex-wrap: wrap; gap: 16px; }
.portfolio figure { width: 300px; margin: 0; }
EOF
  file "$P/portfolio.php" <<'EOF'
<?php include 'header.php'; ?>
<section class="portfolio">
  <?php foreach (glob('work/*.jpg') as $img): ?><figure><img src="<?= $img ?>" alt=""></figure><?php endforeach; ?>
</section>
EOF
  file "$P/.vscode/sftp.json" <<'EOF'
{
  "name": "Studio",
  "host": "studio.example.com",
  "username": "studio",
  "remotePath": "/public_html",
  "uploadOnSave": true,
  "profiles": {
    "Production": { "protocol": "sftp", "port": 22 },
    "Staging": { "protocol": "ftp", "port": 21, "host": "ftp.studio.example.com", "remotePath": "/staging" }
  }
}
EOF
  file "$P/.parcel/goal.md" <<EOF
# Relaunch the studio site
Started: $(day -3)
Due: $(day 18)
Budget: \$40

## Done when
- [ ] Portfolio loads under a second on 4G
- [ ] Contact form reaches the studio inbox

## Steps
- [x] Site skeleton
- [ ] Portfolio grid
- [ ] Case study pages
- [ ] Contact form with spam check
- [ ] Move staging to SFTP
- [ ] Redirects from the old URLs

## Later
- Dark mode
- Journal section
EOF
  repo "$P" "Site skeleton" "New portfolio grid"
  echo ".grid { display: grid; }" >> "$P/assets/css/site.css"

  # SwiftUI app.
  P="$DEMO/Weather"
  file "$P/Package.swift" <<'EOF'
// swift-tools-version: 6.0
import PackageDescription
let package = Package(name: "Weather", platforms: [.iOS(.v18), .macOS(.v15)], targets: [.executableTarget(name: "Weather")])
EOF
  file "$P/Sources/Weather/WeatherApp.swift" <<'EOF'
import SwiftUI
@main struct WeatherApp: App { var body: some Scene { WindowGroup { Text("Weather") } } }
EOF
  file "$P/.parcel/goal.md" <<EOF
# Weather 1.0 on TestFlight
Started: $(day -26)
Due: $(day -4)
Budget: \$50
Reached: $(day -6)

## Done when
- [x] Forecast and widgets work offline
- [x] Build accepted by TestFlight

## Steps
- [x] Forecast view
- [x] Hourly chart
- [x] Location search
- [x] Widgets
- [x] TestFlight build

## Later
- Apple Watch complication
- Rain alerts
EOF
  repo "$P" "Forecast view" "Hourly chart" "Location search" "Widgets" "TestFlight build"

  # Cloudflare Worker on its own.
  P="$DEMO/edge-links"
  file "$P/package.json" <<'EOF'
{ "name": "edge-links", "scripts": { "dev": "wrangler dev", "deploy": "wrangler deploy" }, "devDependencies": { "wrangler": "3.90.0" } }
EOF
  file "$P/wrangler.toml" <<'EOF'
name = "edge-links"
main = "src/index.ts"
compatibility_date = "2026-10-01"
EOF
  file "$P/src/index.ts" <<'EOF'
export default { async fetch(req: Request) { return Response.redirect("https://example.com", 302); } };
EOF
  repo "$P" "Short links on the edge"

  # Python API.
  P="$DEMO/insights-api"
  file "$P/pyproject.toml" <<'EOF'
[project]
name = "insights-api"
version = "0.4.0"
dependencies = ["fastapi", "uvicorn"]
EOF
  file "$P/app/main.py" <<'EOF'
from fastapi import FastAPI
app = FastAPI()
EOF
  repo "$P" "Events endpoint"

  # Astro blog.
  P="$DEMO/blog"
  file "$P/package.json" <<'EOF'
{ "name": "blog", "scripts": { "dev": "astro dev", "build": "astro build" }, "dependencies": { "astro": "5.0.0" } }
EOF
  file "$P/astro.config.mjs" <<'EOF'
export default {};
EOF
  file "$P/netlify.toml" <<'EOF'
[build]
command = "npm run build"
publish = "dist"
EOF
  repo "$P" "First post"

  # Rust CLI.
  P="$DEMO/ledger-cli"
  file "$P/Cargo.toml" <<'EOF'
[package]
name = "ledger-cli"
version = "0.3.1"
edition = "2024"
EOF
  file "$P/src/main.rs" <<'EOF'
fn main() { println!("ledger"); }
EOF
  file "$P/.parcel/goal.md" <<EOF
# ledger-cli 0.4 with bank imports
Started: $(day -9)
Due: $(day 2)
Budget: \$15

## Done when
- [x] Imports statements from three banks
- [ ] Re-importing a file adds nothing twice

## Steps
- [x] Parse ledger files
- [x] Import CSV statements
- [ ] Skip duplicate transactions
- [ ] Release 0.4.0 on crates.io

## Later
- OFX import
- Monthly report as HTML
EOF
  repo "$P" "Parse ledger files" "Import CSV statements"
  worktree "$P" feature/csv-import
  file "$W/src/csv_import.rs" <<'EOF'
/// One row of a bank statement: date, payee, amount in cents.
pub struct Row { pub date: String, pub payee: String, pub cents: i64 }
EOF
  commit "$W" "CSV import: statement rows"

  # Go service.
  P="$DEMO/relay"
  file "$P/go.mod" <<'EOF'
module example.com/relay

go 1.23
EOF
  file "$P/main.go" <<'EOF'
package main

func main() {}
EOF
  repo "$P" "Webhook relay"

  # Game monorepo: a Unity app (app/Wordyol) and a Go server (server), with two worktrees.
  P="$DEMO/wordiz"
  file "$P/.gitignore" <<'EOF'
app/Wordyol/Library/
app/Wordyol/Temp/
app/Wordyol/Logs/
app/Wordyol/UserSettings/
server/bin/
EOF
  file "$P/app/Wordyol/ProjectSettings/ProjectVersion.txt" <<'EOF'
m_EditorVersion: 6000.0.23f1
m_EditorVersionWithRevision: 6000.0.23f1 (1c4764c07fb4)
EOF
  file "$P/app/Wordyol/ProjectSettings/ProjectSettings.asset" <<'EOF'
%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!129 &1
PlayerSettings:
  companyName: Wordiz
  productName: Wordyol
EOF
  file "$P/app/Wordyol/Packages/manifest.json" <<'EOF'
{ "dependencies": { "com.unity.ugui": "2.0.0", "com.unity.textmeshpro": "3.0.9" } }
EOF
  file "$P/app/Wordyol/Assets/Scripts/HomeScreen.cs" <<'EOF'
using UnityEngine;

public class HomeScreen : MonoBehaviour
{
    public void Play() { Debug.Log("Play"); }
}
EOF
  file "$P/app/Wordyol/Assets/Scripts/Leaderboard.cs" <<'EOF'
using UnityEngine;

public class Leaderboard : MonoBehaviour
{
    public string endpoint = "https://api.wordiz.example.com/leaderboard";
}
EOF
  file "$P/server/go.mod" <<'EOF'
module github.com/wordiz/server

go 1.23
EOF
  file "$P/server/main.go" <<'EOF'
package main

import "net/http"

func main() {
	http.HandleFunc("/leaderboard", leaderboard)
	http.ListenAndServe(":8080", nil)
}
EOF
  file "$P/server/leaderboard.go" <<'EOF'
package main

import "net/http"

func leaderboard(w http.ResponseWriter, r *http.Request) { w.Write([]byte("[]")) }
EOF
  repo "$P" "Wordyol: home screen and word grid" "Server: leaderboard endpoint" "Daily puzzle seed from the server" "Wordyol: leaderboard screen"
  worktree "$P" feature/home-play-rewards
  file "$W/app/Wordyol/Assets/Scripts/PlayRewards.cs" <<'EOF'
using UnityEngine;

public class PlayRewards : MonoBehaviour
{
    public int coinsPerWin = 10;
}
EOF
  commit "$W" "Home: rewards for playing every day"
  file "$W/server/rewards.go" <<'EOF'
package main

import "net/http"

func rewards(w http.ResponseWriter, r *http.Request) { w.Write([]byte(`{"coins":0}`)) }
EOF
  commit "$W" "Server: rewards endpoint"
  # Uncommitted: the home screen wires the rewards in, the server routes them.
  printf '%s\n' "// TODO: show today's reward under the Play button" >> "$W/app/Wordyol/Assets/Scripts/HomeScreen.cs"
  printf '%s\n' "// TODO: http.HandleFunc(\"/rewards\", rewards)" >> "$W/server/main.go"
  worktree "$P" fix/leaderboard-sync
  file "$W/server/leaderboard.go" <<'EOF'
package main

import "net/http"

// Scores are read after the write is committed, so a new score shows up on the next fetch.
func leaderboard(w http.ResponseWriter, r *http.Request) { w.Header().Set("Cache-Control", "no-store"); w.Write([]byte("[]")) }
EOF
  commit "$W" "Leaderboard: don't cache scores between syncs"

  # Self-hosted status page as a Docker Compose stack (the compose file owns the folder; the Dockerfile builds its app).
  P="$DEMO/status-stack"
  file "$P/compose.yaml" <<'EOF'
services:
  web:
    build: .
    ports: ["8080:8080"]
    depends_on: [db]
  db:
    image: postgres:17
    volumes: [pgdata:/var/lib/postgresql/data]
volumes:
  pgdata:
EOF
  file "$P/Dockerfile" <<'EOF'
FROM node:22-alpine
WORKDIR /app
COPY . .
CMD ["node", "server.js"]
EOF
  file "$P/server.js" <<'EOF'
require("http").createServer((req, res) => res.end("ok")).listen(8080);
EOF
  repo "$P" "Status page with Postgres"

  # Parcel's data for the demo: three workspaces of these folders (opens on Client work), two connections of its own.
  mkdir -p "$DATA"
  python3 -I - "$DEMO" "$DATA" <<'EOF'
import json, sys, os
demo, data = sys.argv[1], sys.argv[2]
def ws(id, name, icon, names):
    return {"id": id, "name": name, "folders": [os.path.join(demo, n) for n in names], "icon": icon}
state = {
  "workspaces": [
    ws("client", "Client work", "💼", ["acme-store", "studio-site", "blog"]),
    ws("own", "Own products", "📦", ["Weather", "ledger-cli", "relay", "wordiz"]),
    ws("lab", "Experiments", "🧪", ["edge-links", "insights-api", "status-stack"]),
  ],
  "workspace": "local:client",
  "settings": {"file_icons": "symbols", "menu_bar_servers": False},
}
json.dump(state, open(os.path.join(data, "state.json"), "w"), indent=2)
conns = [
  {"name": "Shared hosting", "protocol": "ftps", "host": "ftp.example.net", "port": 21, "username": "acme", "remotePath": "/htdocs"},
  {"name": "Backup box", "protocol": "sftp", "host": "10.0.4.12", "port": 22, "username": "backup", "remotePath": "/srv/backups", "group": "Infrastructure"},
]
json.dump(conns, open(os.path.join(data, "connections.json"), "w"), indent=2)
EOF
fi

# A stand-in for Claude Code, for the deck, the chat view and screenshots. It looks like Claude Code in the
# terminal (the welcome box, a spinner while it works, tool calls with their results, diffs, the input box),
# reports its state to Parcel through the same local hook agents use (busy, a tool, waiting for approval,
# idle) and writes its conversation in Claude Code's own log format, so ⇧⌘J shows it as a chat. It answers
# keys: 1 / 2 / 3 on its approval question, and a prompt typed once it is idle gets a short demo reply.
#   .demo-agent.py <busy|ask|idle> <title> <project> <logs folder>
file "$DEMO/.demo-agent.py" <<'EOF'
import json, os, sys, time, uuid, shutil, select, textwrap, random, urllib.request, datetime as dt
mode, title, project, logs = sys.argv[1:5]
cwd = os.getcwd()
task = title.split(" ", 1)[1] if title.startswith("✳ ") else title
port = os.environ.get("PARCEL_HOOK_PORT", "")
if not port:
    try: port = open(os.path.join(os.environ.get("PARCEL_RUNTIME_ROOT", os.path.expanduser("~/.parcel")), "hook-port")).read().strip()
    except OSError: pass
term_id = os.environ.get("PARCEL_TERMINAL_ID", "")
sid = str(uuid.uuid4())
tdir = os.path.join(logs, "claude", "projects", cwd.replace("/", "-").replace(" ", "-"))
os.makedirs(tdir, exist_ok=True)
tpath = os.path.join(tdir, sid + ".jsonl")
open(tpath, "a").close()

def hook(event, tool="", tool_input=None, prompt=None):
    if not port: return
    body = {"event": event, "terminalId": term_id, "agent": "claude", "toolName": tool, "command": task, "cwd": cwd,
            "session_id": sid, "transcript_path": tpath}
    if tool_input is not None: body["tool_input"] = tool_input
    if prompt is not None: body["prompt"] = prompt
    try: urllib.request.urlopen(urllib.request.Request("http://127.0.0.1:%s/hook" % port, json.dumps(body).encode(), {"Content-Type": "application/json"}), timeout=1).read()
    except Exception: pass

def log(kind, content, msg_id=None):
    entry = {"type": kind, "sessionId": sid, "cwd": cwd, "uuid": str(uuid.uuid4()), "isSidechain": False,
             "timestamp": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")}
    if kind == "user": entry["message"] = {"role": "user", "content": content}
    else: entry["message"] = {"id": msg_id or "msg_" + uuid.uuid4().hex[:20], "role": "assistant", "model": "claude-opus-5-5", "content": content}
    with open(tpath, "a") as f: f.write(json.dumps(entry) + "\n")

# Colours for a light or a dark terminal alike.
R, B = "\033[0m", "\033[1m"
GRAY, ORANGE, GREEN, RED = "\033[38;2;136;136;136m", "\033[38;2;215;119;87m", "\033[38;2;44;160;76m", "\033[38;2;200;60;60m"
ADD, DEL = "\033[48;2;105;219;124;38;2;0;0;0m", "\033[48;2;255;168;180;38;2;0;0;0m"
out = sys.stdout
width = lambda: max(50, min(shutil.get_terminal_size((100, 30)).columns, 120))
fit = lambda t, n: t if len(t) <= n else t[: max(0, n - 1)] + "…"
state = {"box": True, "footer": 0, "status": None, "since": 0., "tokens": 0, "typed": "", "idle": False, "frame": 0}
SPIN = "·✢✳✶✻✽✻✶✳✢"

def footer():
    w, lines = width(), []
    if state["status"]:
        secs = int(time.time() - state["since"])
        lines.append(f"{ORANGE}{SPIN[state['frame'] % len(SPIN)]} {state['status']}…{R} {GRAY}({secs}s · ↓ {state['tokens'] / 1000:.1f}k tokens · esc to interrupt){R}")
        lines.append("")
    if not state["box"]:
        out.write("\n".join(lines) + ("\n" if lines else "")); state["footer"] = len(lines); return
    typed = state["typed"]
    # A paste of several lines shows as Claude Code shows it, one placeholder.
    if "\n" in typed: typed = f"[Pasted text #1 +{typed.count(chr(10))} lines]"
    typed = typed[-(w - 6):]
    lines.append(GRAY + "╭" + "─" * (w - 2) + "╮" + R)
    lines.append(GRAY + "│" + R + " > " + typed + " " * (w - 5 - len(typed)) + GRAY + "│" + R)
    lines.append(GRAY + "╰" + "─" * (w - 2) + "╯" + R)
    lines.append("  " + GRAY + ("? for shortcuts" if state["idle"] else "⏵⏵ accept edits on (shift+tab to cycle)") + R)
    out.write("\n".join(lines) + "\n")
    state["footer"] = len(lines)

def clear():
    if state["footer"]: out.write(f"\033[{state['footer']}F\033[J")
    state["footer"] = 0

def emit(*lines):
    clear()
    for l in lines: out.write(l + "\n")
    footer(); out.flush()

def replace_last(line):
    clear(); out.write("\033[1F\033[2K" + line + "\n"); footer(); out.flush()

def wrap(text, first, rest):
    w = width() - 4
    return [(first if i == 0 else rest) + l for i, l in enumerate(textwrap.wrap(text, w) or [""])]

# Keys: typed text shows in the input box; Enter hands it to `on_enter`.
fd = sys.stdin.fileno()
try:
    import termios, tty
    saved = termios.tcgetattr(fd); tty.setcbreak(fd)
    import atexit; atexit.register(lambda: termios.tcsetattr(fd, termios.TCSADRAIN, saved))
except Exception: pass
on_enter = [None]
def keys():
    try: data = os.read(fd, 1024).decode(errors="ignore")
    except OSError: return
    i = 0
    while i < len(data):
        c = data[i]
        if c == "\033":  # escape sequences (bracketed paste, arrows) are skipped, their text kept
            j = i + 1
            if j < len(data) and data[j] == "[":
                j += 1
                while j < len(data) and not (data[j].isalpha() or data[j] == "~"): j += 1
            seq = data[i + 1:j + 1]
            if seq == "[200~": state["paste"] = True
            elif seq == "[201~": state["paste"] = False
            i = j + 1; continue
        if c in "\r\n" and state.get("paste"): state["typed"] += "\n"
        elif c in "\r\n":
            text, state["typed"] = state["typed"], ""
            if on_enter[0]: on_enter[0](text)
        elif c in "\x7f\b": state["typed"] = state["typed"][:-1]
        elif c.isprintable(): state["typed"] += c
        i += 1

def wait(secs, status=None):
    if status: state["status"], state["since"] = status, time.time()
    end = time.time() + secs
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.12)
        if r: keys()
        state["frame"] += 1
        if state["status"]: state["tokens"] += random.randint(8, 40)
        clear(); footer(); out.flush()

def say(text, secs=1.0):
    wait(secs, "Thinking")
    log("assistant", [{"type": "text", "text": text}])
    emit("", *wrap(text, "⏺ ", "  "))

def tool(name, arg, result, secs=1.2, tool_input=None, verb="Working"):
    tid = "toolu_" + uuid.uuid4().hex[:22]
    tool_input = tool_input or {}
    hook("PreToolUse", name, tool_input)
    log("assistant", [{"type": "tool_use", "id": tid, "name": name, "input": tool_input}])
    emit("", f"{GRAY}⏺{R} {B}{name}{R}({arg})")
    wait(secs, verb)
    replace_last(f"{GREEN}⏺{R} {B}{name}{R}({arg})")
    emit(*wrap(result, f"  {GRAY}⎿{R}  ", "     "))
    log("user", [{"type": "tool_result", "tool_use_id": tid, "content": result}])
    hook("PostToolUse", name)

def diff_lines(start, removed, added, w=None, pre="      ", post=""):
    w, rows = w or width() - 8, []
    for k, l in enumerate(removed): rows.append(pre + DEL + fit(f"{start + k:>4} - {l}", w).ljust(w) + R + post)
    for k, l in enumerate(added): rows.append(pre + ADD + fit(f"{start + k:>4} + {l}", w).ljust(w) + R + post)
    return rows

def edit(path, start, removed, added, secs=1.2):
    tid = "toolu_" + uuid.uuid4().hex[:22]
    tool_input = {"file_path": os.path.join(cwd, path), "old_string": "\n".join(removed), "new_string": "\n".join(added)}
    hook("PreToolUse", "Edit", tool_input)
    log("assistant", [{"type": "tool_use", "id": tid, "name": "Edit", "input": tool_input}])
    wait(secs, "Editing")
    result = f"Updated {path} with {len(added)} addition{'s' * (len(added) != 1)} and {len(removed)} removal{'s' * (len(removed) != 1)}"
    emit("", f"{GREEN}⏺{R} {B}Update{R}({path})", f"  {GRAY}⎿{R}  {result}", *diff_lines(start, removed, added))
    log("user", [{"type": "tool_result", "tool_use_id": tid, "content": result}])
    hook("PostToolUse", "Edit")

def prompt(text):
    log("user", text)
    hook("UserPromptSubmit", prompt=text)
    emit("", f"{GRAY}>{R} {text}")

def done():
    state["status"], state["idle"] = None, True
    hook("Stop")
    emit("")
    def reply(text):
        if not text.strip(): return
        state["idle"] = False
        if text.startswith("A second opinion from") and project == "ledger-cli":
            # Parcel handed a reviewer's review back: the points are checked and fixed, as asked.
            log("user", text.strip())
            hook("UserPromptSubmit", prompt=text.strip())
            emit("", f"{GRAY}>{R} {text.splitlines()[0]}", f"  {GRAY}[Pasted text #1 +{text.count(chr(10))} lines]{R}")
            say("Codex is right on both points. An empty statement panics on the header row, and a quoted payee with a comma (\"Acme, Inc.\") is split into two columns, so the amount is read from the wrong one. Fixing both.", 1.4)
            edit("src/csv_import.rs", 14, ["    let header = rows.next().unwrap();"], ["    let Some(header) = rows.next() else { return Ok(vec![]) };"], 1.1)
            edit("src/csv_import.rs", 22, ["    let fields: Vec<&str> = line.split(',').collect();"], ["    let fields = split_quoted(line);"], 1.1)
            tool("Bash", "cargo test", "running 5 tests … test result: ok. 5 passed; 0 failed; finished in 0.02s", 2.2, {"command": "cargo test"}, "Testing")
            say("Both fixed: an empty statement imports nothing instead of panicking, and quoted payees keep their commas. Two new tests cover them (empty_statement_imports_nothing, quoted_payee_keeps_comma); 5 passed. Nothing in the review I disagree with.", 0.8)
        else:
            prompt(text.strip())
            say("This is Parcel's demo, so nothing runs here. In your own project, Claude Code would now work on that, and you would see each step here and in the chat.", 1.6)
        state["status"], state["idle"] = None, True
        hook("Stop"); emit("")
    on_enter[0] = reply
    while True: wait(3600)

# The welcome box, the title Claude Code sets, the prompt. Pastes come bracketed, as Claude Code asks for.
out.write("\033]0;" + title + "\007\033[?2004h")
w = min(width(), 64)
here = cwd.replace(os.path.expanduser("~"), "~", 1)
def box(plain, color=""):
    plain = fit(plain, w - 4)
    return GRAY + "│" + R + " " + color + plain + R + " " * (w - 3 - len(plain)) + GRAY + "│" + R
print(GRAY + "╭" + "─" * (w - 2) + "╮" + R)
print(GRAY + "│" + R + f" {ORANGE}✻{R} Welcome to {B}Claude Code{R}!" + " " * (w - 28) + GRAY + "│" + R)
print(box(""))
print(box("  /help for help, /status for your current setup", GRAY))
print(box(""))
print(box("  cwd: " + here, GRAY))
print(GRAY + "╰" + "─" * (w - 2) + "╯" + R)
footer(); out.flush()
hook("agent_start")
time.sleep(0.6)

if project == "acme-store":
    prompt("Add Apple Pay to checkout with the Payment Request API, keep the card form as the fallback")
    say("I'll add an Apple Pay button to checkout using the Payment Request API, with the card form as fallback.", 1.4)
    tool("Read", "apps/web/app/checkout/page.tsx", "Read 64 lines", 1.0, {"file_path": os.path.join(cwd, "apps/web/app/checkout/page.tsx")})
    tool("Search", 'pattern: "PaymentRequest", path: "apps/web"', "Found 0 files", 0.9, {"pattern": "PaymentRequest", "path": "apps/web"})
    tool("Write", "apps/web/components/apple-pay-button.tsx", "Wrote 41 lines to apps/web/components/apple-pay-button.tsx", 1.6, {"file_path": os.path.join(cwd, "apps/web/components/apple-pay-button.tsx")})
    edit("apps/web/app/checkout/page.tsx", 18, ["      <CardForm total={cart.total} />"], ["      <ApplePayButton total={cart.total} />", "      <CardForm total={cart.total} />"])
    tool("Bash", "pnpm lint", "apps/web/components/apple-pay-button.tsx  12:9  error  'session' is assigned a value but never used", 2.2, {"command": "pnpm lint"}, "Linting")
    say("One lint error: the merchant session isn't passed to complete(). Fixing it.", 1.1)
    edit("apps/web/components/apple-pay-button.tsx", 27, ["    await event.complete()"], ["    await event.complete(session)"])
    tool("Bash", "pnpm lint", "✔ No ESLint warnings or errors", 2.0, {"command": "pnpm lint"}, "Linting")
    i = 0
    while True:
        i += 1
        [lambda: tool("Bash", "pnpm --filter @acme/web build", "✓ Compiled /checkout in 3.8 s (212 kB first load)", 7, {"command": "pnpm --filter @acme/web build"}, "Building"),
         lambda: tool("Read", "apps/web/app/checkout/actions.ts", "Read 64 lines", 5, {"file_path": os.path.join(cwd, "apps/web/app/checkout/actions.ts")}),
         lambda: edit("apps/web/app/checkout/actions.ts", 40, ["  return { ok: true }"], ["  const merchant = await validateMerchant(url)", "  return { ok: true, merchant }"], 6),
         lambda: tool("Search", 'pattern: "canMakePayment"', "Found 2 matches in apple-pay-button.tsx", 5, {"pattern": "canMakePayment"})][i % 4]()
elif project == "studio-site":
    prompt("The portfolio rows end ragged; make it a proper grid")
    say("I'll look at how the portfolio is laid out now before changing anything.", 1.6)
    tool("Read", "portfolio.php", "Read 48 lines", 1.4, {"file_path": os.path.join(cwd, "portfolio.php")})
    tool("Read", "assets/css/layout.css", "Read 31 lines", 1.3, {"file_path": os.path.join(cwd, "assets/css/layout.css")})
    say("The portfolio wraps fixed 300 px figures with flexbox, so rows end ragged. A grid with auto-fill columns fills every row, and a fixed aspect ratio keeps the thumbnails even.", 1.2)
    old, new = [".portfolio { display: flex; flex-wrap: wrap; gap: 16px; }"], [".portfolio { display: grid; grid-template-columns: repeat(auto-fill, minmax(260px, 1fr)); gap: 24px; }", ".portfolio img { aspect-ratio: 4 / 3; object-fit: cover; }"]
    tool_input = {"file_path": os.path.join(cwd, "assets/css/layout.css"), "old_string": old[0], "new_string": "\n".join(new)}
    tid = "toolu_" + uuid.uuid4().hex[:22]
    log("assistant", [{"type": "tool_use", "id": tid, "name": "Edit", "input": tool_input}])
    hook("PreToolUse", "Edit", tool_input)
    w = width() - 2
    line = lambda s="", plain=None: ORANGE + "│" + R + " " + s + " " * max(0, w - 3 - len(plain if plain is not None else s)) + ORANGE + "│" + R
    state["status"], state["box"] = None, False
    emit("", ORANGE + "╭" + "─" * (w - 2) + "╮" + R, line(B + "Edit file" + R, "Edit file"), line(GRAY + "assets/css/layout.css" + R, "assets/css/layout.css"), line(),
         *diff_lines(12, old, new, w - 4, ORANGE + "│" + R + " ", " " + ORANGE + "│" + R),
         line(), line("Do you want to make this edit to layout.css?"),
         line(f"{ORANGE}❯ 1. Yes{R}", "❯ 1. Yes"), line("  2. Yes, allow all edits during this session (shift+tab)"),
         line("  3. No, and tell Claude what to do differently (esc)"), ORANGE + "╰" + "─" * (w - 2) + "╯" + R)
    hook("PermissionRequest", "Edit", tool_input)
    answer = []
    on_enter[0] = lambda text: answer.append(text.strip() or "1")
    while not answer:
        wait(0.3)
        t = state["typed"].strip()
        if t in ("1", "2", "3"): state["typed"] = ""; answer.append(t)
    on_enter[0] = None
    state["box"] = True
    if answer[0] == "3":
        log("user", [{"type": "tool_result", "tool_use_id": tid, "content": "The user doesn't want to proceed with this tool use.", "is_error": True}])
        emit("", f"{RED}⏺{R} {B}Update{R}(assets/css/layout.css)", f"  {GRAY}⎿{R}  User rejected update to assets/css/layout.css")
        hook("PostToolUse", "Edit")
        say("Understood, I left layout.css as it is. Tell me how you'd like the grid instead.", 0.8)
    else:
        result = "Updated assets/css/layout.css with 2 additions and 1 removal"
        log("user", [{"type": "tool_result", "tool_use_id": tid, "content": result}])
        emit("", f"{GREEN}⏺{R} {B}Update{R}(assets/css/layout.css)", f"  {GRAY}⎿{R}  {result}")
        hook("PostToolUse", "Edit")
        tool("Bash", "php -l portfolio.php", "No syntax errors detected in portfolio.php", 1.4, {"command": "php -l portfolio.php"}, "Checking")
        say("Done: the portfolio is a grid now. Rows fill the width at any size and every thumbnail is 4:3.", 1.0)
    done()
else:
    prompt("Add CSV import for bank statements: `ledger import statement.csv`")
    say("I'll add a CSV statement parser and hook it up to `ledger import`.", 0.9)
    tool("Read", "src/main.rs", "Read 86 lines", 0.8, {"file_path": os.path.join(cwd, "src/main.rs")})
    tool("Read", "Cargo.toml", "Read 14 lines", 0.7, {"file_path": os.path.join(cwd, "Cargo.toml")})
    tool("Write", "src/csv_import.rs", "Wrote 58 lines to src/csv_import.rs", 1.4, {"file_path": os.path.join(cwd, "src/csv_import.rs")})
    edit("src/main.rs", 4, [], ["mod csv_import;"], 1.0)
    tool("Bash", "cargo test", "running 3 tests … test result: ok. 3 passed; 0 failed; finished in 0.02s", 2.4, {"command": "cargo test"}, "Testing")
    say("CSV import works: `ledger import statement.csv` turns each row into a transaction. Tests: parses_quoted_payee, parses_negative_amounts, skips_header_row (3 passed). Next step on the goal: skip rows that were already imported.", 0.6)
    done()
EOF

# A stand-in for Codex giving a second opinion on the ledger-cli agent's CSV import (Parcel links the two tabs:
# "Codex is reviewing" on Claude Code's tab, then "Send to Claude Code"). It looks like Codex in the terminal,
# reads the other agent's last reply with `parcel read`, reports its state through the hook as `codex`, and
# writes its conversation in Codex's own log format, so the review Parcel hands back is the one shown here.
#   .demo-codex.py <logs folder>
file "$DEMO/.demo-codex.py" <<'EOF'
import json, os, sys, time, uuid, shutil, select, textwrap, random, subprocess, urllib.request, datetime as dt
logs = sys.argv[1]
cwd = os.getcwd()
port = os.environ.get("PARCEL_HOOK_PORT", "")
term_id = os.environ.get("PARCEL_TERMINAL_ID", "")
sid = str(uuid.uuid4())
now = dt.datetime.now(dt.timezone.utc)
iso = lambda: dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")
home = os.environ.get("CODEX_HOME") or os.path.join(logs, "codex")
tdir = os.path.join(home, "sessions", now.strftime("%Y/%m/%d"))
os.makedirs(tdir, exist_ok=True)
tpath = os.path.join(tdir, "rollout-%s-%s.jsonl" % (now.strftime("%Y-%m-%dT%H-%M-%S"), sid))
def log(kind, payload):
    with open(tpath, "a") as f: f.write(json.dumps({"type": kind, "timestamp": iso(), "payload": payload}) + "\n")
log("session_meta", {"id": sid, "cwd": cwd})
log("turn_context", {"model": "gpt-6.1-sol", "cwd": cwd})

def hook(event, tool="", prompt=None):
    if not port: return
    body = {"event": event, "terminalId": term_id, "agent": "codex", "toolName": tool, "cwd": cwd, "session_id": sid, "transcript_path": tpath}
    if prompt is not None: body["prompt"] = prompt
    try: urllib.request.urlopen(urllib.request.Request("http://127.0.0.1:%s/hook" % port, json.dumps(body).encode(), {"Content-Type": "application/json"}), timeout=1).read()
    except Exception: pass

R, B, DIM = "\033[0m", "\033[1m", "\033[2m"
GRAY, CYAN, GREEN, MAG = "\033[38;2;136;136;136m", "\033[38;2;80;160;220m", "\033[38;2;44;160;76m", "\033[38;2;170;110;220m"
out = sys.stdout
width = lambda: max(50, min(shutil.get_terminal_size((100, 30)).columns, 110))
state = {"status": None, "since": 0., "footer": 0, "typed": "", "idle": False}

def footer():
    lines = []
    if state["status"]:
        secs = int(time.time() - state["since"])
        dots = "•" if int(time.time() * 2) % 2 else "◦"
        lines += [f"{MAG}{dots}{R} {B}{state['status']}{R} {GRAY}({secs}s • esc to interrupt){R}", ""]
    lines.append(f"{B}›{R} " + (state["typed"] or GRAY + "Ask Codex to do anything" + R))
    lines.append(f"  {GRAY}⏎ send   ⇧⏎ newline   ⌃T transcript   ⌃C quit{R}")
    out.write("\n".join(lines) + "\n"); state["footer"] = len(lines)

def clear():
    if state["footer"]: out.write(f"\033[{state['footer']}F\033[J")
    state["footer"] = 0

def emit(*lines):
    clear()
    for l in lines: out.write(l + "\n")
    footer(); out.flush()

fd = sys.stdin.fileno()
try:
    import termios, tty
    saved = termios.tcgetattr(fd); tty.setcbreak(fd)
    import atexit; atexit.register(lambda: termios.tcsetattr(fd, termios.TCSADRAIN, saved))
except Exception: pass

def wait(secs, status=None):
    if status: state["status"], state["since"] = status, time.time()
    end = time.time() + secs
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.15)
        if r:
            try: os.read(fd, 1024)
            except OSError: pass
        clear(); footer(); out.flush()

def wrap(text, first="  ", rest="  "):
    w = width() - 4
    return [(first if i == 0 else rest) + l for i, l in enumerate(textwrap.wrap(text, w) or [""])]

def ran(cmd, result, secs, status="Working"):
    hook("PreToolUse", "Bash")
    wait(secs, status)
    log("response_item", {"type": "function_call", "name": "shell", "arguments": json.dumps({"command": ["bash", "-lc", cmd]}), "call_id": "call_" + uuid.uuid4().hex[:12]})
    emit("", f"{GREEN}•{R} {B}Ran{R} {cmd}", *[f"  {GRAY}└{R} {l}" if i == 0 else f"    {l}" for i, l in enumerate(result)])
    hook("PostToolUse", "Bash")

# The header Codex draws, the title it sets.
out.write("\033]0;Codex\007")
here = cwd.replace(os.path.expanduser("~"), "~", 1)
w = min(width(), 60)
box = lambda t: GRAY + "│" + R + " " + t + " " * max(0, w - 3 - len(t.replace(B, "").replace(R, "").replace(GRAY, ""))) + GRAY + "│" + R
print(GRAY + "╭" + "─" * (w - 2) + "╮" + R)
print(box(f"{B}>_ OpenAI Codex{R} {GRAY}(v0.98.0){R}"))
print(box(""))
print(box(f"{GRAY}model:{R}     gpt-6.1-sol   {GRAY}/model to change{R}"))
print(box(f"{GRAY}directory:{R} {here}"))
print(GRAY + "╰" + "─" * (w - 2) + "╯" + R)
footer(); out.flush()
hook("agent_start")

ask = ("Second opinion: Claude Code just worked in this repository (branch main). Review its work. Don't edit any files; this is a review only.\n\n"
       "What it was asked:\nAdd CSV import for bank statements: `ledger import statement.csv`\n\nChanged files:\nM src/main.rs\nA src/csv_import.rs\n\n"
       "Read them with `git diff`. Reply with the problems first, most serious first, each with file:line and why it matters.")
log("response_item", {"type": "message", "role": "user", "content": [{"type": "input_text", "text": ask}]})
hook("UserPromptSubmit", prompt=ask)
emit("", f"{B}›{R} Second opinion: Claude Code just worked in this repository (branch main). Review its",
     "  work. Don't edit any files; this is a review only.", f"  {GRAY}[+9 lines]{R}")

# Waits for the agent it reviews to finish its turn (a real reviewer is asked once it has).
wait(7.5, "Working")
ran("parcel read claude --reply", ["# Claude Code (term-3), idle · last reply", "CSV import works: `ledger import statement.csv` turns each row into a", "transaction. Tests: parses_quoted_payee, parses_negative_amounts… (3 passed)"], 1.6)
ran("git diff --stat", ["src/csv_import.rs | 58 ++++++++++++++++++++++++++", "src/main.rs       |  1 +"], 1.4)
ran("sed -n '1,60p' src/csv_import.rs", ["pub fn import(path: &Path) -> Result<Vec<Transaction>> {", "… (58 lines)"], 1.6)
ran("cargo test", ["test result: ok. 3 passed; 0 failed"], 2.2)
wait(2.4, "Thinking")
review = [
    "Two problems, most serious first:",
    "1. src/csv_import.rs:14 — `rows.next().unwrap()` panics on an empty statement (a bank export with no rows for the month is common). Return an empty list instead.",
    "2. src/csv_import.rs:22 — each line is split on every comma, so a quoted payee like \"Acme, Inc.\" becomes two columns and the amount is read from the wrong one. The test parses_quoted_payee only covers a payee without a comma. Honour the quotes (or use the csv crate).",
    "The rest matches the request: `ledger import statement.csv` is wired up in src/main.rs and the three tests pass.",
]
log("response_item", {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "\n\n".join(review)}]})
state["status"] = None
lines = [GRAY + "─ Worked for 17s " + "─" * max(0, width() - 20) + R, ""]
for k, para in enumerate(review):
    lines += wrap(para, f"{GREEN}•{R} " if k == 0 else "  ", "  ") + [""]
emit("", *lines[:-1])
hook("Stop")
while True: wait(3600)
EOF

# The tabs Parcel opens with (rewritten on every launch, so the deck shows up each time): the acme-store
# page and three agents at work, each in its own project: two in Client work, one in Own products.
python3 -I - "$DEMO" "$DATA" <<'EOF'
import json, sys, os, shlex
demo, data = sys.argv[1], sys.argv[2]
path = os.path.join(data, "state.json")
state = json.load(open(path))
script = os.path.join(demo, ".demo-agent.py")
logs = os.path.join(demo, ".agent-logs")
def agent(project, mode, title):
    return {"kind": "terminal", "cwd": os.path.join(demo, project), "name": title,
            "command": " ".join(shlex.quote(a) for a in ["python3", "-I", script, mode, title, project, logs])}
if any(w.get("id") == "client" for w in state.get("workspaces", [])): state["workspace"] = "local:client"
state["session"] = {
  "tabs": [
    {"kind": "home", "path": os.path.join(demo, "acme-store"), "name": "acme-store"},
    agent("acme-store", "busy", "✳ Apple Pay checkout"),
    agent("studio-site", "ask", "✳ Portfolio grid"),
    agent("ledger-cli", "idle", "✳ CSV import"),
    # Codex's second opinion on that CSV import, linked to it (review_of: its place in this list).
    {"kind": "terminal", "cwd": os.path.join(demo, "ledger-cli"), "name": "Second opinion", "review_of": 3,
     "command": " ".join(shlex.quote(a) for a in ["python3", "-I", os.path.join(demo, ".demo-codex.py"), logs])},
  ],
  "active": 1, "bottom": [], "bottom_open": False,
}
json.dump(state, open(path, "w"), indent=2, ensure_ascii=False)
EOF

# Spend and limits: agent logs of its own (Claude Code and Codex read CLAUDE_CONFIG_DIR / CODEX_HOME, and so
# does Parcel), dated from today on every launch, so the title bar's spend, the limit ring and the Goals'
# spend have something to show. Yours in ~/.claude and ~/.codex are not read.
LOGS="$DEMO/.agent-logs"
rm -rf "$LOGS"
python3 -I - "$DEMO" "$LOGS" <<'EOF'
import json, sys, os, random, datetime as dt
demo, logs = sys.argv[1], sys.argv[2]
rnd = random.Random(7)
now = dt.datetime.now(dt.timezone.utc)
iso = lambda t: t.strftime("%Y-%m-%dT%H:%M:%S.000Z")
# Folder, Claude messages per day (spread over the last two weeks).
folders = [
  ("acme-store", 70), (".worktrees/acme-store/feature-apple-pay-checkout", 45), ("studio-site", 40),
  ("blog", 6), ("ledger-cli", 25), (".worktrees/ledger-cli/feature-csv-import", 15), ("wordiz", 30), ("Weather", 12),
]
for i, (folder, per_day) in enumerate(folders):
    cwd = os.path.join(demo, folder)
    d = os.path.join(logs, "claude", "projects", "demo-" + str(i))
    os.makedirs(d, exist_ok=True)
    sid = "demo-session-%d" % i
    with open(os.path.join(d, sid + ".jsonl"), "w") as f:
        for day in range(13, -1, -1):
            for k in range(max(0, int(per_day * rnd.uniform(.3, 1.2)) // (3 if day > 6 else 1))):
                t = now - dt.timedelta(days=day, minutes=rnd.randint(0, 600))
                if t > now: t = now
                usage = {"input_tokens": rnd.randint(800, 4000), "cache_read_input_tokens": rnd.randint(60_000, 260_000),
                         "cache_creation_input_tokens": rnd.randint(0, 8_000), "output_tokens": rnd.randint(400, 3_000)}
                f.write(json.dumps({"type": "assistant", "timestamp": iso(t), "cwd": cwd, "sessionId": sid, "requestId": "req_%d_%d_%d" % (i, day, k),
                                    "message": {"id": "msg_%d_%d_%d" % (i, day, k), "model": "claude-opus-5-5", "usage": usage}}) + "\n")
# Codex in ledger-cli, with its plan limits (the ring in the title bar).
d = os.path.join(logs, "codex", "sessions", now.strftime("%Y/%m/%d"))
os.makedirs(d, exist_ok=True)
cwd = os.path.join(demo, "ledger-cli")
with open(os.path.join(d, "rollout-demo.jsonl"), "w") as f:
    t0 = now - dt.timedelta(hours=3)
    f.write(json.dumps({"type": "session_meta", "timestamp": iso(t0), "payload": {"id": "demo-codex", "cwd": cwd}}) + "\n")
    f.write(json.dumps({"type": "turn_context", "timestamp": iso(t0), "payload": {"model": "gpt-6.1-sol", "cwd": cwd}}) + "\n")
    total = 0
    for k in range(40):
        t = t0 + dt.timedelta(minutes=4 * k)
        last = {"input_tokens": 90_000, "cached_input_tokens": 80_000, "output_tokens": 2_500}
        total += 92_500
        limits = {"primary": {"used_percent": 30 + k, "window_minutes": 300, "resets_at": int((now + dt.timedelta(hours=2, minutes=10)).timestamp())},
                  "secondary": {"used_percent": 41, "window_minutes": 10080, "resets_at": int((now + dt.timedelta(days=3)).timestamp())}}
        f.write(json.dumps({"type": "event_msg", "timestamp": iso(t), "payload": {"type": "token_count",
            "info": {"total_token_usage": {"total_tokens": total}, "last_token_usage": last}, "rate_limits": limits}}) + "\n")
EOF

# Accounts: a stand-in for aisw with made-up accounts, so the accounts list, switching and the automatic
# switch can be shown without touching yours. Work is in use and nears its 5-hour limit (two points more each
# time Parcel asks, every two minutes), so with "Switch automatically" on, Parcel moves to Personal by itself.
AISW="$DEMO/.aisw"
cat > "$AISW" <<'EOF'
#!/bin/sh
exec python3 -I - "$(dirname "$0")/.aisw-state.json" "$@" <<'PY'
import json, sys
path, args = sys.argv[1], sys.argv[2:]
state = json.load(open(path))
if args[:1] == ["status"]:
    out = []
    for t in state:
        active = next(s for s in t["saved"] if s["active"])
        out.append({"tool": t["tool"], "title": t["title"], "logged_in": True, "account": active["account"], "profile": active["profile"],
                    "usage": active["usage"], "saved": [{k: s[k] for k in ("profile", "account", "active")} for s in t["saved"]]})
        if active["profile"] == "work": active["usage"]["five_hour_percent"] = min(99, active["usage"]["five_hour_percent"] + 2)
    json.dump(state, open(path, "w"))
    print(json.dumps(out))
elif len(args) == 2:
    for t in state:
        if t["tool"] == args[0]:
            if not any(s["profile"] == args[1] for s in t["saved"]): sys.exit("no such profile")
            for s in t["saved"]: s["active"] = s["profile"] == args[1]
    json.dump(state, open(path, "w"))
PY
EOF
chmod +x "$AISW"
python3 -I - "$DEMO" "$DATA" <<'EOF'
import json, sys, os, time, datetime as dt
demo, data = sys.argv[1], sys.argv[2]
resets = (dt.datetime.now(dt.timezone.utc) + dt.timedelta(hours=1, minutes=40)).strftime("%Y-%m-%dT%H:%M:%S+00:00")
acc = lambda profile, account, active, five, week: {"profile": profile, "account": account, "active": active,
                                                    "usage": {"five_hour_percent": five, "five_hour_resets_at": resets, "week_percent": week}}
state = [
  {"tool": "claude", "title": "Claude Code", "saved": [acc("work", "dev@acme.example", True, 86, 52), acc("personal", "me@example.com", False, 8, 21)]},
  {"tool": "codex", "title": "Codex", "saved": [acc("team", "team@acme.example", True, 64, 41), acc("solo", "me@example.com", False, 12, 30)]},
]
json.dump(state, open(os.path.join(demo, ".aisw-state.json"), "w"))
# The other accounts' limits as Parcel last saw them, and the automatic switch on.
path = os.path.join(data, "state.json")
s = json.load(open(path))
now = int(time.time())
s["account_limits"] = {f"{t['tool']}|{a['account']}": [a["usage"], now] for t in state for a in t["saved"] if not a["active"]}
s.setdefault("settings", {})["auto_switch_accounts"] = True
json.dump(s, open(path, "w"), indent=2, ensure_ascii=False)
EOF

# The bundle is refreshed when the release build is newer than it (or missing), so the demo always runs the latest code.
HERE="$(cd "$(dirname "$0")" && pwd)"
BIN="$HERE/../target/release/parcel"
PATH="$HOME/.cargo/bin:$PATH"; export PATH
if [ -f "$BIN" ] && { [ ! -f "$APP/Contents/MacOS/Parcel" ] || [ "$BIN" -nt "$APP/Contents/MacOS/Parcel" ]; }; then
  echo "Bundling the latest build into ${APP}"
  if ! "$HERE/bundle-macos.sh" "$(dirname "$APP")" >/dev/null; then echo "Bundling failed; not starting the demo on an old build." >&2; exit 1; fi
fi
[ -f "$APP/Contents/MacOS/Parcel" ] || { echo "No Parcel.app at $APP. Run scripts/bundle-macos.sh first." >&2; exit 1; }
echo "Parcel.app built $(date -r "$APP/Contents/MacOS/Parcel" "+%H:%M")"

# A second Parcel next to yours, on the demo data.
PARCEL_DATA_DIR="$DATA" CLAUDE_CONFIG_DIR="$LOGS/claude" CODEX_HOME="$LOGS/codex" PARCEL_AISW="$AISW" \
  "$APP/Contents/MacOS/Parcel" >/dev/null 2>&1 &
echo "Parcel demo running on $DEMO"
