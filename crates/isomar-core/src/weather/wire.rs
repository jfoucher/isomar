//! A forecast as bytes: a JSON head per field, then every value as a little-endian `f32`, as a saved
//! route's plan has always kept its forecast (`routing::plan`). Read back, the values are the same to
//! the bit. Reading is bounded (`nav::share::bin`), since a shared route's forecast comes from someone
//! else.

use crate::chart::grid::Grid;
use crate::nav::share::bin;
use crate::weather::model::{Field, Param};
use crate::weather::store::WeatherStore;
use chrono::{TimeZone, Utc};
use serde::{Deserialize, Serialize};

/// What a field is, without its values.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct FieldHead {
    pub param: String,
    pub time: i64,
    pub run: Option<i64>,
    pub ncols: usize,
    pub nrows: usize,
    pub xll: f64,
    pub yll: f64,
    pub dx: f64,
    pub dy: f64,
}

impl FieldHead {
    pub fn of(f: &Field) -> FieldHead {
        FieldHead { param: f.param.id().to_string(), time: f.time.timestamp(), run: f.run.map(|r| r.timestamp()), ncols: f.grid.ncols, nrows: f.grid.nrows, xll: f.grid.xll, yll: f.grid.yll, dx: f.grid.dx, dy: f.grid.dy }
    }
}

/// The heads of `store`'s fields, and their values one after the other.
pub fn split(store: &WeatherStore) -> (Vec<FieldHead>, Vec<u8>) {
    let fields: Vec<&Field> = store.fields().collect();
    let mut body = Vec::with_capacity(fields.iter().map(|f| f.grid.data.len() * 4).sum());
    for f in &fields {
        for v in &f.grid.data {
            body.extend(v.to_le_bytes());
        }
    }
    (fields.iter().map(|f| FieldHead::of(f)).collect(), body)
}

/// The fields `heads` describe, their values read from `raw` at `at` (moved past them). `None` when a head
/// is not a field this version knows, the values run short, or the limits are passed.
pub fn join(heads: &[FieldHead], raw: &[u8], at: &mut usize) -> Option<WeatherStore> {
    if heads.len() > bin::MAX_FIELDS {
        return None;
    }
    let mut total = 0usize;
    let mut store = WeatherStore::new();
    for f in heads {
        let n = f.ncols.checked_mul(f.nrows)?;
        total = total.checked_add(n)?;
        if n > bin::MAX_FIELD_CELLS || total > bin::MAX_VALUES || !(f.dx > 0.0 && f.dy > 0.0 && f.xll.is_finite() && f.yll.is_finite()) {
            return None;
        }
        let chunk = raw.get(*at..at.checked_add(n.checked_mul(4)?)?)?;
        *at += n * 4;
        let data = chunk.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
        store.add(Field {
            param: Param::from_id(&f.param)?,
            time: Utc.timestamp_opt(f.time, 0).single()?,
            run: match f.run {
                Some(r) => Some(Utc.timestamp_opt(r, 0).single()?),
                None => None,
            },
            grid: Grid { ncols: f.ncols, nrows: f.nrows, xll: f.xll, yll: f.yll, dx: f.dx, dy: f.dy, data },
        });
    }
    Some(store)
}

/// A whole store as one gzipped entry.
pub fn encode(store: &WeatherStore) -> Vec<u8> {
    let (heads, body) = split(store);
    bin::deflate(&bin::framed(&serde_json::to_vec(&heads).unwrap_or_default(), &body))
}

pub fn decode(bytes: &[u8]) -> Option<WeatherStore> {
    let raw = bin::inflate(bytes, bin::MAX_INFLATED)?;
    let (head, body) = bin::unframe(&raw)?;
    let heads: Vec<FieldHead> = serde_json::from_slice(head).ok()?;
    let mut at = 0;
    let store = join(&heads, body, &mut at)?;
    (at == body.len()).then_some(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> WeatherStore {
        let mut s = WeatherStore::new();
        for (h, p) in [(0, Param::WindU), (0, Param::WindV), (3, Param::WindU)] {
            let data = (0..12).map(|i| 1.0 / (i as f32 + 3.0) + h as f32).collect();
            s.add(Field { param: p, time: Utc.timestamp_opt(1_780_000_000 + h * 3600, 0).unwrap(), run: Some(Utc.timestamp_opt(1_780_000_000, 0).unwrap()), grid: Grid { ncols: 4, nrows: 3, xll: -5.0, yll: 47.0, dx: 0.25, dy: 0.25, data } });
        }
        s
    }

    #[test]
    fn a_store_comes_back_to_the_bit() {
        let s = store();
        let t = decode(&encode(&s)).expect("decodes");
        let (a, b): (Vec<&Field>, Vec<&Field>) = (s.fields().collect(), t.fields().collect());
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(&b) {
            assert_eq!((x.param, x.time, x.run), (y.param, y.time, y.run));
            assert!(x.grid.data.iter().zip(&y.grid.data).all(|(p, q)| p.to_bits() == q.to_bits()));
        }
    }

    #[test]
    fn a_forged_head_is_refused() {
        let heads = vec![FieldHead { param: "wind_u".into(), time: 0, run: None, ncols: 100_000, nrows: 100_000, xll: 0.0, yll: 0.0, dx: 1.0, dy: 1.0 }];
        let bytes = bin::deflate(&bin::framed(&serde_json::to_vec(&heads).unwrap(), &[0; 16]));
        assert!(decode(&bytes).is_none());
        assert!(decode(b"garbage").is_none());
    }
}
