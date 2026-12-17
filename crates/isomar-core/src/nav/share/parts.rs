//! The land mask a search kept clear of, and the current it sailed in, as bytes: what a shared result
//! needs so a route saved from it on another device gets the same points and the same stream.

use super::bin::{self, Reader, Writer};
use crate::currents::atlas::{Atlas, Phased};
use crate::currents::field::{CurrentField, LayerPart};
use crate::currents::CurrentSource;
use crate::routing::land::{DetailedLand, RasterLand};
use crate::tides::Extreme;
use crate::vector::Bounds;
use std::sync::Arc;

fn put_bounds(w: &mut Writer, b: &Bounds) {
    for v in [b.min_lon, b.min_lat, b.max_lon, b.max_lat] {
        w.f64(v);
    }
}

fn get_bounds(r: &mut Reader) -> Option<Bounds> {
    let b = Bounds { min_lon: r.f64()?, min_lat: r.f64()?, max_lon: r.f64()?, max_lat: r.f64()? };
    [b.min_lon, b.min_lat, b.max_lon, b.max_lat].iter().all(|v| v.is_finite()).then_some(b)
}

fn put_raster(w: &mut Writer, l: &RasterLand) {
    let (b, res, cols, rows, cells) = l.parts();
    put_bounds(w, &b);
    w.f64(res);
    w.u32(cols as u32);
    w.u32(rows as u32);
    let bits: Vec<u8> = cells.chunks(8).map(|ch| ch.iter().enumerate().fold(0u8, |a, (i, c)| a | ((*c as u8) << i))).collect();
    w.bytes(&bits);
}

fn get_raster(r: &mut Reader) -> Option<RasterLand> {
    let b = get_bounds(r)?;
    let res = r.f64()?;
    let (cols, rows) = (r.u32()? as usize, r.u32()? as usize);
    let n = cols.checked_mul(rows)?;
    if n > bin::MAX_LAND_CELLS {
        return None;
    }
    let bits = r.bytes()?;
    if bits.len() != n.div_ceil(8) {
        return None;
    }
    let cells = (0..n).map(|i| bits[i / 8] >> (i % 8) & 1 == 1).collect();
    RasterLand::from_cells(b, res, cols, rows, cells)
}

/// The base mask and the fine ones, one gzipped entry.
pub fn encode_land(l: &DetailedLand) -> Vec<u8> {
    let mut w = Writer::default();
    put_raster(&mut w, &l.base);
    w.u32(l.detail.len() as u32);
    for d in &l.detail {
        put_raster(&mut w, d);
    }
    bin::deflate(&w.buf)
}

pub fn decode_land(bytes: &[u8]) -> Option<DetailedLand> {
    let raw = bin::inflate(bytes, bin::MAX_INFLATED)?;
    let mut r = Reader::new(&raw);
    let base = get_raster(&mut r)?;
    let n = r.count(64, 52)?;
    let detail = (0..n).map(|_| get_raster(&mut r)).collect::<Option<Vec<_>>>()?;
    r.done().then(|| DetailedLand::new(base, detail))
}

fn put_extremes(w: &mut Writer, e: &[Extreme]) {
    w.u32(e.len() as u32);
    for x in e {
        w.time(x.time);
        w.f64(x.level_m);
        w.u8(x.high as u8);
    }
}

fn get_extremes(r: &mut Reader) -> Option<Vec<Extreme>> {
    let n = r.count(1_000_000, 21)?;
    (0..n).map(|_| Some(Extreme { time: r.time()?, level_m: r.f64()?, high: r.u8()? != 0 })).collect()
}

/// A current field, layer by layer in its order (gridded ones with their original bounds and blend,
/// atlases as their own file and the tides that phase them), and SMOC's residual. A tide that is not an
/// atlas (a made-up race in a test) cannot be carried and is left out.
pub fn encode_currents(f: &CurrentField) -> Vec<u8> {
    let (layers, residual) = f.parts();
    let mut w = Writer::default();
    let kept: Vec<&LayerPart> = layers.iter().filter(|l| !matches!(l, LayerPart::Tide(t) if t.phased().is_none())).collect();
    w.u32(kept.len() as u32);
    for l in kept {
        match l {
            LayerPart::Grid { source, store, bounds, blend_deg } => {
                w.u8(0);
                w.bytes(source.id().as_bytes());
                put_bounds(&mut w, bounds);
                w.f64(*blend_deg);
                w.bytes(&crate::weather::wire::encode(store));
            }
            LayerPart::Tide(t) => {
                let p = t.phased().expect("kept");
                w.u8(1);
                w.bytes(&p.atlas.to_bytes());
                put_extremes(&mut w, &p.port);
                put_extremes(&mut w, &p.brest);
            }
        }
    }
    match &residual {
        Some(r) => {
            w.u8(1);
            w.bytes(&crate::weather::wire::encode(r));
        }
        None => w.u8(0),
    }
    bin::deflate(&w.buf)
}

pub fn decode_currents(bytes: &[u8]) -> Option<CurrentField> {
    let raw = bin::inflate(bytes, bin::MAX_INFLATED)?;
    let mut r = Reader::new(&raw);
    let n = r.count(64, 5)?;
    let mut layers = Vec::with_capacity(n);
    for _ in 0..n {
        match r.u8()? {
            0 => {
                let source = CurrentSource::from_id(std::str::from_utf8(r.bytes()?).ok()?)?;
                let bounds = get_bounds(&mut r)?;
                let blend_deg = r.f64()?;
                let store = crate::weather::wire::decode(r.bytes()?)?;
                layers.push(LayerPart::Grid { source, store, bounds, blend_deg });
            }
            1 => {
                let atlas = Atlas::read(r.bytes()?).ok()?;
                let port = get_extremes(&mut r)?;
                let brest = get_extremes(&mut r)?;
                layers.push(LayerPart::Tide(Arc::new(Phased { atlas: Arc::new(atlas), port: Arc::new(port), brest: Arc::new(brest) })));
            }
            _ => return None,
        }
    }
    let residual = match r.u8()? {
        0 => None,
        _ => Some(crate::weather::wire::decode(r.bytes()?)?),
    };
    r.done().then(|| CurrentField::from_parts(layers, residual))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chart::grid::Grid;
    use crate::currents::atlas::Header;
    use crate::geo::LatLon;
    use crate::weather::model::{Field, Param};
    use crate::weather::store::WeatherStore;
    use chrono::{Duration, TimeZone, Utc};

    #[test]
    fn land_comes_back_cell_for_cell() {
        let b = Bounds { min_lon: -5.0, min_lat: 47.0, max_lon: -4.0, max_lat: 48.0 };
        let cells: Vec<bool> = (0..13 * 7).map(|i| i % 5 == 0 || i % 7 == 3).collect();
        let base = RasterLand::from_cells(b, 1.0 / 13.0, 13, 7, cells.clone()).unwrap();
        let fine = RasterLand::from_cells(b, 0.5, 2, 2, vec![true, false, false, true]).unwrap();
        let back = decode_land(&encode_land(&DetailedLand::new(base, vec![fine]))).unwrap();
        assert_eq!(back.base.parts().4, &cells[..]);
        assert_eq!(back.detail.len(), 1);
        assert_eq!(back.detail[0].parts().4, &[true, false, false, true]);
        assert!(decode_land(b"junk").is_none());
    }

    fn atlas() -> Atlas {
        let header = Header {
            name: "Test 250 m".into(),
            zone: "test".into(),
            port: "Brest".into(),
            port_lat: 48.38,
            port_lon: -4.49,
            low_water: false,
            coeffs: vec![45.0, 95.0],
            minutes: vec![-360.0, 0.0, 360.0],
            ncols: 3,
            nrows: 2,
            xll: -5.0,
            yll: 48.0,
            dx: 0.1,
            dy: 0.1,
            release: String::new(),
        };
        let n = 2 * 3 * 2 * 3;
        let u: Vec<i16> = (0..n).map(|i| i as i16 * 7 - 40).collect();
        let v: Vec<i16> = (0..n).map(|i| 30 - i as i16 * 3).collect();
        Atlas::read(&Atlas::write(&header, &u, &v)).unwrap()
    }

    #[test]
    fn currents_sample_the_same_everywhere() {
        let t0 = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap();
        let mut grid = WeatherStore::new();
        for h in 0..4 {
            for (p, v) in [(Param::CurrentU, 0.4f32), (Param::CurrentV, -0.3)] {
                let data = (0..40).map(|i| v + i as f32 / 97.0).collect();
                grid.add(Field { param: p, time: t0 + Duration::hours(h), run: Some(t0), grid: Grid { ncols: 8, nrows: 5, xll: -5.5, yll: 47.6, dx: 0.125, dy: 0.125, data } });
            }
        }
        let tides: Vec<Extreme> = (0..10).map(|k| Extreme { time: t0 + Duration::minutes(372 * k), level_m: 3.0, high: k % 2 == 0 }).collect();
        let phased = Phased { atlas: Arc::new(atlas()), port: Arc::new(tides.clone()), brest: Arc::new(tides) };
        let f = CurrentField::of([(CurrentSource::Ibi, grid)], [Arc::new(phased) as Arc<dyn crate::currents::field::Tidal>]);
        let g = decode_currents(&encode_currents(&f)).expect("decodes");
        for (lat, lon) in [(48.05, -4.85), (47.9, -5.1), (48.15, -4.75), (47.7, -5.4)] {
            for m in [0, 37, 95, 170] {
                let t = t0 + Duration::minutes(m);
                assert_eq!(f.sample(&LatLon::new(lat, lon), t), g.sample(&LatLon::new(lat, lon), t), "{lat} {lon} {m}");
            }
        }
        assert_eq!(g.atlas_names(), vec!["Test 250 m".to_string()]);
    }
}
