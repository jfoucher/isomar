//! The `.mar` file: a route, or a whole weather-route result, carried from one device to another by the
//! user (AirDrop, Quick Share, a message), so the other device shows exactly what this one does. No
//! server: the file holds everything (`design/route-sharing.md`).
//!
//! A zip: `manifest.json` first and stored (so its name sits at byte 30, for the MIME rule), then the
//! entries it names: `routes.gpx` (a plain GPX of the routes, for any other plotter and for a reader too old
//! for the rest), `plans/<n>.bin` (a route's plan as the database keeps it), `currents/<n>.bin`,
//! `polars/<n>.csv`, and for a result `searches/<n>.bin`, `forecasts/<n>.bin`, `paths.bin`, `land.bin`.
//! Every value is written as it is in memory and read back to the bit. A file comes from someone else:
//! reading is bounded (`bin`) and refuses what does not add up.

pub mod bin;
pub mod parts;
pub mod search;

use crate::currents::field::CurrentField;
use crate::geo::LatLon;
use crate::nav::model::{Route, RoutePoint};
use crate::routing::alternatives::Alternative;
use crate::routing::compare::{Cell, CrossCheck};
use crate::routing::isochrone::{Exploration, Prune, Settings};
use crate::routing::land::DetailedLand;
use crate::routing::plan::RoutePlan;
use crate::routing::polar::Polar;
use crate::vector::Bounds;
use crate::weather::source::Source;
use crate::weather::store::WeatherStore;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read, Write};

pub const FORMAT: &str = "isomar";
/// The format this version writes...
pub const VERSION: u32 = 1;
/// ...and the oldest reader that understands it. A file whose `reader` is newer than `VERSION` is read
/// as its GPX alone.
pub const READER: u32 = 1;
pub const EXTENSION: &str = "mar";
pub const MIME: &str = "application/vnd.isomar.route";

/// A polar as a shared route carries it: the table to the bit, and what the receiver needs to find it
/// in their library or add it there (`routing::library`).
#[derive(Clone, Debug, PartialEq)]
pub struct SharedPolar {
    pub name: String,
    /// When it is a built-in polar, its id: the receiver names it as their app does.
    pub builtin: Option<String>,
    /// The id it was shared under before, so a later version of it is known.
    pub share_id: Option<String>,
    pub polar: Polar,
}

/// One route of a file of routes.
#[derive(Clone, Debug)]
pub struct SharedRoute {
    pub route: Route,
    pub share_id: String,
    /// The plan's bytes as the database keeps them (`RoutePlan::encode`), checked readable.
    pub plan: Option<Vec<u8>>,
    /// The current it was planned in (`parts::encode_currents`), checked readable.
    pub currents: Option<Vec<u8>>,
    /// The ensemble check, as the app writes it (JSON).
    pub ensemble: Option<serde_json::Value>,
    pub polar: Option<SharedPolar>,
}

/// A weather-route result as the card shows it: every model's search, the alternatives picked, the
/// clock, and all the search read (forecasts over its area, land, current, polar, settings).
pub struct SharedResult {
    /// The route that was asked for.
    pub route: Route,
    /// Each model's search, in the order asked for.
    pub searches: Vec<(Source, Exploration)>,
    /// Each model's best way when there were several (`RouterPreview::runs`); empty for one model.
    pub bests: Vec<Alternative>,
    /// The search shown.
    pub focused: usize,
    /// The alternatives picked on it, with their colours, and the one selected.
    pub alts: Vec<(Alternative, usize)>,
    pub selected: usize,
    /// The clock and where it stops.
    pub t: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// The current it sailed in, in words, and the field itself.
    pub currents_label: Option<String>,
    pub currents: Option<CurrentField>,
    /// The area searched; the forecasts are cut to it.
    pub area: Bounds,
    pub settings: Option<Settings>,
    /// The cross-check of the models' ways and whether they agree.
    pub comparison: Option<(CrossCheck, bool)>,
    pub polar: Option<SharedPolar>,
    /// Each model's forecast over the area (and a nesting model's parent).
    pub forecasts: Vec<(Source, WeatherStore)>,
    pub land: Option<DetailedLand>,
}

pub enum Shared {
    /// Routes to add. `partial` when the file was written by a newer version or parts of it could not
    /// be read: what is there is the routes alone.
    Routes { routes: Vec<SharedRoute>, partial: bool },
    Result(Box<SharedResult>),
}

#[derive(Debug, PartialEq)]
pub enum ShareError {
    /// Not a `.mar` at all.
    NotOurs,
    /// One, but damaged or forged.
    Damaged(String),
}

impl std::fmt::Display for ShareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShareError::NotOurs => write!(f, "not an Isomar route"),
            ShareError::Damaged(s) => write!(f, "damaged: {s}"),
        }
    }
}

/// A random id for a route or polar first shared: 128 bits in hex, from the standard library's random
/// hashing keys (seeded by the system), the time and a counter.
pub fn new_share_id() -> String {
    use std::hash::{BuildHasher, Hasher, RandomState};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let half = |k: u8| {
        let mut h = RandomState::new().build_hasher();
        h.write_u8(k);
        h.write_u128(now);
        h.write_u64(n);
        h.finish()
    };
    format!("{:016x}{:016x}", half(1), half(2))
}

// The manifest.

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: String,
    kind: String,
    version: u32,
    reader: u32,
    #[serde(default)]
    app: String,
    #[serde(default)]
    created: i64,
    #[serde(default)]
    routes: Vec<ManRoute>,
    #[serde(default)]
    result: Option<ManResult>,
}

#[derive(Serialize, Deserialize)]
struct PointJson {
    name: String,
    lat: f64,
    lon: f64,
    arrival_radius_nm: f64,
}

#[derive(Serialize, Deserialize)]
struct RouteJson {
    name: String,
    speed_kn: f64,
    departure: Option<(i64, u32)>,
    visible: bool,
    points: Vec<PointJson>,
}

impl RouteJson {
    fn of(r: &Route) -> RouteJson {
        RouteJson {
            name: r.name.clone(),
            speed_kn: r.speed_kn,
            departure: r.departure.map(bin::time_parts),
            visible: r.visible,
            points: r.points.iter().map(|p| PointJson { name: p.name.clone(), lat: p.pos.lat, lon: p.pos.lon, arrival_radius_nm: p.arrival_radius_nm }).collect(),
        }
    }

    fn route(&self) -> Result<Route, ShareError> {
        let bad = |s: &str| ShareError::Damaged(s.to_string());
        if self.points.len() > bin::MAX_POINTS {
            return Err(bad("too many points"));
        }
        let mut r = Route::new(cut(&self.name));
        r.speed_kn = if self.speed_kn.is_finite() { self.speed_kn.clamp(0.0, 100.0) } else { 5.0 };
        r.departure = match self.departure {
            Some((s, n)) => Some(bin::time_of(s, n).ok_or_else(|| bad("departure"))?),
            None => None,
        };
        r.visible = self.visible;
        for p in &self.points {
            if !(p.lat.is_finite() && p.lon.is_finite() && (-90.0..=90.0).contains(&p.lat) && (-540.0..=540.0).contains(&p.lon)) {
                return Err(bad("a point off the earth"));
            }
            let mut q = RoutePoint::new(cut(&p.name), LatLon::new(p.lat, p.lon));
            q.arrival_radius_nm = if p.arrival_radius_nm.is_finite() { p.arrival_radius_nm.clamp(0.0, 100.0) } else { q.arrival_radius_nm };
            r.points.push(q);
        }
        Ok(r)
    }
}

/// A name from a file, cut to a sensible length and without control characters.
fn cut(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(bin::MAX_NAME).collect()
}

#[derive(Serialize, Deserialize)]
struct ManPolar {
    name: String,
    #[serde(default)]
    builtin: Option<String>,
    #[serde(default)]
    share_id: Option<String>,
    entry: String,
}

#[derive(Serialize, Deserialize)]
struct ManRoute {
    share_id: String,
    route: RouteJson,
    #[serde(default)]
    plan: Option<String>,
    #[serde(default)]
    currents: Option<String>,
    #[serde(default)]
    ensemble: Option<serde_json::Value>,
    #[serde(default)]
    polar: Option<ManPolar>,
}

#[derive(Serialize, Deserialize)]
struct ManSearch {
    model: String,
    entry: String,
}

#[derive(Serialize, Deserialize)]
struct ManAlt {
    arrives: bool,
    colour: usize,
}

#[derive(Serialize, Deserialize)]
struct SettingsJson {
    step_minutes: f64,
    heading_step_deg: f64,
    max_deviation_deg: f64,
    performance: f64,
    motor_speed_kn: Option<f64>,
    motor_below_kn: f64,
    max_wind_kn: f64,
    max_wave_m: Option<f64>,
    arrival_nm: f64,
    max_hours: f64,
    cell_nm: f64,
    prune_closest: bool,
    behind_share: f64,
    allow_hold: bool,
}

impl SettingsJson {
    fn of(s: &Settings) -> SettingsJson {
        SettingsJson {
            step_minutes: s.step_minutes,
            heading_step_deg: s.heading_step_deg,
            max_deviation_deg: s.max_deviation_deg,
            performance: s.performance,
            motor_speed_kn: s.motor_speed_kn,
            motor_below_kn: s.motor_below_kn,
            max_wind_kn: s.max_wind_kn,
            max_wave_m: s.max_wave_m,
            arrival_nm: s.arrival_nm,
            max_hours: s.max_hours,
            cell_nm: s.cell_nm,
            prune_closest: s.prune == Prune::ClosestToDestination,
            behind_share: s.behind_share,
            allow_hold: s.allow_hold,
        }
    }

    fn settings(&self) -> Settings {
        Settings {
            step_minutes: self.step_minutes,
            heading_step_deg: self.heading_step_deg,
            max_deviation_deg: self.max_deviation_deg,
            performance: self.performance,
            motor_speed_kn: self.motor_speed_kn,
            motor_below_kn: self.motor_below_kn,
            max_wind_kn: self.max_wind_kn,
            max_wave_m: self.max_wave_m,
            arrival_nm: self.arrival_nm,
            max_hours: self.max_hours,
            cell_nm: self.cell_nm,
            prune: if self.prune_closest { Prune::ClosestToDestination } else { Prune::FarthestFromStart },
            behind_share: self.behind_share,
            allow_hold: self.allow_hold,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct CellJson {
    end: (i64, u32),
    hours: f64,
    arrives: bool,
    remaining_nm: f64,
    max_tws_kn: f64,
    motor_hours: f64,
    over_limit_hours: f64,
}

#[derive(Serialize, Deserialize)]
struct ManComparison {
    cells: Vec<Vec<CellJson>>,
    agree: bool,
}

#[derive(Serialize, Deserialize)]
struct ManResult {
    route: RouteJson,
    searches: Vec<ManSearch>,
    /// Whether the passage was routed on several models (the card's model rows).
    multi: bool,
    focused: usize,
    selected: usize,
    t: (i64, u32),
    end: (i64, u32),
    /// The bests (one per search when `multi`), then the alternatives, in `paths.bin`.
    paths: String,
    bests: Vec<bool>,
    alts: Vec<ManAlt>,
    #[serde(default)]
    currents_label: Option<String>,
    #[serde(default)]
    currents: Option<String>,
    area: [f64; 4],
    #[serde(default)]
    settings: Option<SettingsJson>,
    #[serde(default)]
    comparison: Option<ManComparison>,
    #[serde(default)]
    polar: Option<ManPolar>,
    forecasts: Vec<ManSearch>,
    #[serde(default)]
    land: Option<String>,
}

fn man_polar(p: &SharedPolar, entry: String) -> ManPolar {
    ManPolar { name: p.name.clone(), builtin: p.builtin.clone(), share_id: p.share_id.clone(), entry }
}

// Writing.

struct Zip {
    z: zip::ZipWriter<Cursor<Vec<u8>>>,
}

impl Zip {
    fn new() -> Zip {
        Zip { z: zip::ZipWriter::new(Cursor::new(Vec::new())) }
    }

    /// `bytes` as entry `name`: stored when they are gzip already, deflated otherwise.
    fn put(&mut self, name: &str, bytes: &[u8], stored: bool) -> std::io::Result<()> {
        let method = if stored { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated };
        let opts = zip::write::SimpleFileOptions::default().compression_method(method).large_file(bytes.len() as u64 >= u32::MAX as u64);
        self.z.start_file(name, opts).map_err(std::io::Error::other)?;
        self.z.write_all(bytes)
    }

    fn finish(self) -> std::io::Result<Vec<u8>> {
        Ok(self.z.finish().map_err(std::io::Error::other)?.into_inner())
    }
}

fn manifest(kind: &str, app: &str) -> Manifest {
    Manifest { format: FORMAT.into(), kind: kind.into(), version: VERSION, reader: READER, app: app.into(), created: Utc::now().timestamp(), routes: Vec::new(), result: None }
}

fn gpx_of(routes: Vec<Route>) -> String {
    super::gpx::write(&super::gpx::GpxDoc { waypoints: vec![], routes, tracks: vec![], warnings: vec![] })
}

/// A file of `routes`. `app` is the version writing it, for the manifest.
pub fn write_routes(routes: &[SharedRoute], app: &str) -> std::io::Result<Vec<u8>> {
    let mut m = manifest("routes", app);
    let mut entries: Vec<(String, Vec<u8>, bool)> = Vec::new();
    for (i, r) in routes.iter().enumerate() {
        let mut man = ManRoute { share_id: r.share_id.clone(), route: RouteJson::of(&r.route), plan: None, currents: None, ensemble: r.ensemble.clone(), polar: None };
        if let Some(p) = &r.plan {
            let name = format!("plans/{i}.bin");
            entries.push((name.clone(), p.clone(), true));
            man.plan = Some(name);
        }
        if let Some(c) = &r.currents {
            let name = format!("currents/{i}.bin");
            entries.push((name.clone(), c.clone(), true));
            man.currents = Some(name);
        }
        if let Some(p) = &r.polar {
            let name = format!("polars/{i}.csv");
            entries.push((name.clone(), p.polar.to_exact_text().into_bytes(), false));
            man.polar = Some(man_polar(p, name));
        }
        m.routes.push(man);
    }
    let mut z = Zip::new();
    z.put("manifest.json", &serde_json::to_vec_pretty(&m).map_err(std::io::Error::other)?, true)?;
    z.put("routes.gpx", gpx_of(routes.iter().map(|r| r.route.clone()).collect()).as_bytes(), false)?;
    for (name, bytes, stored) in entries {
        z.put(&name, &bytes, stored)?;
    }
    z.finish()
}

/// A file of a weather-route result.
pub fn write_result(r: &SharedResult, app: &str) -> std::io::Result<Vec<u8>> {
    let mut m = manifest("result", app);
    let mut entries: Vec<(String, Vec<u8>, bool)> = Vec::new();
    let searches = r
        .searches
        .iter()
        .enumerate()
        .map(|(i, (model, ex))| {
            let name = format!("searches/{i}.bin");
            entries.push((name.clone(), search::encode(ex), true));
            ManSearch { model: model.id().into(), entry: name }
        })
        .collect();
    let forecasts = r
        .forecasts
        .iter()
        .enumerate()
        .map(|(i, (model, st))| {
            let name = format!("forecasts/{i}.bin");
            entries.push((name.clone(), crate::weather::wire::encode(st), true));
            ManSearch { model: model.id().into(), entry: name }
        })
        .collect();
    let paths: Vec<&[crate::routing::isochrone::Node]> = r.bests.iter().map(|a| a.path.as_slice()).chain(r.alts.iter().map(|(a, _)| a.path.as_slice())).collect();
    entries.push(("paths.bin".into(), search::encode_paths(&paths), true));
    let land = r.land.as_ref().map(|l| {
        entries.push(("land.bin".into(), parts::encode_land(l), true));
        "land.bin".to_string()
    });
    let currents = r.currents.as_ref().map(|c| {
        entries.push(("currents/0.bin".into(), parts::encode_currents(c), true));
        "currents/0.bin".to_string()
    });
    let polar = r.polar.as_ref().map(|p| {
        entries.push(("polars/0.csv".into(), p.polar.to_exact_text().into_bytes(), false));
        man_polar(p, "polars/0.csv".into())
    });
    let cell = |c: &Cell| CellJson { end: bin::time_parts(c.end), hours: c.hours, arrives: c.arrives, remaining_nm: c.remaining_nm, max_tws_kn: c.max_tws_kn, motor_hours: c.motor_hours, over_limit_hours: c.over_limit_hours };
    m.result = Some(ManResult {
        route: RouteJson::of(&r.route),
        searches,
        multi: !r.bests.is_empty(),
        focused: r.focused,
        selected: r.selected,
        t: bin::time_parts(r.t),
        end: bin::time_parts(r.end),
        paths: "paths.bin".into(),
        bests: r.bests.iter().map(|a| a.arrives).collect(),
        alts: r.alts.iter().map(|(a, c)| ManAlt { arrives: a.arrives, colour: *c }).collect(),
        currents_label: r.currents_label.clone(),
        currents,
        area: [r.area.min_lon, r.area.min_lat, r.area.max_lon, r.area.max_lat],
        settings: r.settings.as_ref().map(SettingsJson::of),
        comparison: r.comparison.as_ref().map(|(c, agree)| ManComparison { cells: c.cells.iter().map(|row| row.iter().map(cell).collect()).collect(), agree: *agree }),
        polar,
        forecasts,
        land,
    });
    // For another plotter, or a reader too old for the rest: the route asked for and each way found.
    let mut gpx = vec![r.route.clone()];
    let named = |name: String, a: &Alternative| {
        let mut route = Route::new(name);
        route.points = a.path.iter().map(|n| RoutePoint::new(String::new(), n.pos)).collect();
        route.name_points();
        route
    };
    for (i, (model, _)) in r.searches.iter().enumerate() {
        if let Some(b) = r.bests.get(i) {
            gpx.push(named(format!("{} ({})", r.route.name, model.label()), b));
        }
    }
    for (k, (a, _)) in r.alts.iter().enumerate() {
        gpx.push(named(format!("{} ({})", r.route.name, k + 1), a));
    }
    let mut z = Zip::new();
    z.put("manifest.json", &serde_json::to_vec_pretty(&m).map_err(std::io::Error::other)?, true)?;
    z.put("routes.gpx", gpx_of(gpx).as_bytes(), false)?;
    for (name, bytes, stored) in entries {
        z.put(&name, &bytes, stored)?;
    }
    z.finish()
}

// Reading.

/// The entry names a manifest may give: never a path of the reader's.
fn allowed(name: &str) -> bool {
    if matches!(name, "paths.bin" | "land.bin") {
        return true;
    }
    let Some((dir, file)) = name.split_once('/') else { return false };
    let Some((n, ext)) = file.split_once('.') else { return false };
    matches!((dir, ext), ("plans" | "searches" | "forecasts" | "currents", "bin") | ("polars", "csv")) && !n.is_empty() && n.len() <= 4 && n.bytes().all(|b| b.is_ascii_digit())
}

struct Archive<'a> {
    z: zip::ZipArchive<Cursor<&'a [u8]>>,
}

impl<'a> Archive<'a> {
    fn entry(&mut self, name: &str, max: u64) -> Result<Vec<u8>, ShareError> {
        let damaged = |s: String| ShareError::Damaged(s);
        if name != "manifest.json" && name != "routes.gpx" && !allowed(name) {
            return Err(damaged(format!("an entry named {name:?}")));
        }
        let f = self.z.by_name(name).map_err(|_| damaged(format!("no {name}")))?;
        let mut out = Vec::new();
        f.take(max + 1).read_to_end(&mut out).map_err(|e| damaged(format!("{name}: {e}")))?;
        if out.len() as u64 > max {
            return Err(damaged(format!("{name} is too big")));
        }
        Ok(out)
    }
}

fn read_polar(a: &mut Archive, p: &ManPolar) -> Result<SharedPolar, ShareError> {
    let text = String::from_utf8(a.entry(&p.entry, bin::MAX_JSON)?).map_err(|_| ShareError::Damaged("polar".into()))?;
    let polar = Polar::parse(&text).map_err(|e| ShareError::Damaged(format!("polar: {e:?}")))?;
    if polar.tws.len() > 200 || polar.twa.len() > 400 || polar.speeds.iter().flatten().any(|v| !v.is_finite()) {
        return Err(ShareError::Damaged("polar".into()));
    }
    let id = |s: &Option<String>| s.as_ref().map(|x| cut(x)).filter(|x| !x.is_empty() && x.len() <= 64 && x.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    Ok(SharedPolar { name: cut(&p.name), builtin: id(&p.builtin), share_id: id(&p.share_id), polar })
}

/// The routes of `routes.gpx`, for a file this version cannot read further.
fn gpx_routes(a: &mut Archive) -> Result<Vec<SharedRoute>, ShareError> {
    let bytes = a.entry("routes.gpx", bin::MAX_GPX)?;
    let text = String::from_utf8(bytes).map_err(|_| ShareError::Damaged("routes.gpx".into()))?;
    let doc = super::gpx::parse(&text).map_err(ShareError::Damaged)?;
    Ok(doc.routes.into_iter().take(bin::MAX_ROUTES).map(|mut r| {
        r.id = 0;
        r.points.truncate(bin::MAX_POINTS);
        SharedRoute { route: r, share_id: new_share_id(), plan: None, currents: None, ensemble: None, polar: None }
    }).collect())
}

/// Whether `bytes` look like a `.mar` (a zip whose first entry is the manifest), without reading it.
pub fn looks_like(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") && bytes.get(30..43) == Some(b"manifest.json".as_slice())
}

/// What a `.mar` holds.
pub fn read(bytes: &[u8]) -> Result<Shared, ShareError> {
    if bytes.len() as u64 > bin::MAX_FILE {
        return Err(ShareError::Damaged("the file is too big".into()));
    }
    let z = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| ShareError::NotOurs)?;
    let mut a = Archive { z };
    let m: Manifest = serde_json::from_slice(&a.entry("manifest.json", bin::MAX_JSON).map_err(|_| ShareError::NotOurs)?).map_err(|_| ShareError::NotOurs)?;
    if m.format != FORMAT {
        return Err(ShareError::NotOurs);
    }
    if m.reader > VERSION {
        return Ok(Shared::Routes { routes: gpx_routes(&mut a)?, partial: true });
    }
    match m.kind.as_str() {
        "routes" => read_routes(&mut a, m),
        "result" => match read_result(&mut a, &m) {
            Ok(r) => Ok(Shared::Result(Box::new(r))),
            // A result that cannot all be read is never shown as if it were whole: its routes only.
            Err(e) => {
                crate::log!("share: the result cannot be read ({e}); its routes only");
                Ok(Shared::Routes { routes: gpx_routes(&mut a)?, partial: true })
            }
        },
        _ => Ok(Shared::Routes { routes: gpx_routes(&mut a)?, partial: true }),
    }
}

fn read_routes(a: &mut Archive, m: Manifest) -> Result<Shared, ShareError> {
    if m.routes.len() > bin::MAX_ROUTES {
        return Err(ShareError::Damaged("too many routes".into()));
    }
    let mut partial = false;
    let mut out = Vec::new();
    for r in m.routes {
        let route = r.route.route()?;
        let share_id = cut(&r.share_id);
        if share_id.is_empty() || share_id.len() > 64 {
            return Err(ShareError::Damaged("share id".into()));
        }
        // A part that cannot be read is dropped and said, never half-used.
        let plan = match &r.plan {
            Some(e) => {
                let b = a.entry(e, bin::MAX_FILE)?;
                if RoutePlan::decode(&b).is_some() {
                    Some(b)
                } else {
                    partial = true;
                    None
                }
            }
            None => None,
        };
        let currents = match &r.currents {
            Some(e) => {
                let b = a.entry(e, bin::MAX_FILE)?;
                if parts::decode_currents(&b).is_some() {
                    Some(b)
                } else {
                    partial = true;
                    None
                }
            }
            None => None,
        };
        let polar = match &r.polar {
            Some(p) => Some(read_polar(a, p)?),
            None => None,
        };
        let ensemble = r.ensemble.filter(|v| v.to_string().len() < 64 * 1024);
        out.push(SharedRoute { route, share_id, plan, currents, ensemble, polar });
    }
    Ok(Shared::Routes { routes: out, partial })
}

fn read_result(a: &mut Archive, m: &Manifest) -> Result<SharedResult, ShareError> {
    let bad = |s: &str| ShareError::Damaged(s.to_string());
    let r = m.result.as_ref().ok_or_else(|| bad("no result"))?;
    if r.searches.is_empty() || r.searches.len() > bin::MAX_SEARCHES || r.forecasts.len() > 2 * bin::MAX_SEARCHES {
        return Err(bad("searches"));
    }
    let mut searches = Vec::new();
    for s in &r.searches {
        let model = Source::from_id(&s.model).ok_or_else(|| bad("a model this version does not know"))?;
        let ex = search::decode(&a.entry(&s.entry, bin::MAX_FILE)?).ok_or_else(|| bad("search"))?;
        searches.push((model, ex));
    }
    if r.focused >= searches.len() {
        return Err(bad("focus"));
    }
    let mut forecasts = Vec::new();
    for f in &r.forecasts {
        let model = Source::from_id(&f.model).ok_or_else(|| bad("a model this version does not know"))?;
        forecasts.push((model, crate::weather::wire::decode(&a.entry(&f.entry, bin::MAX_FILE)?).ok_or_else(|| bad("forecast"))?));
    }
    let mut paths = search::decode_paths(&a.entry(&r.paths, bin::MAX_FILE)?).ok_or_else(|| bad("paths"))?.into_iter();
    if paths.len() != r.bests.len() + r.alts.len() || (r.multi && r.bests.len() != searches.len()) || (!r.multi && !r.bests.is_empty()) {
        return Err(bad("paths"));
    }
    if paths.clone().any(|p| p.is_empty()) {
        return Err(bad("an empty path"));
    }
    let dest = searches[r.focused].1.dest;
    let bests: Vec<Alternative> = r.bests.iter().zip(&searches).map(|(arrives, (_, ex))| Alternative::new(paths.next().expect("counted"), ex.dest, *arrives)).collect();
    let alts: Vec<(Alternative, usize)> = r.alts.iter().map(|x| (Alternative::new(paths.next().expect("counted"), dest, x.arrives), x.colour.min(64))).collect();
    let currents = match &r.currents {
        Some(e) => Some(parts::decode_currents(&a.entry(e, bin::MAX_FILE)?).ok_or_else(|| bad("currents"))?),
        None => None,
    };
    let land = match &r.land {
        Some(e) => Some(parts::decode_land(&a.entry(e, bin::MAX_FILE)?).ok_or_else(|| bad("land"))?),
        None => None,
    };
    let polar = match &r.polar {
        Some(p) => Some(read_polar(a, p)?),
        None => None,
    };
    let comparison = match &r.comparison {
        Some(c) => {
            if c.cells.len() != searches.len() || c.cells.iter().any(|row| row.len() != searches.len()) {
                return Err(bad("cross-check"));
            }
            let cells = c
                .cells
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|x| Some(Cell { end: bin::time_of(x.end.0, x.end.1)?, hours: x.hours, arrives: x.arrives, remaining_nm: x.remaining_nm, max_tws_kn: x.max_tws_kn, motor_hours: x.motor_hours, over_limit_hours: x.over_limit_hours }))
                        .collect::<Option<Vec<_>>>()
                })
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| bad("cross-check"))?;
            Some((CrossCheck { cells }, c.agree))
        }
        None => None,
    };
    let [min_lon, min_lat, max_lon, max_lat] = r.area;
    if ![min_lon, min_lat, max_lon, max_lat].iter().all(|v| v.is_finite()) {
        return Err(bad("area"));
    }
    Ok(SharedResult {
        route: r.route.route()?,
        searches,
        bests,
        focused: r.focused,
        selected: r.selected.min(alts.len().saturating_sub(1)),
        alts,
        t: bin::time_of(r.t.0, r.t.1).ok_or_else(|| bad("clock"))?,
        end: bin::time_of(r.end.0, r.end.1).ok_or_else(|| bad("clock"))?,
        currents_label: r.currents_label.as_deref().map(cut),
        currents,
        area: Bounds { min_lon, min_lat, max_lon, max_lat },
        settings: r.settings.as_ref().map(SettingsJson::settings),
        comparison,
        polar,
        forecasts,
        land,
    })
}

#[cfg(test)]
mod tests;
