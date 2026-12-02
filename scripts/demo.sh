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

# A stand-in for a CLI agent, for the deck behind the center card: sets the terminal title like Claude
# Code ("✳ Title"), reports its state to Parcel through the same local hook agents use (busy, a tool,
# waiting for approval, idle), prints a believable transcript and never exits.
#   .demo-agent.sh <busy|ask|idle> <title> <project>
file "$DEMO/.demo-agent.sh" <<'EOF'
#!/bin/sh
mode=$1; title=$2; project=$3
port=${PARCEL_HOOK_PORT:-}
[ -n "$port" ] || port=$(cat "${PARCEL_RUNTIME_ROOT:-$HOME/.parcel}/hook-port" 2>/dev/null || true)
hook() { # hook <event> [tool]
  [ -n "$port" ] || return 0
  curl -fsS -m 1 -X POST "http://127.0.0.1:$port/hook" -H 'Content-Type: application/json' \
    --data-binary "{\"event\":\"$1\",\"terminalId\":\"${PARCEL_TERMINAL_ID:-}\",\"agent\":\"claude\",\"toolName\":\"${2:-}\",\"command\":\"${title#* }\"}" >/dev/null 2>&1 || true
}
say() { printf '%s\n' "$1"; sleep "${2:-0.8}"; }
tool() { hook PreToolUse "$1"; printf '\n\033[32m⏺\033[0m \033[1m%s\033[0m(%s)\n' "$1" "$2"; sleep 0.6; printf '  ⎿  %s\n' "$3"; sleep "${4:-1.2}"; hook PostToolUse; }
printf '\033]0;%s\007' "$title"
sleep 1
hook agent_start
printf '\033[2m╭─ Claude Code ─ %s\033[0m\n\n' "$project"
printf '\033[1m> %s\033[0m\n' "${title#* }"
hook UserPromptSubmit
sleep 1
case $project in
  acme-store) # Apple Pay checkout: works through the checkout page, lints, edits again, keeps going.
    say "⏺ I'll add an Apple Pay button to checkout using the Payment Request API, with the card form as fallback." 1.4
    tool Read "apps/web/app/checkout/page.tsx" "Read 2 lines" 1.1
    tool Glob "apps/web/components/**/*.tsx" "Found 1 file" 0.9
    tool Write "apps/web/components/apple-pay-button.tsx" "Wrote 41 lines: new PaymentRequest({ supportedMethods: 'https://apple.com/apple-pay' … })" 1.6
    tool Edit "apps/web/app/checkout/page.tsx" "Added 7 lines: <ApplePayButton total={cart.total} /> above the card form" 1.3
    tool Bash "pnpm lint" "apps/web/components/apple-pay-button.tsx  12:9  error  'session' is assigned a value but never used" 2.2
    say "⏺ One lint error: the merchant session isn't passed to complete(). Fixing it." 1.1
    tool Edit "apps/web/components/apple-pay-button.tsx" "Updated 3 lines: await event.complete(session)" 1.2
    tool Bash "pnpm lint" "✔ No ESLint warnings or errors" 2
    i=0
    while :; do
      i=$((i + 1))
      case $((i % 4)) in
        1) tool Bash "pnpm --filter @acme/web build" "✓ Compiled /checkout in 3.8 s (212 kB first load)" 7 ;;
        2) tool Read "apps/web/app/checkout/actions.ts" "Read 64 lines" 5 ;;
        3) tool Edit "apps/web/app/checkout/actions.ts" "Added 11 lines: validate merchant with /api/apple-pay/session" 6 ;;
        0) tool Grep "canMakePayment" "Found 2 matches in apple-pay-button.tsx" 5 ;;
      esac
    done ;;
  studio-site) # Portfolio grid: reads the site, proposes a grid, then waits for approval on layout.css.
    say "⏺ I'll look at how the portfolio is laid out now before changing anything." 1.6
    tool Read "portfolio.php" "Read 5 lines" 1.4
    tool Read "assets/css/layout.css" "Read 2 lines" 1.3
    tool Read "assets/css/site.css" "Read 2 lines" 1.2
    say "⏺ The portfolio wraps fixed 300 px figures with flexbox, so rows end ragged. Proposal:" 0.5
    say "    .portfolio { display: grid; grid-template-columns: repeat(auto-fill, minmax(260px, 1fr)); gap: 24px; }" 0.3
    say "    .portfolio img { aspect-ratio: 4 / 3; object-fit: cover; }" 1.2
    hook PreToolUse Edit
    printf '\n\033[32m⏺\033[0m \033[1mEdit\033[0m(assets/css/layout.css)\n'
    printf '\n  Edit file assets/css/layout.css\n'
    printf '  \033[31m- .portfolio { display: flex; flex-wrap: wrap; gap: 16px; }\033[0m\n'
    printf '  \033[32m+ .portfolio { display: grid; grid-template-columns: repeat(auto-fill, minmax(260px, 1fr)); gap: 24px; }\033[0m\n'
    printf '  \033[32m+ .portfolio img { aspect-ratio: 4 / 3; object-fit: cover; }\033[0m\n\n'
    printf '  Do you want to make this edit to layout.css?\n'
    printf '  \033[36m❯ 1. Yes\033[0m\n'
    printf '    2. Yes, allow all edits during this session\n'
    printf '    3. No, and tell Claude what to do differently\n'
    hook PermissionRequest ;;
  *) # ledger-cli, CSV import: reads, writes a parser, tests pass, then the turn ends.
    say "⏺ I'll add a CSV statement parser and hook it up to \`ledger import\`." 0.9
    tool Read "src/main.rs" "Read 1 line" 0.8
    tool Read "Cargo.toml" "Read 4 lines" 0.7
    tool Write "src/csv_import.rs" "Wrote 58 lines: parse_statement() reads date, payee, amount; handles quoted commas" 1.4
    tool Edit "src/main.rs" "Added 12 lines: mod csv_import; \`ledger import <file.csv>\`" 1
    tool Bash "cargo test" "running 3 tests … test result: ok. 3 passed; 0 failed; finished in 0.02s" 2.4
    say "" 0.2
    say "⏺ CSV import works: \`ledger import statement.csv\` turns each row into a transaction." 0.4
    say "  Tests: parses_quoted_payee, parses_negative_amounts, skips_header_row (3 passed)." 0.4
    say "  Next step on the goal: skip rows that were already imported." 0.4
    printf '\n\033[2m> \033[0m'
    hook Stop ;;
esac
while :; do sleep 3600; done
EOF

# The tabs Parcel opens with (rewritten on every launch, so the deck shows up each time): the acme-store
# page and three agents at work, each in its own project: two in Client work, one in Own products.
python3 -I - "$DEMO" "$DATA" <<'EOF'
import json, sys, os, shlex
demo, data = sys.argv[1], sys.argv[2]
path = os.path.join(data, "state.json")
state = json.load(open(path))
script = os.path.join(demo, ".demo-agent.sh")
def agent(project, mode, title):
    return {"kind": "terminal", "cwd": os.path.join(demo, project), "name": title,
            "command": " ".join(shlex.quote(a) for a in ["sh", script, mode, title, project])}
if any(w.get("id") == "client" for w in state.get("workspaces", [])): state["workspace"] = "local:client"
state["session"] = {
  "tabs": [
    {"kind": "home", "path": os.path.join(demo, "acme-store"), "name": "acme-store"},
    agent("acme-store", "busy", "✳ Apple Pay checkout"),
    agent("studio-site", "ask", "✳ Portfolio grid"),
    agent("ledger-cli", "idle", "✳ CSV import"),
  ],
  "active": 1, "bottom": [], "bottom_open": False,
}
json.dump(state, open(path, "w"), indent=2, ensure_ascii=False)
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
PARCEL_DATA_DIR="$DATA" "$APP/Contents/MacOS/Parcel" >/dev/null 2>&1 &
echo "Parcel demo running on $DEMO"
