# parcel-relay

**Your server. Your rules. Nobody else in the loop.**

The relay is the one piece of infrastructure behind Parcel's phone companion, and you run it yourself. Parcel has
no cloud, no account and no default relay: the address in Settings › Phone stays empty until you put your own in
it. Nothing the companion does goes through Insya or anyone else, nobody can switch it off or read it, and
if you stop hosting it, nothing else breaks. You manage your projects, your agents and their answers from your phone
on a server you own and can inspect: it is a single small program (`src/main.rs`, about 170 lines).

## What it is

```
  Parcel on your Mac ──(outgoing wss)──►  parcel-relay  ◄──(wss)── Parcel iPhone app
                                         on your server
```

- Parcel on the Mac and the phone app each keep **one WebSocket** to the relay. The Mac only ever connects
  *out*; nothing listens on your Mac.
- Everything that matters is **encrypted end to end** (AES-256-GCM, with the key made when you pair). The relay
  forwards bytes it cannot read.
- It **keeps no state**: no database, no files, no logs of your traffic. Restart it any time; the Mac reconnects by
  itself (it retries with a growing pause, up to 30 seconds).
- It **serves no page**. `/healthz`, `/ws`, and a 404 for everything else.

## What you need

- A server (or any always-on machine) that can be reached from the internet at an address of your own, such as
  `relay.example.com`. A very small one is enough: the relay is a few megabytes and idles at almost nothing.
- A DNS name pointing at it, and TLS in front (the phone and the Mac connect with `wss://`). Caddy makes the
  certificate by itself.
- [Rust](https://rustup.rs) (a recent stable one) to build it, on the server or on any machine of the same kind.

## 1. Build

```sh
git clone https://github.com/parcelrs/parcel.git
cd parcel/relay
cargo build --release --locked
```

The result is one file, `target/release/parcel-relay` (about 5 MB). It has its own `Cargo.lock` and does not
need the rest of the repository.

## 2. Try it on your own machine

```sh
PARCEL_RELAY_ADDR=127.0.0.1:8787 ./target/release/parcel-relay
```

In another terminal:

```sh
curl http://127.0.0.1:8787/healthz     # ok
```

## 3. Put it on your server

Copy the binary over, give it its own user and a service:

```sh
sudo install -m 0755 target/release/parcel-relay /usr/local/bin/parcel-relay
sudo useradd --system --no-create-home --shell /usr/sbin/nologin parcel-relay
```

`/etc/systemd/system/parcel-relay.service`:

```ini
[Unit]
Description=parcel-relay
After=network.target

[Service]
ExecStart=/usr/local/bin/parcel-relay
Environment=PARCEL_RELAY_ADDR=127.0.0.1:8787
# Optional: push notification settings (see below), one KEY=value per line.
EnvironmentFile=-/etc/parcel-relay/env
User=parcel-relay
Restart=always
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true

[Install]
WantedBy=multi-user.target
```

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now parcel-relay
sudo systemctl status parcel-relay          # active (running)
journalctl -u parcel-relay -f               # "parcel-relay listening on 127.0.0.1:8787 ..."
```

The relay listens on `127.0.0.1` only. The proxy below is what the world sees, so open ports 80 and 443 and keep
8787 closed.

### TLS with Caddy (simplest)

`/etc/caddy/Caddyfile`, after pointing `relay.example.com` at the server:

```
relay.example.com {
    reverse_proxy 127.0.0.1:8787
}
```

```sh
sudo systemctl reload caddy
```

Caddy fetches and renews the certificate and passes WebSockets through without further settings.

### TLS with nginx

```nginx
server {
    listen 443 ssl;
    server_name relay.example.com;
    # ssl_certificate / ssl_certificate_key: e.g. from certbot

    location / {
        proxy_pass http://127.0.0.1:8787;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_set_header Host $host;
        proxy_read_timeout 1h;
    }
}
```

The `Upgrade` lines are what let the WebSocket through; without them the connection fails with a 400 or 404.

### Check it from outside

```sh
curl https://relay.example.com/healthz     # ok
```

## 4. Connect Parcel and pair a phone

1. In Parcel: **Settings › Phone › Relay address**, enter `wss://relay.example.com`.
2. Press **Pair a phone**; a QR code appears.
3. In the Parcel iPhone app, **Pair with Parcel** and scan it.

Settings › Phone then reads **Connected to the relay**. If it says *Can't reach the relay*, the message after it is
the reason (see Troubleshooting).

The QR code carries the relay address and the pairing secret. The secret sits after the `#` of the link, which a
client never sends to a server, so the relay does not learn it. **Forget** in the same place cuts every paired
phone off: pair again to get a new key.

## Push notifications (optional)

Without anything below, the phone shows what the agents are doing while it is connected; that is all most setups
need. To also get an alert when an agent starts waiting for you and the app is closed, the relay sends it through
Apple's push service (APNs) with nothing but a count and a sealed text only the phone can open:

```
APNS_KEY_P8=/etc/parcel-relay/AuthKey_XXXXXXXXXX.p8
APNS_KEY_ID=XXXXXXXXXX
APNS_TEAM_ID=YYYYYYYYYY
APNS_TOPIC=com.example.parcel.phone
```

Put them in `/etc/parcel-relay/env`, make the `.p8` readable by the `parcel-relay` user only, and
`sudo systemctl restart parcel-relay`. The log then says `push on`.

Apple ties a push key to **one developer team and the apps of that team**: `APNS_TOPIC` is the phone app's bundle
id and the key must come from the team that owns it. So push works only with a phone app signed by *your* team
(the key comes from developer.apple.com › Keys › + › Apple Push Notifications service). A relay run without these
variables works fully, just without alerts.

## What the relay can and cannot see

| Sees | Does not see |
| --- | --- |
| The connecting IP addresses and when | Prompts, replies, file names, anything inside a frame |
| A room name (the first half of the SHA-256 of the secret, not the secret) | The pairing secret or the key |
| The size and timing of frames | What an alert says (only the count, and only if push is on) |
| Phone push tokens, kept in memory only (never written to disk) | |

A room is a pairing: one Mac and any number of phones. Anyone who learns a room name can connect to it but only
receives encrypted frames they cannot open. The relay has no rate limiting of its own; if yours is exposed to the
whole internet and you want a limit, put it in the proxy.

## Updating

```sh
cd parcel && git pull
cd relay && cargo build --release --locked
sudo install -m 0755 target/release/parcel-relay /usr/local/bin/parcel-relay
sudo systemctl restart parcel-relay
```

Nothing to back up: there is no data. Phones and the Mac reconnect on their own after a restart.

## Troubleshooting

| You see | Look at |
| --- | --- |
| *Can't reach the relay*, timed out | DNS, firewall (443 open?), `curl https://relay.example.com/healthz` from another network |
| *Can't reach the relay*, HTTP 400 or 404 on the WebSocket | The proxy does not pass `Upgrade` (see the nginx block) |
| *Can't reach the relay*, certificate error | The certificate is for another name, or has expired |
| Phone says the Mac is offline | Parcel is not running or has no relay address; `journalctl -u parcel-relay` shows who connects |
| No alerts with the app closed | `push off` in the log (variables missing or the `.p8` unreadable), or the app's team differs from the key's |

## Reference

Environment variables:

| Variable | Default | Meaning |
| --- | --- | --- |
| `PARCEL_RELAY_ADDR` | `127.0.0.1:8787` | Address to listen on |
| `APNS_KEY_P8`, `APNS_KEY_ID`, `APNS_TEAM_ID`, `APNS_TOPIC` | unset | Push; all four or none |

Endpoints:

- `GET /healthz` answers `ok`
- `GET /ws?room=<32 hex>&role=mac|phone` the WebSocket; one Mac per room, any number of phones

MIT licensed, like the rest of Parcel.
