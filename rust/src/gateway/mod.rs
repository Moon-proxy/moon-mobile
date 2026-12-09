//! The engine on the station's server, used from the phone: «через станцию».
//!
//! The station keeps the cores' keys on the server (systemd's encrypted credentials). The gateway
//! (`moonmobile-gateway`, [`server`]) is a second service there: it runs this same bridge on those
//! keys and answers the bridge's own JSON surface — `call`, `snapshot`, `chart` — over a Unix
//! socket. The phone reaches it through the SSH login it already has for the station: one exec
//! channel running `moonmobile-gateway attach`, which relays the socket. Nothing listens on the
//! network, and no core key reaches the phone.
//!
//! The wire: frames of `len:u32 | id:u32 | kind:u8 | body`, big-endian, `len` counting what
//! follows it. Requests carry an id the reply repeats, so several can be in flight on one channel.

#[cfg(feature = "gateway")]
pub mod server;

pub mod client;

use std::io::{Read, Write};

/// What the two ends must agree on. A phone and a gateway of different protocol refuse each other
/// at `HELLO`, and the phone offers to update the gateway.
pub const PROTOCOL: u32 = 1;

/// Where the gateway's binary lives on the server.
pub const BINARY: &str = "/opt/moonmobile/bin/moonmobile-gateway";
/// The gateway's systemd unit.
pub const UNIT: &str = "moonmobile-gateway.service";

/// The largest frame either end accepts: a chart frame of a big tablet, deflated, fits easily.
pub const MAX_FRAME: usize = 64 << 20;

// Requests.
pub const HELLO: u8 = 1;
pub const OPEN: u8 = 2;
pub const CALL: u8 = 3;
pub const SNAPSHOT: u8 = 4;
pub const CHART: u8 = 5;

// Replies.
/// `flags:u8 | json`; flag 1: the json is deflated.
pub const JSON: u8 = 100;
/// `json_len:u32 | json | codec:u8 | pixels`: a chart frame.
pub const FRAME: u8 = 101;
/// `json`: the chart frame is the one the phone said it holds.
pub const SAME: u8 = 102;
/// `json_len:u32 | json | file`: a reply with a file (the report export).
pub const FILE: u8 = 103;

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

/// How a frame's pixels travel.
const CODEC_RGB: u8 = 1;
const CODEC_RGBA: u8 = 2;

/// A chart picture (premultiplied RGBA, `width * height * 4` bytes) for the wire: each row as its
/// difference from the row above, alpha dropped when the picture is opaque, deflated. A chart is
/// mostly flat background and straight lines, so the rows differ little.
pub fn encode_pixels(pixels: &[u8], width: usize, height: usize) -> Vec<u8> {
    let opaque = pixels.chunks_exact(4).all(|p| p[3] == 255);
    let channels = if opaque { 3 } else { 4 };
    let stride = width * 4;
    let mut rows = Vec::with_capacity(width * height * channels);
    for y in 0..height {
        let row = &pixels[y * stride..(y + 1) * stride];
        if y == 0 {
            for px in row.chunks_exact(4) {
                rows.extend_from_slice(&px[..channels]);
            }
        } else {
            let above = &pixels[(y - 1) * stride..y * stride];
            for (px, up) in row.chunks_exact(4).zip(above.chunks_exact(4)) {
                for c in 0..channels {
                    rows.push(px[c].wrapping_sub(up[c]));
                }
            }
        }
    }
    let mut out = vec![if opaque { CODEC_RGB } else { CODEC_RGBA }];
    let mut enc = flate2::write::DeflateEncoder::new(&mut out, flate2::Compression::fast());
    let _ = enc.write_all(&rows);
    let _ = enc.finish();
    out
}

/// Undo [`encode_pixels`] into `out` (`width * height * 4` bytes).
pub fn decode_pixels(data: &[u8], width: usize, height: usize, out: &mut [u8]) -> std::io::Result<()> {
    let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_string());
    let (&codec, rest) = data.split_first().ok_or_else(|| bad("empty frame"))?;
    let channels = match codec {
        CODEC_RGB => 3,
        CODEC_RGBA => 4,
        _ => return Err(bad("unknown frame codec")),
    };
    if out.len() < width * height * 4 {
        return Err(bad("the buffer is smaller than the frame"));
    }
    let want = width * height * channels;
    let mut rows = Vec::with_capacity(want);
    // One byte past the frame's size is enough to tell a frame that is too large.
    flate2::read::DeflateDecoder::new(rest).take(want as u64 + 1).read_to_end(&mut rows)?;
    if rows.len() != want {
        return Err(bad("the frame is not the size asked for"));
    }
    let stride = width * 4;
    for y in 0..height {
        let src = &rows[y * width * channels..(y + 1) * width * channels];
        let (done, todo) = out.split_at_mut(y * stride);
        let row = &mut todo[..stride];
        for (x, px) in src.chunks_exact(channels).enumerate() {
            for c in 0..channels {
                let up = if y == 0 { 0 } else { done[(y - 1) * stride + x * 4 + c] };
                row[x * 4 + c] = px[c].wrapping_add(up);
            }
            if channels == 3 {
                row[x * 4 + 3] = 255;
            }
        }
    }
    Ok(())
}

/// A cheap fingerprint of a picture, to tell the phone its frame did not change.
pub fn pixels_hash(pixels: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    h.write(pixels);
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
    fn pixels_survive_the_wire() {
        let (w, h) = (37, 23);
        let mut px = vec![0u8; w * h * 4];
        for (i, b) in px.iter_mut().enumerate() {
            *b = if i % 4 == 3 { 255 } else { (i * 7 % 251) as u8 };
        }
        let mut out = vec![0u8; w * h * 4];
        decode_pixels(&encode_pixels(&px, w, h), w, h, &mut out).unwrap();
        assert_eq!(px, out);
        px[5] = 9;
        px[7] = 128;
        decode_pixels(&encode_pixels(&px, w, h), w, h, &mut out).unwrap();
        assert_eq!(px, out);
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
