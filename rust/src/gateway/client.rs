//! The phone's half of «через станцию»: one SSH login to the station as its administrator — the
//! login and host pin the station's setup left (`remote/hosts.toml`, the app key) — and one exec
//! channel running `sudo -n moonmobile-gateway attach`. Requests from any thread go out on it with
//! an id; a reader task hands each reply to whoever waits for that id.
//!
//! A lost link is rebuilt on the next request, at most once every few seconds; until then the
//! requests answer `station_lost`, which the app shows as "нет связи со станцией".

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;
use russh::client::{self, Handle};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::ChannelMsg;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};

use super::{Frame, CALL, CHART, FILE, FRAME, HELLO, JSON, OPEN, SAME, SNAPSHOT};
use crate::api::{ApiError, ApiResult};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const KEEPALIVE_EVERY: Duration = Duration::from_secs(15);
/// After a failed attempt, the next waits this long: the snapshot asks several times a second.
const RETRY_EVERY: Duration = Duration::from_secs(4);
/// A chart asked for again with the same request within this time is not fetched again.
const FRAME_FRESH: Duration = Duration::from_millis(700);
/// Chart pictures kept, one per chart size and market.
const FRAMES_KEPT: usize = 3;

type Stream = russh::ChannelStream<client::Msg>;

/// Where the station is, as the app names it.
#[derive(Clone, Debug)]
pub struct Station {
    pub host: String,
    pub port: u16,
}

impl Station {
    fn addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// One reply as it came.
struct Reply {
    kind: u8,
    body: Vec<u8>,
}

/// The SSH login and its channel.
struct Link {
    rt: tokio::runtime::Handle,
    handle: Option<Handle<Pin>>,
    writer: Option<tokio::sync::Mutex<WriteHalf<Stream>>>,
    pending: Arc<Mutex<HashMap<u32, SyncSender<Reply>>>>,
    alive: Arc<AtomicBool>,
}

impl Drop for Link {
    fn drop(&mut self) {
        // russh closes a channel by spawning on the runtime: whichever thread lets the link go,
        // it goes inside the runtime.
        let _inside = self.rt.enter();
        drop(self.writer.take());
        drop(self.handle.take());
    }
}

/// A chart picture the phone holds, with the request and reply it came with.
struct Held {
    key: (u64, String, u32, u32),
    request: String,
    reply: String,
    hash: u64,
    at: Instant,
    pixels: Vec<u8>,
}

pub struct Client {
    rt: tokio::runtime::Runtime,
    station: Station,
    link: Mutex<Option<Arc<Link>>>,
    /// Someone is building the link now; the others answer `station_lost` meanwhile.
    connecting: AtomicBool,
    last_try: Mutex<Option<Instant>>,
    /// Why the link is down, for the app.
    lost: Mutex<Option<String>>,
    next: AtomicU32,
    /// What `OPEN` sends: the app's own switches over the cores, sent again after a reconnect.
    open: Vec<u8>,
    held: Mutex<Vec<Held>>,
    /// What the gateway said at `HELLO`.
    hello: Mutex<Value>,
    /// How long the last few snapshot round trips took, in milliseconds: the phone's ping to
    /// the station is the shortest of them.
    rounds: Mutex<VecDeque<u32>>,
}

/// How many snapshot round trips the link's ping is taken over.
const ROUNDS_KEPT: usize = 10;

/// Checks the host key against the pin the station's setup confirmed.
struct Pin {
    pinned: String,
    presented: Arc<Mutex<Option<String>>>,
}

impl client::Handler for Pin {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        let accept = self.pinned == fingerprint;
        *self.presented.lock().unwrap_or_else(|e| e.into_inner()) = Some(fingerprint);
        Ok(accept)
    }
}

fn lost(text: impl Into<String>) -> ApiError {
    ApiError::new("station_lost", text)
}

impl Client {
    /// Log in to the station and greet its gateway. `open` is the app's `OPEN` (its switches over
    /// the cores). Blocks for the login: off the UI thread.
    pub fn connect(station: Station, open: Value) -> ApiResult<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| ApiError::new("internal", format!("runtime: {e}")))?;
        let client = Self {
            rt,
            station,
            link: Mutex::new(None),
            connecting: AtomicBool::new(false),
            last_try: Mutex::new(None),
            lost: Mutex::new(None),
            next: AtomicU32::new(1),
            open: open.to_string().into_bytes(),
            held: Mutex::new(Vec::new()),
            hello: Mutex::new(Value::Null),
            rounds: Mutex::new(VecDeque::with_capacity(ROUNDS_KEPT)),
        };
        // The first login says plainly what is wrong; later ones only that the link is down.
        let link = client.dial()?;
        *client.link.lock().unwrap_or_else(|e| e.into_inner()) = Some(link);
        Ok(client)
    }

    /// What the gateway said when the link came up: its version, state and cores.
    pub fn hello(&self) -> Value {
        self.hello.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Why the link is down, or `None` while it is up.
    pub fn lost_reason(&self) -> Option<String> {
        self.lost.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Log in, check the gateway is there, attach to it, greet it and send `OPEN`.
    fn dial(&self) -> ApiResult<Arc<Link>> {
        let hosts = moon_remote::hosts::Hosts::load(&moon_remote::hosts::Hosts::path())
            .map_err(|e| ApiError::new("station_setup", format!("{e:#}")))?;
        let host = hosts.get(&self.station.addr()).ok_or_else(|| {
            ApiError::new("station_setup", "Эта станция не настроена с этого телефона.")
        })?;
        let admin = host
            .admin
            .clone()
            .ok_or_else(|| ApiError::new("station_setup", "Установка станции не была завершена."))?;
        let pinned = host.fingerprint.clone();
        let key = moon_remote::app_key::load_or_create()
            .map_err(|e| ApiError::new("station_key", format!("{e:#}")))?;
        let station = self.station.clone();

        let presented = Arc::new(Mutex::new(None));
        let pin = Pin { pinned: pinned.clone(), presented: presented.clone() };
        let (link, reader) = self.rt.block_on(async move {
            let config = Arc::new(client::Config {
                keepalive_interval: Some(KEEPALIVE_EVERY),
                keepalive_max: 4,
                nodelay: true,
                ..Default::default()
            });
            let connected =
                tokio::time::timeout(CONNECT_TIMEOUT, client::connect(config, (station.host.clone(), station.port), pin))
                    .await;
            let mut handle = match connected {
                Ok(Ok(handle)) => handle,
                Ok(Err(e)) => {
                    let seen = presented.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    return Err(match seen {
                        Some(seen) if seen != pinned => ApiError::new(
                            "station_host_key",
                            format!("Ключ сервера изменился: ожидался {pinned}, сервер показал {seen}."),
                        ),
                        _ => lost(format!("Станция {} недоступна: {e}", station.addr())),
                    });
                }
                Err(_) => return Err(lost(format!("Станция {} не ответила за 20 с.", station.addr()))),
            };
            let hash = if key.algorithm().is_rsa() {
                Some(handle.best_supported_rsa_hash().await.ok().flatten().flatten().unwrap_or(HashAlg::Sha256))
            } else {
                None
            };
            let auth = handle
                .authenticate_publickey(admin.as_str(), PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(|e| lost(format!("Вход на станцию: {e}")))?;
            if !auth.success() {
                return Err(ApiError::new(
                    "station_refused",
                    format!("Станция не пустила администратора {admin} с ключом этого телефона."),
                ));
            }

            // Whether the gateway is there and running, before attaching to it.
            let check = format!(
                "B={}; if [ ! -x \"$B\" ]; then echo missing; elif systemctl is-active --quiet {}; then echo active; else echo inactive; fi",
                super::BINARY,
                super::UNIT
            );
            let state = run(&handle, &check).await.map_err(|e| lost(format!("Проверка шлюза: {e:#}")))?;
            match state.trim() {
                "active" => {}
                "missing" => {
                    return Err(ApiError::new("no_gateway", "На станции не установлен шлюз MoonMobile."))
                }
                _ => return Err(ApiError::new("gateway_down", "Шлюз MoonMobile на станции не запущен.")),
            }

            let channel = handle.channel_open_session().await.map_err(|e| lost(format!("Канал к шлюзу: {e}")))?;
            channel
                .exec(true, format!("sudo -n {} attach", super::BINARY))
                .await
                .map_err(|e| lost(format!("Запуск шлюза: {e}")))?;
            let (reader, writer) = tokio::io::split(channel.into_stream());
            let link = Arc::new(Link {
                rt: tokio::runtime::Handle::current(),
                handle: Some(handle),
                writer: Some(tokio::sync::Mutex::new(writer)),
                pending: Arc::new(Mutex::new(HashMap::new())),
                alive: Arc::new(AtomicBool::new(true)),
            });
            Ok((link, reader))
        })?;
        self.rt.spawn(read_replies(reader, link.pending.clone(), link.alive.clone()));

        let hello = self.ask_on(&link, HELLO, json!({ "proto": super::PROTOCOL }).to_string().as_bytes(), Duration::from_secs(15))?;
        let hello = reply_json(hello)?;
        let value: Value = serde_json::from_str(&hello).unwrap_or(Value::Null);
        if value["proto"].as_u64() != Some(u64::from(super::PROTOCOL)) {
            return Err(ApiError::new("gateway_old", "Шлюз на станции другой версии: обновите его."));
        }
        match value["state"].as_str() {
            Some("ready") => {}
            Some("no_cores") => {
                return Err(ApiError::new(
                    "no_cores",
                    "На станции нет ядер. Отправьте их на станцию с телефона (подключение напрямую) или из MoonTerminal.",
                ))
            }
            _ => {
                return Err(ApiError::new(
                    "gateway_failed",
                    format!("Шлюз на станции не запустил ядра: {}", value["note"].as_str().unwrap_or("")),
                ))
            }
        }
        *self.hello.lock().unwrap_or_else(|e| e.into_inner()) = value;
        reply_json(self.ask_on(&link, OPEN, &self.open, Duration::from_secs(15))?)?;
        *self.lost.lock().unwrap_or_else(|e| e.into_inner()) = None;
        log::info!("station {}: gateway attached", self.station.addr());
        Ok(link)
    }

    /// The live link, rebuilding a lost one when it is time to try again.
    fn link(&self) -> ApiResult<Arc<Link>> {
        if let Some(link) = self.link.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            if link.alive.load(Ordering::Acquire) {
                return Ok(link.clone());
            }
        }
        let down = || lost(self.lost_reason().unwrap_or_else(|| "Нет связи со станцией.".into()));
        {
            let mut last = self.last_try.lock().unwrap_or_else(|e| e.into_inner());
            if last.is_some_and(|t| t.elapsed() < RETRY_EVERY) {
                return Err(down());
            }
            *last = Some(Instant::now());
        }
        if self.connecting.swap(true, Ordering::AcqRel) {
            return Err(down());
        }
        let dialed = self.dial();
        self.connecting.store(false, Ordering::Release);
        match dialed {
            Ok(link) => {
                *self.link.lock().unwrap_or_else(|e| e.into_inner()) = Some(link.clone());
                // Pictures held from before refer to frames the new link never sent.
                self.held.lock().unwrap_or_else(|e| e.into_inner()).clear();
                Ok(link)
            }
            Err(e) => {
                log::warn!("station link: {e}");
                *self.lost.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.message.clone());
                Err(lost(e.message))
            }
        }
    }

    fn ask_on(&self, link: &Link, kind: u8, body: &[u8], wait: Duration) -> ApiResult<Reply> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = sync_channel(1);
        link.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);
        let bytes = super::frame(id, kind, body);
        let sent = self.rt.block_on(async {
            let Some(writer) = link.writer.as_ref() else {
                return Err(std::io::Error::other("the link is closed"));
            };
            let mut writer = writer.lock().await;
            writer.write_all(&bytes).await?;
            writer.flush().await
        });
        if let Err(e) = sent {
            link.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            link.alive.store(false, Ordering::Release);
            *self.lost.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("Связь со станцией прервалась: {e}"));
            return Err(lost("Связь со станцией прервалась."));
        }
        match rx.recv_timeout(wait) {
            Ok(reply) => Ok(reply),
            Err(RecvTimeoutError::Timeout) => {
                link.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                // A link that does not answer is as good as gone: the next request builds a new one.
                link.alive.store(false, Ordering::Release);
                *self.lost.lock().unwrap_or_else(|e| e.into_inner()) = Some("Станция не отвечает.".into());
                Err(lost("Станция не отвечает."))
            }
            Err(RecvTimeoutError::Disconnected) => Err(lost("Связь со станцией прервалась.")),
        }
    }

    fn ask(&self, kind: u8, body: &[u8], wait: Duration) -> ApiResult<Reply> {
        let link = self.link()?;
        self.ask_on(&link, kind, body, wait)
    }

    /// The gateway's latest snapshot, as the local engine's `snapshot` would give it.
    pub fn snapshot(&self, since: i64) -> String {
        let asked = Instant::now();
        let reply = self.ask(SNAPSHOT, &since.to_be_bytes(), Duration::from_secs(10)).and_then(reply_json);
        match reply {
            Ok(text) => {
                let took = u32::try_from(asked.elapsed().as_millis()).unwrap_or(u32::MAX);
                with_link_ms(text, self.link_ms(took))
            }
            Err(e) => e.to_json().to_string(),
        }
    }

    /// Note one snapshot round trip and return the phone's ping to the station: the shortest of
    /// the last few. A round trip that carried a changed snapshot also carried its building and
    /// its bytes; one that carried "nothing changed" is the road alone, and it is the shortest.
    fn link_ms(&self, took: u32) -> u32 {
        let mut rounds = self.rounds.lock().unwrap_or_else(|e| e.into_inner());
        if rounds.len() == ROUNDS_KEPT {
            rounds.pop_front();
        }
        rounds.push_back(took);
        rounds.iter().copied().min().unwrap_or(took)
    }

    /// One call, as the local engine's `call` would answer it. The report export comes back as
    /// its file and is written where the app asked.
    pub fn call(&self, request: &str, path: Option<&str>) -> String {
        let wait = if path.is_some() { Duration::from_secs(180) } else { Duration::from_secs(45) };
        let reply = match self.ask(CALL, request.as_bytes(), wait) {
            Ok(reply) => reply,
            Err(e) => return e.to_json().to_string(),
        };
        if reply.kind == FILE {
            let Ok((json, file)) = super::split_json(&reply.body) else {
                return ApiError::new("internal", "bad file reply").to_json().to_string();
            };
            if let Some(path) = path {
                if let Err(e) = std::fs::write(path, file) {
                    return ApiError::new("io", format!("{path}: {e}")).to_json().to_string();
                }
            }
            return json.to_owned();
        }
        render_text(reply_json(reply))
    }

    /// One chart frame into `pixels`, drawn on the station. The same request within a moment is
    /// served from the picture held; an unchanged picture is not sent again.
    pub fn chart(&self, request: &str, pixels: &mut [u8]) -> String {
        let mut value: Value = match serde_json::from_str(request) {
            Ok(value) => value,
            Err(e) => return ApiError::new("bad_request", e.to_string()).to_json().to_string(),
        };
        let width = value["width"].as_u64().unwrap_or(0) as u32;
        let height = value["height"].as_u64().unwrap_or(0) as u32;
        let size = width as usize * height as usize * 4;
        if size == 0 || pixels.len() < size {
            return ApiError::new("bad_request", "the buffer does not fit the size").to_json().to_string();
        }
        let key = (value["core"].as_u64().unwrap_or(0), value["market"].as_str().unwrap_or("").to_owned(), width, height);
        let have = {
            let held = self.held.lock().unwrap_or_else(|e| e.into_inner());
            match held.iter().find(|h| h.key == key) {
                Some(h) if h.request == request && h.at.elapsed() < FRAME_FRESH => {
                    pixels[..size].copy_from_slice(&h.pixels);
                    return h.reply.clone();
                }
                Some(h) => Some(h.hash),
                None => None,
            }
        };
        if let Some(hash) = have {
            value["_have"] = json!(hash);
        }
        let reply = match self.ask(CHART, value.to_string().as_bytes(), Duration::from_secs(15)) {
            Ok(reply) => reply,
            Err(e) => return e.to_json().to_string(),
        };
        let (json, hash) = match reply.kind {
            FRAME => {
                let Ok((json, data)) = super::split_json(&reply.body) else {
                    return ApiError::new("internal", "bad frame").to_json().to_string();
                };
                if let Err(e) = super::decode_pixels(data, width as usize, height as usize, &mut pixels[..size]) {
                    return ApiError::new("internal", format!("frame: {e}")).to_json().to_string();
                }
                (json.to_owned(), None)
            }
            SAME => {
                let held = self.held.lock().unwrap_or_else(|e| e.into_inner());
                match held.iter().find(|h| h.key == key) {
                    Some(h) => pixels[..size].copy_from_slice(&h.pixels),
                    None => return ApiError::new("internal", "no picture held").to_json().to_string(),
                }
                (String::from_utf8_lossy(&reply.body).into_owned(), have)
            }
            _ => return render_text(reply_json(reply)),
        };
        let parsed: Value = serde_json::from_str(&json).unwrap_or(Value::Null);
        let hash = parsed["_hash"].as_u64().or(hash).unwrap_or(0);
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        held.retain(|h| h.key != key);
        if held.len() >= FRAMES_KEPT {
            held.remove(0);
        }
        held.push(Held { key, request: request.to_owned(), reply: json.clone(), hash, at: Instant::now(), pixels: pixels[..size].to_vec() });
        json
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Dropping the link closes the channel and the login; the runtime goes with the client.
        let _inside = self.rt.enter();
        let link = self.link.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(link);
    }
}

/// The reader: each reply to whoever waits for its id; at the end, the link is marked gone.
async fn read_replies(mut reader: ReadHalf<Stream>, pending: Arc<Mutex<HashMap<u32, SyncSender<Reply>>>>, alive: Arc<AtomicBool>) {
    loop {
        let mut head = [0u8; 9];
        if reader.read_exact(&mut head).await.is_err() {
            break;
        }
        let Ok((id, kind, len)) = super::parse_head(&head) else { break };
        let mut body = vec![0u8; len];
        if reader.read_exact(&mut body).await.is_err() {
            break;
        }
        let frame = Frame { id, kind, body };
        if let Some(tx) = pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&frame.id) {
            let _ = tx.try_send(Reply { kind: frame.kind, body: frame.body });
        }
    }
    alive.store(false, Ordering::Release);
    // Whoever still waits learns the link is gone.
    pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Run one short command on the login and return what it printed.
async fn run(handle: &Handle<Pin>, command: &str) -> anyhow::Result<String> {
    let mut channel = handle.channel_open_session().await.context("open a channel")?;
    channel.exec(true, command).await.context("exec")?;
    let mut out = Vec::new();
    let finish = async {
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => out.extend_from_slice(&data),
                ChannelMsg::ExitStatus { .. } | ChannelMsg::Eof | ChannelMsg::Close => {}
                _ => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(15), finish).await.context("no answer")?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn reply_json(reply: Reply) -> ApiResult<String> {
    if reply.kind != JSON {
        return Err(ApiError::new("internal", format!("unexpected reply {}", reply.kind)));
    }
    super::json_text(&reply.body).map_err(|e| ApiError::new("internal", format!("reply: {e}")))
}

/// A snapshot reply with the phone's ping to the station in it, as `link_ms`.
///
/// The gateway measures a core's ping from the station, often a millisecond away from it; the
/// app adds this, so the figure on screen is the whole road from the phone to the core. Written
/// into the text as it is: a snapshot is tens of kilobytes, not worth parsing for one number.
fn with_link_ms(text: String, ms: u32) -> String {
    match text.strip_prefix('{') {
        Some(rest) if rest.trim_start().starts_with('"') => format!("{{\"link_ms\":{ms},{rest}"),
        _ => text,
    }
}

fn render_text(result: ApiResult<String>) -> String {
    match result {
        Ok(text) => text,
        Err(e) => e.to_json().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::with_link_ms;

    #[test]
    fn link_ms_goes_into_a_snapshot_reply() {
        let out = with_link_ms(r#"{"ok":true,"changed":false}"#.to_owned(), 142);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["link_ms"], 142);
        assert_eq!(value["ok"], true);
        assert_eq!(value["changed"], false);
        // Nothing to add a field to: left as it came.
        assert_eq!(with_link_ms("{}".to_owned(), 5), "{}");
        assert_eq!(with_link_ms("[]".to_owned(), 5), "[]");
    }
}
