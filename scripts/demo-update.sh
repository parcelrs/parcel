#!/bin/sh
# Builds a local demo update (a DMG of the installed app + a manifest announcing version 0.2.0 with release notes)
# and points Parcel at it. Remove with: scripts/demo-update.sh --off
set -eu
DATA="$HOME/Library/Application Support/Parcel"
STATE="$DATA/state.json"
DEMO="$DATA/demo-update"
APP="${APP:-$HOME/Applications/Parcel.app}"
pkill -f 'Parcel.app/Contents/MacOS' 2>/dev/null || true
sleep 1
if [ "${1:-}" = "--off" ]; then
  python3 -I -c "import json,sys;p=sys.argv[1];d=json.load(open(p));d.setdefault('settings',{})['update_url']='';json.dump(d,open(p,'w'),indent=2)" "$STATE"
  rm -rf "$DEMO"; echo "Demo update removed."; exit 0
fi
rm -rf "$DEMO"; mkdir -p "$DEMO/src"
ditto "$APP" "$DEMO/src/Parcel.app"
hdiutil create -quiet -volname Parcel -srcfolder "$DEMO/src" -ov -format UDZO "$DEMO/Parcel-0.2.0.dmg"
rm -rf "$DEMO/src"
SHA=$(shasum -a 256 "$DEMO/Parcel-0.2.0.dmg" | cut -d' ' -f1)
ARCH=$( [ "$(uname -m)" = arm64 ] && echo aarch64-apple-darwin || echo x86_64-apple-darwin )
cat > "$DEMO/latest.json" <<JSON
{ "stable": { "version": "0.2.0", "date": "$(date '+%b %-d')",
  "changes": [
    { "kind": "new", "icon": "search", "title": "Search a server's files in seconds.", "detail": "Press Enter in Find to search below the current folder on the server, with fd or find on Linux and macOS hosts and PowerShell on Windows." },
    { "kind": "new", "icon": "terminal", "title": "Open an SSH terminal in any remote folder.", "detail": "Saved passwords are passed to ssh, so it connects without asking." },
    { "kind": "new", "icon": "cloud", "title": "Deploy targets for Cloudflare, Vercel, Netlify and more.", "detail": "Ship changes from the bottom bar to a connection or a deploy target." },
    { "kind": "fixed", "icon": "bug", "title": "Files now always match the project of the open connection." },
    { "kind": "fixed", "icon": "bug", "title": "Menus no longer close the moment they open." },
    { "kind": "faster", "icon": "zap", "title": "Popovers drop in smoothly and open instantly." },
    { "kind": "improved", "icon": "palette", "title": "Editor colors follow GitHub Light and Dark.", "detail": "Matches the terminal's colors." },
    { "kind": "improved", "icon": "settings", "title": "Settings show a live preview of each change." }
  ],
  "artifacts": { "$ARCH": { "url": "file://$DEMO/Parcel-0.2.0.dmg", "sha256": "$SHA" } } } }
JSON
python3 -I -c "import json,sys;p=sys.argv[1];d=json.load(open(p));s=d.setdefault('settings',{});s['update_url']='file://'+sys.argv[2];s['auto_update']=True;d['update_ping_day']=0;json.dump(d,open(p,'w'),indent=2)" "$STATE" "$DEMO/latest.json"
echo "Demo update ready: $DEMO/latest.json"
open -a "$APP"
