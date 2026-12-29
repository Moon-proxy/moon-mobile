//! The engine on the station's server, used from the phone: «через станцию».
//!
//! The station keeps the cores' keys on the server (systemd's encrypted credentials). The gateway
//! (`moonmobile-gateway`, [`server`]) is a second service there: it runs this same bridge on those
//! keys and answers the bridge's own JSON surface — `call`, `snapshot` — and a chart's data
//! ([`charts`]: the phone draws the frames itself) over a Unix socket. The phone reaches it through the SSH login it already has for the station: one exec
//! channel running `moonmobile-gateway attach`, which relays the socket. Nothing listens on the
//! network, and no core key reaches the phone.
//!
//! The wire: frames of `len:u32 | id:u32 | kind:u8 | body`, big-endian, `len` counting what
//! follows it. Requests carry an id the reply repeats, so several can be in flight on one channel.

#[cfg(feature = "gateway")]
pub mod server;

pub mod charts;
pub mod client;

use std::io::{Read, Write};

/// What the two ends must agree on. A phone and a gateway of different protocol refuse each other
/// at `HELLO`, and the phone offers to update the gateway.
///
/// 2: a chart is sent as its data and drawn on the phone; 1 sent the drawn picture.
/// 3: a core's restart (`Call::CoreReboot`) and its state on the core's row; a gateway without
///    it would refuse the call and show the restart as not offered.
/// 4: balances are counted on the station, and a gateway before this one leaves out the coins
///    of a wallet spot and futures cores share (`accounts::one_per_kind`) while the app says
///    they are counted.
/// 5: the watched markets (`watch`, `watch_set`) are the gateway's to keep and to stream; one
///    before this does not know the calls.
/// 6: a watched market's trades are bounded in memory, and `watch` says what they take; a
///    gateway before this would leave the app's memory figures empty.
/// 7: the report file is written in the phone's language (`ReportFile::lang`); one before this
///    writes it in Russian whatever the phone speaks.
/// 8: `account_links`, the user's ties of cores of unknown account to accounts, and the accounts'
///    `linked`; a gateway before this counts such a core's wallet again.
/// 9: nothing on the wire changed. The gateway's core clients run on the station's compact
///    profile (`feed::compact_clients`); one before this keeps a station's CPU busy with dozens
///    of cores, so the phone asks for the update.
/// 10: wallets carry `book` (a Hyperliquid HIP-3 book is a wallet of its own) and a wallet is
///    worth no less than its core reports; the gateway asks the cores for their strategy lists
///    (`refresh_strategies`). One before this leaves the xyz book out of the total.
/// 11: a chart's trades carry the parts they closed in (`TradeMark::exits`).
/// 12: a Hyperliquid account's staked HYPE, a wallet of kind `staking` with `withdrawing`.
/// 13: nothing on the wire changed. A chart's deltas are the period's range, as Moonbot counts
///    them; a gateway before this still sends the change.
/// 14: nothing on the wire changed. A Hyperliquid book with a balance of its own is counted
///    again; a gateway from 10 to 13 may leave it out.
/// 15: `balance_change`, the total's change since the day and the month began, from the
///    balances the gateway writes down ([`crate::balance_log`]).
/// 16: chart lines and order rows include engine-local action tickets.
pub const PROTOCOL: u32 = 16;

pub(super) fn compatible(value: &serde_json::Value) -> bool {
    value["proto"].as_u64() == Some(u64::from(PROTOCOL))
}

/// Where the gateway's binary lives on the server.
pub const BINARY: &str = "/opt/moonmobile/bin/moonmobile-gateway";
/// The gateway's systemd unit.
pub const UNIT: &str = "moonmobile-gateway.service";

/// The largest frame either end accepts: a day of a busy market's trades fits easily.
pub const MAX_FRAME: usize = 64 << 20;

// Requests.
pub const HELLO: u8 = 1;
pub const OPEN: u8 = 2;
pub const CALL: u8 = 3;
pub const SNAPSHOT: u8 = 4;
/// A chart's data ([`charts::Request`]): answered with `CHART_DATA`, or `JSON` naming an error.
pub const CHART: u8 = 6;
/// Nothing asked: answered at once, so its round trip is the road to the station alone — the
/// phone's ping. A gateway before this answers it as an unknown request, just as quickly.
pub const PING: u8 = 7;

// Replies.
/// `flags:u8 | json`; flag 1: the json is deflated.
pub const JSON: u8 = 100;
/// `json_len:u32 | json | file`: a reply with a file (the report export).
pub const FILE: u8 = 103;
/// A chart's data ([`charts::pack`]).
pub const CHART_DATA: u8 = 104;

/// Replies longer than this are deflated.
const DEFLATE_FROM: usize = 2048;

/// One frame as read off the wire.
pub struct Frame {
    pub id: u32,
    pub kind: u8,
    pub body: Vec<u8>,
}

/// A frame ready to send.
pub fn frame(id: u32, kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(9 + body.len());
    out.extend_from_slice(&(5 + body.len() as u32).to_be_bytes());
    out.extend_from_slice(&id.to_be_bytes());
    out.push(kind);
    out.extend_from_slice(body);
    out
}

/// Read one frame; `None` at a clean end of the stream.
pub fn read_frame(input: &mut impl Read) -> std::io::Result<Option<Frame>> {
    let mut head = [0u8; 9];
    match input.read_exact(&mut head[..4]) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    input.read_exact(&mut head[4..])?;
    let (id, kind, rest) = parse_head(&head)?;
    let mut body = vec![0u8; rest];
    input.read_exact(&mut body)?;
    Ok(Some(Frame { id, kind, body }))
}

/// The id, kind and body length of a frame's first nine bytes.
pub fn parse_head(head: &[u8; 9]) -> std::io::Result<(u32, u8, usize)> {
    let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
    if !(5..=MAX_FRAME).contains(&len) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("bad frame length {len}")));
    }
    let id = u32::from_be_bytes([head[4], head[5], head[6], head[7]]);
    Ok((id, head[8], len - 5))
}

/// A `JSON` reply's body.
pub fn json_body(text: &str) -> Vec<u8> {
    if text.len() < DEFLATE_FROM {
        let mut out = Vec::with_capacity(1 + text.len());
        out.push(0);
        out.extend_from_slice(text.as_bytes());
        return out;
    }
    let mut out = vec![1u8];
    let mut enc = flate2::write::DeflateEncoder::new(&mut out, flate2::Compression::new(3));
    let _ = enc.write_all(text.as_bytes());
    let _ = enc.finish();
    out
}

/// The text of a `JSON` reply's body.
pub fn json_text(body: &[u8]) -> std::io::Result<String> {
    let Some((&flags, rest)) = body.split_first() else {
        return Ok(String::new());
    };
    let bytes = if flags & 1 != 0 {
        // Unpacked no further than a frame may be: a few packed bytes cannot ask for gigabytes.
        let mut out = Vec::with_capacity((rest.len() * 4).min(MAX_FRAME));
        flate2::read::DeflateDecoder::new(rest).take(MAX_FRAME as u64 + 1).read_to_end(&mut out)?;
        if out.len() > MAX_FRAME {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "the reply unpacks too large"));
        }
        out
    } else {
        rest.to_vec()
    };
    String::from_utf8(bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// `json_len:u32 | json | tail`.
pub fn with_json(json: &str, tail: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + json.len() + tail.len());
    out.extend_from_slice(&(json.len() as u32).to_be_bytes());
    out.extend_from_slice(json.as_bytes());
    out.extend_from_slice(tail);
    out
}

/// Split `json_len:u32 | json | tail`.
pub fn split_json(body: &[u8]) -> std::io::Result<(&str, &[u8])> {
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "bad reply");
    if body.len() < 4 {
        return Err(bad());
    }
    let len = u32::from_be_bytes([body[0], body[1], body[2], body[3]]) as usize;
    let json = body.get(4..4 + len).ok_or_else(bad)?;
    let json = std::str::from_utf8(json).map_err(|_| bad())?;
    Ok((json, &body[4 + len..]))
}

/// A cheap fingerprint of some bytes: what `sync` tells a changed file by.
pub fn fingerprint(bytes: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    h.write(bytes);
    h.finish()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_packed_reply_unpacks_no_larger_than_a_frame() {
        let mut body = vec![1u8];
        let mut enc = flate2::write::DeflateEncoder::new(&mut body, flate2::Compression::best());
        let zeros = vec![b' '; 1 << 20];
        for _ in 0..(MAX_FRAME >> 20) + 2 {
            enc.write_all(&zeros).unwrap();
        }
        enc.finish().unwrap();
        assert!(body.len() < 1 << 20, "packs small: {}", body.len());
        assert!(json_text(&body).is_err());
    }

    use super::*;

    #[test]
    fn version_boundaries() {
        assert!(compatible(&serde_json::json!({"proto": 16})));
        for version in [15, 17] {
            assert!(!compatible(&serde_json::json!({"proto": version})));
        }
        assert!(!compatible(&serde_json::json!({})));
    }

    #[test]
    fn json_survives_the_wire() {
        let long = "x".repeat(10_000);
        for text in ["{}", long.as_str()] {
            assert_eq!(json_text(&json_body(text)).unwrap(), text);
        }
        let mut wire = frame(7, CALL, b"abc");
        wire.extend(frame(8, JSON, b""));
        let mut input = wire.as_slice();
        let a = read_frame(&mut input).unwrap().unwrap();
        assert_eq!((a.id, a.kind, a.body.as_slice()), (7, CALL, b"abc".as_slice()));
        let b = read_frame(&mut input).unwrap().unwrap();
        assert_eq!((b.id, b.kind, b.body.len()), (8, JSON, 0));
        assert!(read_frame(&mut input).unwrap().is_none());
    }
}
