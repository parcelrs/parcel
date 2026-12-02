//! parcel-relay: one small server that pairs a Mac running Parcel with its phone app. Each pairing is a
//! room named by the hash of the shared secret; the Mac holds one socket, phones any number. Binary
//! frames are forwarded as they are (they're encrypted end to end). Text frames are the relay's own
//! business: phones learn when the Mac comes and goes, the Mac learns when a phone joins, phones hand over
//! their push token, and the Mac asks for a push ("agents are waiting") that the relay sends through APNs
//! with nothing but a count in it. Nothing else is served; a browser gets 404. Put TLS in front; listens on
//! `PARCEL_RELAY_ADDR`, default 127.0.0.1:8787.
//!
//! Push needs `APNS_KEY_P8` (path to the .p8 auth key), `APNS_KEY_ID`, `APNS_TEAM_ID` and `APNS_TOPIC`
//! (the app's bundle id); without them alerts are dropped.
use axum::{Router, extract::{Query, State, ws::{Message, WebSocket, WebSocketUpgrade}}, response::IntoResponse, routing::get};
use futures::{SinkExt, StreamExt};
use std::{collections::HashMap, sync::{Arc, Mutex}};
use tokio::sync::mpsc;

type Tx = mpsc::UnboundedSender<Message>;

#[derive(Default)]
struct Room { mac: Option<(u64, Tx)>, phones: HashMap<u64, Tx>, tokens: HashMap<String, bool> }

#[derive(Default)]
struct Rooms { map: Mutex<HashMap<String, Room>>, next: std::sync::atomic::AtomicU64 }

#[derive(serde::Deserialize)]
struct Join { room: String, role: String }

#[tokio::main]
async fn main() {
    let rooms = Arc::new(Rooms::default());
    let app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/ws", get(ws))
        .with_state(rooms);
    let addr = std::env::var("PARCEL_RELAY_ADDR").unwrap_or_else(|_| "127.0.0.1:8787".into());
    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind");
    eprintln!("parcel-relay listening on {addr}; push {}", if apns::configured() { "on" } else { "off (no APNS_* set)" });
    axum::serve(listener, app).await.expect("serve");
}

async fn ws(ws: WebSocketUpgrade, Query(join): Query<Join>, State(rooms): State<Arc<Rooms>>) -> impl IntoResponse {
    let ok = join.room.len() == 32 && join.room.bytes().all(|b| b.is_ascii_hexdigit()) && (join.role == "mac" || join.role == "phone");
    if !ok { return axum::http::StatusCode::BAD_REQUEST.into_response(); }
    ws.on_upgrade(move |socket| session(socket, join, rooms)).into_response()
}

fn text(s: String) -> Message { Message::Text(s.into()) }

async fn session(socket: WebSocket, join: Join, rooms: Arc<Rooms>) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
    let id = rooms.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let is_mac = join.role == "mac";
    {
        let mut map = rooms.map.lock().unwrap();
        let room = map.entry(join.room.clone()).or_default();
        if is_mac {
            room.mac = Some((id, tx.clone()));
            for p in room.phones.values() { let _ = p.send(text("{\"t\":\"mac\",\"online\":true}".into())); }
            if !room.phones.is_empty() { let _ = tx.send(text("{\"t\":\"phone\",\"joined\":true}".into())); }
        } else {
            room.phones.insert(id, tx.clone());
            let _ = tx.send(text(format!("{{\"t\":\"mac\",\"online\":{}}}", room.mac.is_some())));
            if let Some((_, m)) = &room.mac { let _ = m.send(text("{\"t\":\"phone\",\"joined\":true}".into())); }
        }
    }
    let writer = tokio::spawn(async move { while let Some(m) = rx.recv().await { if sink.send(m).await.is_err() { break; } } });
    while let Some(Ok(msg)) = stream.next().await {
        match msg {
            Message::Binary(b) => {
                let targets: Vec<Tx> = {
                    let map = rooms.map.lock().unwrap();
                    let Some(room) = map.get(&join.room) else { break };
                    if is_mac { room.phones.values().cloned().collect() } else { room.mac.iter().map(|(_, t)| t.clone()).collect() }
                };
                for t in targets { let _ = t.send(Message::Binary(b.clone())); }
            }
            Message::Text(t) => {
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) else { continue };
                match (is_mac, v["t"].as_str()) {
                    // A phone's push token, kept for the room (and whether it is a sandbox build).
                    (false, Some("token")) => {
                        if let Some(tok) = v["token"].as_str().filter(|t| t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())) {
                            let mut map = rooms.map.lock().unwrap();
                            if let Some(room) = map.get_mut(&join.room) { room.tokens.insert(tok.to_string(), v["sandbox"].as_bool().unwrap_or(false)); }
                        }
                    }
                    // The Mac says agents are waiting: a push with the count, to every token of the room.
                    (true, Some("push")) => {
                        let waiting = v["waiting"].as_u64().unwrap_or(1);
                        // What the agent asks, sealed with the pairing key: passed through untouched for the phone's
                        // notification extension to open. Neither the relay nor Apple can read it.
                        let enc = v["enc"].as_str().filter(|e| !e.is_empty() && e.len() <= 3000 && e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).map(str::to_string);
                        let tokens: Vec<(String, bool)> = { let map = rooms.map.lock().unwrap(); map.get(&join.room).map(|r| r.tokens.iter().map(|(t, s)| (t.clone(), *s)).collect()).unwrap_or_default() };
                        let rooms = rooms.clone(); let room_key = join.room.clone();
                        tokio::spawn(async move {
                            for (tok, sandbox) in tokens {
                                if let Err(e) = apns::push(&tok, sandbox, waiting, enc.as_deref()).await {
                                    eprintln!("push failed: {e}");
                                    if e.contains("BadDeviceToken") || e.contains("Unregistered") { if let Some(r) = rooms.map.lock().unwrap().get_mut(&room_key) { r.tokens.remove(&tok); } }
                                }
                            }
                        });
                    }
                    _ => {}
                }
            }
            Message::Ping(p) => { let _ = tx.send(Message::Pong(p)); }
            Message::Close(_) => break,
            _ => {}
        }
    }
    {
        let mut map = rooms.map.lock().unwrap();
        if let Some(room) = map.get_mut(&join.room) {
            if is_mac {
                if room.mac.as_ref().is_some_and(|(mid, _)| *mid == id) { room.mac = None; for p in room.phones.values() { let _ = p.send(text("{\"t\":\"mac\",\"online\":false}".into())); } }
            } else { room.phones.remove(&id); }
            // Tokens stay while the Mac is around, so a push reaches a phone that closed the app.
            if room.mac.is_none() && room.phones.is_empty() { map.remove(&join.room); }
        }
    }
    writer.abort();
}

/// Apple Push Notification service over HTTP/2 with a token (JWT, ES256) from the .p8 key.
mod apns {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    struct Cfg { key: jsonwebtoken::EncodingKey, key_id: String, team: String, topic: String }
    fn cfg() -> Option<&'static Cfg> {
        static C: OnceLock<Option<Cfg>> = OnceLock::new();
        C.get_or_init(|| {
            let pem = std::fs::read(std::env::var("APNS_KEY_P8").ok()?).ok()?;
            Some(Cfg { key: jsonwebtoken::EncodingKey::from_ec_pem(&pem).ok()?, key_id: std::env::var("APNS_KEY_ID").ok()?, team: std::env::var("APNS_TEAM_ID").ok()?, topic: std::env::var("APNS_TOPIC").ok()? })
        }).as_ref()
    }
    pub fn configured() -> bool { cfg().is_some() }

    /// The provider token, remade every 50 minutes (Apple accepts one for an hour).
    fn jwt(c: &Cfg) -> Result<String, String> {
        static CACHE: Mutex<Option<(u64, String)>> = Mutex::new(None);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs();
        if let Some((at, t)) = CACHE.lock().unwrap().as_ref() { if now - at < 50 * 60 { return Ok(t.clone()); } }
        #[derive(serde::Serialize)] struct Claims { iss: String, iat: u64 }
        let mut h = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::ES256);
        h.kid = Some(c.key_id.clone());
        let t = jsonwebtoken::encode(&h, &Claims { iss: c.team.clone(), iat: now }, &c.key).map_err(|e| e.to_string())?;
        *CACHE.lock().unwrap() = Some((now, t.clone()));
        Ok(t)
    }

    pub async fn push(token: &str, sandbox: bool, waiting: u64, enc: Option<&str>) -> Result<(), String> {
        let Some(c) = cfg() else { return Ok(()) };
        let host = if sandbox { "https://api.sandbox.push.apple.com" } else { "https://api.push.apple.com" };
        let mut body = serde_json::json!({ "aps": { "alert": { "title": "Parcel", "body": if waiting == 1 { "An agent is waiting for you".to_string() } else { format!("{waiting} agents are waiting for you") } }, "sound": "default", "badge": waiting, "thread-id": "waiting" } });
        // The sealed text (an APNs payload is at most 4 KB; the Mac keeps it well under, the relay caps it at 3000).
        if let Some(enc) = enc {
            body["aps"]["mutable-content"] = serde_json::json!(1);
            body["enc"] = serde_json::json!(enc);
        }
        let client = reqwest::Client::builder().http2_prior_knowledge().timeout(Duration::from_secs(15)).build().map_err(|e| e.to_string())?;
        let r = client.post(format!("{host}/3/device/{token}")).bearer_auth(jwt(c)?).header("apns-topic", &c.topic).header("apns-push-type", "alert").header("apns-priority", "10").json(&body).send().await.map_err(|e| e.to_string())?;
        if r.status().is_success() { Ok(()) } else { Err(format!("{} {}", r.status(), r.text().await.unwrap_or_default())) }
    }
}
