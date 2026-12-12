//! Desktop check of the bridge: opens a configuration exactly as the phone does and prints
//! what the app would draw.
//!
//!   mmcli --data-dir DIR --demo
//!   mmcli --data-dir DIR --password PASS          (DIR holds servers.enc)
//!   mmcli --data-dir DIR --key NAME=KEY [--key NAME=KEY ...]
//!   mmcli --data-dir DIR --station HOST[:PORT] --app-key FILE   (through the station's gateway;
//!         DIR/remote/hosts.toml names the station's pin and administrator)
//!   mmcli --socket PATH --chart CORE:MARKET   (the chart through a gateway on this machine,
//!         reached by its socket: the phone's half of «через станцию» with no SSH between.
//!         `--end-ago SECONDS` holds the window that far in the past)
//!
//! Options: `--scoped` keeps market data for open charts only, `--full` exchange-wide;
//! `--seconds N` runs for N seconds (default 20); `--call JSON` sends one command after
//! connecting; `--json` prints raw snapshots instead of the table; `--chart CORE:MARKET` draws
//! that chart every half second and, with `--png FILE`, leaves the last frame in FILE
//! (`--size WxH`, `--span SECONDS`, `--scale F` shape it; `--scale-pct N` fixes the price
//! range at N percent of the price instead of fitting it).

use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut data_dir = None;
    let mut source: Option<Value> = None;
    let mut keys: Vec<Value> = Vec::new();
    let mut mode = "none";
    let mut chart: Option<(u64, String)> = None;
    let mut png: Option<String> = None;
    let mut size = (1280u32, 590u32);
    let mut span = 300i64;
    let mut scale = 2.0f32;
    let mut scale_pct: Option<f64> = None;
    let mut cursor: Option<[f32; 2]> = None;
    let mut marks = false;
    let mut light = false;
    let mut inset: f32 = 0.0;
    let mut seconds = 20u64;
    let mut calls: Vec<String> = Vec::new();
    let mut raw = false;
    let mut app_key: Option<String> = None;
    let mut socket: Option<String> = None;
    let mut end_ago: Option<i64> = None;
    let mut i = 0;
    while i < args.len() {
        let value = |i: &mut usize| -> String {
            *i += 1;
            args.get(*i).cloned().unwrap_or_else(|| usage("missing value"))
        };
        match args[i].as_str() {
            "--data-dir" => data_dir = Some(value(&mut i)),
            "--demo" => source = Some(json!({ "source": "demo" })),
            "--password" => {
                source = Some(json!({ "source": "servers_enc", "password": value(&mut i) }))
            }
            "--key" => {
                let pair = value(&mut i);
                let (name, key) = pair
                    .split_once('=')
                    .unwrap_or_else(|| usage("--key wants NAME=KEY"));
                keys.push(json!({ "uid": keys.len() as u64 + 1, "name": name, "key": key }));
            }
            "--full" => mode = "full",
            "--scoped" => mode = "scoped",
            "--chart" => {
                let pair = value(&mut i);
                let (core, market) = pair
                    .split_once(':')
                    .unwrap_or_else(|| usage("--chart wants CORE:MARKET"));
                let core = core.parse().unwrap_or_else(|_| usage("--chart wants CORE:MARKET"));
                chart = Some((core, market.to_string()));
            }
            "--png" => png = Some(value(&mut i)),
            "--size" => {
                let text = value(&mut i);
                let parsed = text
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                size = parsed.unwrap_or_else(|| usage("--size wants WxH"));
            }
            "--span" => span = value(&mut i).parse().unwrap_or_else(|_| usage("--span SECONDS")),
            "--scale" => scale = value(&mut i).parse().unwrap_or_else(|_| usage("--scale F")),
            "--cursor" => {
                let text = value(&mut i);
                let parsed = text
                    .split_once(',')
                    .and_then(|(x, y)| Some([x.parse().ok()?, y.parse().ok()?]));
                cursor = Some(parsed.unwrap_or_else(|| usage("--cursor wants X,Y")));
            }
            "--marks" => marks = true,
            "--light" => light = true,
            "--inset" => inset = value(&mut i).parse().unwrap_or_else(|_| usage("--inset PX")),
            "--scale-pct" => {
                scale_pct = Some(value(&mut i).parse().unwrap_or_else(|_| usage("--scale-pct N")))
            }
            "--seconds" => seconds = value(&mut i).parse().unwrap_or_else(|_| usage("--seconds N")),
            "--call" => calls.push(value(&mut i)),
            "--station" => {
                let addr = value(&mut i);
                let (host, port) = addr.rsplit_once(':').unwrap_or((addr.as_str(), "22"));
                let port: u16 = port.parse().unwrap_or_else(|_| usage("--station HOST[:PORT]"));
                source = Some(json!({ "source": "station", "host": host, "port": port, "app_key": "" }));
            }
            "--app-key" => {
                let path = value(&mut i);
                let text = std::fs::read_to_string(&path).unwrap_or_else(|_| usage("--app-key wants a readable file"));
                app_key = Some(text);
            }
            "--json" => raw = true,
            "--socket" => socket = Some(value(&mut i)),
            "--end-ago" => end_ago = Some(value(&mut i).parse().unwrap_or_else(|_| usage("--end-ago SECONDS"))),
            other => usage(&format!("unknown argument {other}")),
        }
        i += 1;
    }
    if !keys.is_empty() {
        source = Some(json!({ "source": "keys", "cores": keys }));
    }
    if let Some(socket) = &socket {
        let (core, market) = chart.clone().unwrap_or_else(|| usage("--socket wants --chart CORE:MARKET"));
        let frame = json!({
            "core": core, "market": market, "width": size.0, "height": size.1,
            "scale": scale, "span_ms": span * 1000, "scale_pct": scale_pct,
            "cursor": cursor, "book_marks": marks, "light": light, "left_inset": inset,
            "mark_line": true, "liquidations": true,
        });
        through_socket(socket, frame, end_ago, size, seconds, png.as_deref());
        return;
    }
    let data_dir = data_dir.unwrap_or_else(|| usage("--data-dir is required"));
    let mut request = source.unwrap_or_else(|| usage("one of --demo, --password, --key is required"));
    request["data_dir"] = json!(std::path::absolute(&data_dir)
        .unwrap_or_else(|_| data_dir.clone().into())
        .to_string_lossy());
    request["market_data"] = json!(mode);
    if let Some(key) = &app_key {
        request["app_key"] = json!(key);
    }

    let opened = moonmobile::open(&request.to_string());
    println!("open: {opened}");
    if !opened.contains(r#""ok":true"#) {
        std::process::exit(1);
    }

    let started = Instant::now();
    let mut rev: i64 = -1;
    let mut calls_sent = false;
    let mut pixels = vec![0u8; size.0 as usize * size.1 as usize * 4];
    let mut last_frame = String::new();
    while started.elapsed() < Duration::from_secs(seconds) {
        std::thread::sleep(Duration::from_millis(500));
        if let Some((core, market)) = &chart {
            let frame = json!({
                "core": core, "market": market, "width": size.0, "height": size.1,
                "scale": scale, "span_ms": span * 1000, "scale_pct": scale_pct,
                "cursor": cursor, "book_marks": marks, "light": light, "left_inset": inset,
            });
            let drawing = Instant::now();
            let reply = moonmobile::chart(&frame.to_string(), &mut pixels);
            let took = drawing.elapsed();
            // The frame's numbers move with every trade; print it when its shape changes.
            let shape: Value = serde_json::from_str(&reply).unwrap_or(Value::Null);
            let shape = format!(
                "ok={} error={} ticks={} book={} last={}",
                shape["ok"], shape["error"], shape["ticks"], shape["book"], shape["last"]
            );
            if shape != last_frame {
                println!("chart: {shape} drawn in {:.1} ms", took.as_secs_f64() * 1000.0);
                last_frame = shape;
            }
        }
        let text = moonmobile::snapshot(rev);
        let snap: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if snap["changed"] == json!(false) {
            continue;
        }
        rev = snap["rev"].as_i64().unwrap_or(rev);
        if raw {
            println!("{text}");
        } else {
            print_table(&snap, started.elapsed());
        }
        // Commands go out once a core is connected, as a press in the app would.
        let ready = snap["cores"]
            .as_array()
            .is_some_and(|cores| cores.iter().any(|c| c["status"] == "ready"));
        if ready && !calls_sent {
            calls_sent = true;
            for call in &calls {
                println!("call {call}\n  -> {}", moonmobile::call(call));
            }
        }
    }
    if let (Some(path), Some(_)) = (&png, &chart) {
        match tiny_skia::PixmapRef::from_bytes(&pixels, size.0, size.1).map(|p| p.save_png(path)) {
            Some(Ok(())) => println!("chart saved to {path}"),
            other => println!("chart not saved: {other:?}"),
        }
    }
    moonmobile::close();
    println!("closed");
}

/// The chart through a gateway's socket: the phone's own charts ask it for the chart's data
/// ten times a second and draw the frames here, as they do behind the station's SSH login.
#[cfg(unix)]
fn through_socket(path: &str, mut frame: Value, end_ago: Option<i64>, size: (u32, u32), seconds: u64, png: Option<&str>) {
    use moonmobile::gateway::{self, charts::Charts};
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    let stream = UnixStream::connect(path).unwrap_or_else(|e| usage(&format!("{path}: {e}")));
    let link = Arc::new(Mutex::new((stream, 1u32)));
    // One request and its reply at a time: `kind` and a body out, the reply's kind and body back.
    let ask = {
        let link = link.clone();
        move |kind: u8, body: &[u8]| -> std::io::Result<(u8, Vec<u8>)> {
            let mut link = link.lock().unwrap();
            link.1 += 1;
            let id = link.1;
            link.0.write_all(&gateway::frame(id, kind, body))?;
            loop {
                match gateway::read_frame(&mut link.0)? {
                    Some(reply) if reply.id == id => return Ok((reply.kind, reply.body)),
                    Some(_) => {}
                    None => return Err(std::io::Error::other("the gateway closed the link")),
                }
            }
        }
    };
    let text = |reply: std::io::Result<(u8, Vec<u8>)>| -> String {
        let (_, body) = reply.unwrap_or_else(|e| usage(&format!("gateway: {e}")));
        gateway::json_text(&body).unwrap_or_default()
    };
    let hello = text(ask(gateway::HELLO, json!({ "proto": gateway::PROTOCOL }).to_string().as_bytes()));
    println!("hello: {hello}");
    println!("open: {}", text(ask(gateway::OPEN, b"{}")));

    let charts = Arc::new(Charts::default());
    let (bytes, rounds) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let stop = Arc::new(AtomicBool::new(false));
    let poller = std::thread::spawn({
        let (charts, bytes, rounds, stop) = (charts.clone(), bytes.clone(), rounds.clone(), stop.clone());
        move || {
            while !stop.load(Ordering::Acquire) {
                charts.poll(&|request| match ask(gateway::CHART, request) {
                    Ok((gateway::CHART_DATA, body)) => {
                        bytes.fetch_add(body.len() as u64, Ordering::Relaxed);
                        rounds.fetch_add(1, Ordering::Relaxed);
                        Ok(body)
                    }
                    Ok((_, body)) => Err(serde_json::from_str(&gateway::json_text(&body).unwrap_or_default())
                        .unwrap_or(json!({ "ok": false, "error": "internal" }))),
                    Err(e) => Err(json!({ "ok": false, "error": "station_lost", "message": e.to_string() })),
                });
            }
        }
    });

    let end_ms = end_ago.map(|ago| moonmobile_now_ms() - ago * 1000);
    if let Some(end_ms) = end_ms {
        frame["end_ms"] = json!(end_ms);
    }
    let request: moonmobile::api::ChartRequest =
        serde_json::from_value(frame).unwrap_or_else(|e| usage(&format!("the chart request: {e}")));
    let mut pixels = vec![0u8; size.0 as usize * size.1 as usize * 4];
    let started = Instant::now();
    let (mut frames, mut drawing, mut last, mut second) = (0u32, Duration::ZERO, String::new(), 0u64);
    while started.elapsed() < Duration::from_secs(seconds) {
        std::thread::sleep(Duration::from_millis(33));
        let at = Instant::now();
        let reply = match charts.frame(&request, &mut pixels) {
            Ok(reply) | Err(reply) => reply,
        };
        drawing += at.elapsed();
        frames += 1;
        let shape = format!(
            "ok={} error={} ticks={} book={} last={} kind={}",
            reply["ok"], reply["error"], reply["ticks"], reply["book"], reply["last"], reply["kind"]
        );
        if shape != last {
            println!("chart: {shape}");
            last = shape;
        }
        if started.elapsed().as_secs() > second {
            second = started.elapsed().as_secs();
            println!(
                "  {second:>3} s: {frames} frames drawn, {:.1} ms each; {} askings brought {} bytes",
                drawing.as_secs_f64() * 1000.0 / f64::from(frames.max(1)),
                rounds.swap(0, Ordering::Relaxed),
                bytes.swap(0, Ordering::Relaxed),
            );
            (frames, drawing) = (0, Duration::ZERO);
        }
    }
    stop.store(true, Ordering::Release);
    charts.wake();
    let _ = poller.join();
    if let Some(path) = png {
        match tiny_skia::PixmapRef::from_bytes(&pixels, size.0, size.1).map(|p| p.save_png(path)) {
            Some(Ok(())) => println!("chart saved to {path}"),
            other => println!("chart not saved: {other:?}"),
        }
    }
}

#[cfg(not(unix))]
fn through_socket(_: &str, _: Value, _: Option<i64>, _: (u32, u32), _: u64, _: Option<&str>) {
    usage("--socket needs a Unix socket");
}

#[cfg(unix)]
fn moonmobile_now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn print_table(snap: &Value, at: Duration) {
    println!(
        "--- {:>5.1}s rev {} | orders {} | detects {} | strategies {}",
        at.as_secs_f32(),
        snap["rev"],
        snap["orders"].as_array().map_or(0, Vec::len),
        snap["detects"].as_array().map_or(0, Vec::len),
        snap["strategies"].as_array().map_or(0, Vec::len),
    );
    for core in snap["cores"].as_array().into_iter().flatten() {
        println!(
            "  core {} {:<14} {:<12} {:<18} {} trading={} auto={} orders={} pos={} strat={}/{} {}",
            core["id"],
            core["name"].as_str().unwrap_or(""),
            core["status"].as_str().unwrap_or(""),
            core["exchange"].as_str().unwrap_or(""),
            core["base"].as_str().unwrap_or(""),
            core["run"]["trading"],
            core["run"]["auto_detect"],
            core["orders"],
            core["positions"],
            core["strategies_checked"],
            core["strategies_total"],
            core["status_text"].as_str().unwrap_or(""),
        );
    }
    for order in snap["orders"].as_array().into_iter().flatten().take(8) {
        println!(
            "    order {} {:<12} {} size={} buy={} sell={} price={} pnl={} [{}]",
            order["uid"].as_str().unwrap_or(""),
            order["market"].as_str().unwrap_or(""),
            if order["short"] == json!(true) { "SHORT" } else { "LONG " },
            order["size"],
            order["buy_price"],
            order["sell_price"],
            order["price"],
            order["pnl_pct"],
            order["status"].as_str().unwrap_or(""),
        );
    }
    for detect in snap["detects"].as_array().into_iter().flatten().take(3) {
        println!(
            "    detect {:<12} {} | {}",
            detect["market"].as_str().unwrap_or(""),
            detect["strategy"].as_str().unwrap_or(""),
            detect["msg"].as_str().unwrap_or(""),
        );
    }
}

fn usage(problem: &str) -> ! {
    eprintln!("mmcli: {problem}");
    eprintln!(
        "usage: mmcli --data-dir DIR (--demo | --password PASS | --key NAME=KEY ...) \
         [--full] [--seconds N] [--call JSON] [--json]"
    );
    std::process::exit(2);
}
