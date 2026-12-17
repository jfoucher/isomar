//! The bytes under the `.mar` entries: little-endian numbers written and read back exactly, the limits a
//! file from someone else is held to, and gzip that stops inflating at a limit.

use crate::routing::isochrone::Node;
use crate::geo::LatLon;
use chrono::{DateTime, TimeZone, Utc};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use std::io::{Read, Write};

/// The most a whole `.mar` may weigh.
pub const MAX_FILE: u64 = 512 * 1024 * 1024;
/// The most one entry, or one gzip stream, may inflate to.
pub const MAX_INFLATED: u64 = 1024 * 1024 * 1024;
/// A forecast: fields, cells a field, values in all.
pub const MAX_FIELDS: usize = 20_000;
pub const MAX_FIELD_CELLS: usize = 4_000_000;
pub const MAX_VALUES: usize = 256_000_000;
/// A search: nodes, and searches in a result.
pub const MAX_NODES: usize = 2_000_000;
pub const MAX_SEARCHES: usize = 8;
/// A land mask's cells.
pub const MAX_LAND_CELLS: usize = 64_000_000;
/// The manifest and the other JSON entries.
pub const MAX_JSON: u64 = 4 * 1024 * 1024;
/// `routes.gpx`.
pub const MAX_GPX: u64 = 16 * 1024 * 1024;
/// Routes in a file, and points in a route.
pub const MAX_ROUTES: usize = 64;
pub const MAX_POINTS: usize = 10_000;
/// A name, in characters.
pub const MAX_NAME: usize = 200;

/// `bytes` gunzipped, or `None` when they are not gzip or would inflate past `max`.
pub fn inflate(bytes: &[u8], max: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    GzDecoder::new(bytes).take(max + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= max).then_some(out)
}

pub fn deflate(bytes: &[u8]) -> Vec<u8> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    let _ = gz.write_all(bytes);
    gz.finish().unwrap_or_default()
}

/// A JSON head and the binary that follows it, as the plan's blob has them: `u32` length, the JSON, the rest.
pub fn framed(head: &[u8], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + head.len() + body.len());
    out.extend((head.len() as u32).to_le_bytes());
    out.extend(head);
    out.extend(body);
    out
}

/// The head and the rest of `framed` bytes.
pub fn unframe(raw: &[u8]) -> Option<(&[u8], &[u8])> {
    let len = u32::from_le_bytes(raw.get(..4)?.try_into().ok()?) as usize;
    if len as u64 > MAX_JSON {
        return None;
    }
    Some((raw.get(4..4 + len)?, raw.get(4 + len..)?))
}

/// A time to the nanosecond.
pub fn time_parts(t: DateTime<Utc>) -> (i64, u32) {
    (t.timestamp(), t.timestamp_subsec_nanos())
}

/// A time read back, `None` when it is out of the range a file may hold (fifty years either side of now
/// would do for a route; this is wider so that nothing real is refused).
pub fn time_of(secs: i64, nanos: u32) -> Option<DateTime<Utc>> {
    if !(-4_102_444_800..=32_503_680_000).contains(&secs) || nanos >= 1_000_000_000 {
        return None;
    }
    Utc.timestamp_opt(secs, nanos).single()
}

#[derive(Default)]
pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn f64(&mut self, v: f64) {
        self.buf.extend(v.to_le_bytes());
    }
    pub fn f32(&mut self, v: f32) {
        self.buf.extend(v.to_le_bytes());
    }
    pub fn i64(&mut self, v: i64) {
        self.buf.extend(v.to_le_bytes());
    }
    pub fn u32(&mut self, v: u32) {
        self.buf.extend(v.to_le_bytes());
    }
    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    pub fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.buf.extend(b);
    }
    pub fn time(&mut self, t: DateTime<Utc>) {
        let (s, n) = time_parts(t);
        self.i64(s);
        self.u32(n);
    }
    /// A node of a path or a search, every value as it is in memory.
    pub fn node(&mut self, n: &Node) {
        for v in [n.pos.lat, n.pos.lon, n.cog, n.sog_kn, n.heading, n.tws_kn, n.twd, n.current.0, n.current.1] {
            self.f64(v);
        }
        self.time(n.time);
        self.u8(n.motoring as u8);
    }
    pub fn path(&mut self, p: &[Node]) {
        self.u32(p.len() as u32);
        for n in p {
            self.node(n);
        }
    }
}

/// Reads what `Writer` wrote; every read is checked against the end, so a short or forged entry is `None`.
pub struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Reader<'a> {
        Reader { data, at: 0 }
    }
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let b = self.data.get(self.at..self.at.checked_add(N)?)?;
        self.at += N;
        b.try_into().ok()
    }
    pub fn f64(&mut self) -> Option<f64> {
        self.take::<8>().map(f64::from_le_bytes)
    }
    pub fn f32(&mut self) -> Option<f32> {
        self.take::<4>().map(f32::from_le_bytes)
    }
    pub fn i64(&mut self) -> Option<i64> {
        self.take::<8>().map(i64::from_le_bytes)
    }
    pub fn u32(&mut self) -> Option<u32> {
        self.take::<4>().map(u32::from_le_bytes)
    }
    pub fn u8(&mut self) -> Option<u8> {
        self.take::<1>().map(|b| b[0])
    }
    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.u32()? as usize;
        let b = self.data.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(b)
    }
    /// A count, refused past `max` and past what the bytes left could hold at `min_size` bytes each.
    pub fn count(&mut self, max: usize, min_size: usize) -> Option<usize> {
        let n = self.u32()? as usize;
        (n <= max && n.saturating_mul(min_size) <= self.left()).then_some(n)
    }
    pub fn left(&self) -> usize {
        self.data.len() - self.at
    }
    pub fn done(&self) -> bool {
        self.at == self.data.len()
    }
    pub fn time(&mut self) -> Option<DateTime<Utc>> {
        let s = self.i64()?;
        let n = self.u32()?;
        time_of(s, n)
    }
    pub fn node(&mut self) -> Option<Node> {
        let mut v = [0.0; 9];
        for x in v.iter_mut() {
            *x = self.f64()?;
            if !x.is_finite() {
                return None;
            }
        }
        if !(-90.0..=90.0).contains(&v[0]) || !(-540.0..=540.0).contains(&v[1]) {
            return None;
        }
        let time = self.time()?;
        let motoring = self.u8()? != 0;
        Some(Node { pos: LatLon::new(v[0], v[1]), time, cog: v[2], sog_kn: v[3], heading: v[4], tws_kn: v[5], twd: v[6], motoring, current: (v[7], v[8]) })
    }
    pub fn path(&mut self) -> Option<Vec<Node>> {
        let n = self.count(MAX_NODES, NODE_BYTES)?;
        (0..n).map(|_| self.node()).collect()
    }
}

/// The bytes of one node.
pub const NODE_BYTES: usize = 9 * 8 + 12 + 1;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inflating_stops_at_the_limit() {
        let big = deflate(&vec![0u8; 10_000]);
        assert_eq!(inflate(&big, 10_000).map(|v| v.len()), Some(10_000));
        assert!(inflate(&big, 9_999).is_none(), "a bomb stops at the limit");
        assert!(inflate(b"not gzip", 100).is_none());
    }

    #[test]
    fn a_reader_refuses_what_runs_past_the_end() {
        let mut w = Writer::default();
        w.u32(1_000_000);
        let mut r = Reader::new(&w.buf);
        assert!(r.count(MAX_NODES, NODE_BYTES).is_none(), "a count the bytes cannot hold");
        let mut r = Reader::new(&[1, 2, 3]);
        assert!(r.f64().is_none());
    }

    #[test]
    fn times_keep_their_nanoseconds() {
        let t = Utc.timestamp_opt(1_780_000_000, 123_456_789).unwrap();
        let mut w = Writer::default();
        w.time(t);
        assert_eq!(Reader::new(&w.buf).time(), Some(t));
    }
}
