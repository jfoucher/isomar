use super::*;
use crate::chart::grid::Grid;
use crate::routing::isochrone::Node;
use crate::routing::land::RasterLand;
use crate::weather::model::{Field, Param};
use chrono::{Duration, TimeZone};

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 6, 1, 6, 0, 0).unwrap()
}

fn forecast() -> WeatherStore {
    let mut s = WeatherStore::new();
    for h in (0..=12).step_by(3) {
        for (p, v) in [(Param::WindU, 3.0f32), (Param::WindV, -4.0)] {
            let data = (0..100).map(|i| v + i as f32 / 7.0).collect();
            s.add(Field { param: p, time: t0() + Duration::hours(h), run: Some(t0()), grid: Grid { ncols: 10, nrows: 10, xll: -8.0, yll: 44.0, dx: 0.5, dy: 0.5, data } });
        }
    }
    s
}

fn route() -> Route {
    let mut r = Route::new("Belle-Île");
    r.points = vec![RoutePoint::new("A", LatLon::new(47.123456789123, -3.0 / 7.0)), RoutePoint::new("B", LatLon::new(47.3, -3.1))];
    r.departure = Some(t0());
    r.speed_kn = 5.0 / 3.0;
    r
}

fn polar() -> SharedPolar {
    let mut p = crate::routing::library::original("medium-cruiser").unwrap();
    p.speeds[3][4] = 1.0 / 3.0;
    SharedPolar { name: "First 31.7".into(), builtin: None, share_id: Some("abc".into()), polar: p }
}

fn plan() -> RoutePlan {
    let nodes: Vec<Node> = (0..5).map(search::tests::node).collect();
    let pts: Vec<LatLon> = route().points.iter().map(|p| p.pos).collect();
    RoutePlan::new(nodes[0].time, nodes[4].pos, true, nodes, pts, &forecast())
}

fn shared_route() -> SharedRoute {
    let currents = CurrentField::of([(crate::currents::CurrentSource::Ibi, currents_store())], []);
    SharedRoute { route: route(), share_id: "r1".into(), plan: Some(plan().encode()), currents: Some(parts::encode_currents(&currents)), ensemble: Some(serde_json::json!({ "members": 31 })), polar: Some(polar()) }
}

fn currents_store() -> WeatherStore {
    let mut s = WeatherStore::new();
    for (p, v) in [(Param::CurrentU, 0.3f32), (Param::CurrentV, 0.1)] {
        s.add(Field { param: p, time: t0(), run: Some(t0()), grid: Grid { ncols: 3, nrows: 3, xll: -4.0, yll: 47.0, dx: 0.25, dy: 0.25, data: vec![v; 9] } });
    }
    s
}

#[test]
fn routes_come_back_to_the_bit() {
    let bytes = write_routes(&[shared_route()], "test").unwrap();
    assert!(looks_like(&bytes), "the manifest is first, at byte 30");
    let Ok(Shared::Routes { routes, partial }) = read(&bytes) else { panic!("routes") };
    assert!(!partial);
    let (a, b) = (&shared_route(), &routes[0]);
    assert_eq!(b.route, a.route, "points, speed and departure exact");
    assert_eq!(b.share_id, "r1");
    assert_eq!(b.plan, a.plan, "the plan's bytes unchanged");
    assert_eq!(b.currents, a.currents);
    assert_eq!(b.ensemble, a.ensemble);
    assert_eq!(b.polar, a.polar, "the polar to the bit");
    let p = RoutePlan::decode(b.plan.as_ref().unwrap()).unwrap();
    assert!(p.matches(&b.route.points.iter().map(|x| x.pos).collect::<Vec<_>>()), "not edited on arrival");
}

#[test]
fn a_route_without_a_plan_travels_too() {
    let r = SharedRoute { route: route(), share_id: "x".into(), plan: None, currents: None, ensemble: None, polar: None };
    let Ok(Shared::Routes { routes, .. }) = read(&write_routes(&[r], "test").unwrap()) else { panic!() };
    assert_eq!(routes[0].route, route());
    assert!(routes[0].plan.is_none());
}

fn result() -> SharedResult {
    let ex = search::tests::exploration(true);
    let ex2 = search::tests::exploration(false);
    let best = |ex: &Exploration| crate::routing::alternatives::best(ex).unwrap();
    let base = RasterLand::from_cells(Bounds { min_lon: -8.0, min_lat: 44.0, max_lon: -3.0, max_lat: 49.0 }, 0.5, 10, 10, (0..100).map(|i| i % 9 == 0).collect()).unwrap();
    SharedResult {
        route: route(),
        bests: vec![best(&ex), best(&ex2)],
        alts: vec![(crate::routing::alternatives::to_node(&ex, 4), 2)],
        searches: vec![(Source::Gfs, ex), (Source::Ifs, ex2)],
        focused: 1,
        selected: 0,
        t: t0() + Duration::minutes(97),
        end: t0() + Duration::hours(5),
        currents_label: Some("Copernicus IBI".into()),
        currents: Some(CurrentField::of([(crate::currents::CurrentSource::Ibi, currents_store())], [])),
        area: Bounds { min_lon: -8.0, min_lat: 44.0, max_lon: -3.0, max_lat: 49.0 },
        settings: Some(crate::routing::passage::settings_for_distance(120.0)),
        comparison: Some((CrossCheck { cells: vec![vec![Cell { end: t0(), hours: 1.0 / 3.0, arrives: true, remaining_nm: 0.0, max_tws_kn: 20.0, motor_hours: 0.0, over_limit_hours: 0.0 }; 2]; 2] }, true)),
        polar: Some(polar()),
        forecasts: vec![(Source::Gfs, forecast()), (Source::Ifs, forecast())],
        land: Some(DetailedLand::new(base, vec![])),
    }
}

#[test]
fn a_result_comes_back_whole() {
    let r = result();
    let bytes = write_result(&r, "test").unwrap();
    let Ok(Shared::Result(b)) = read(&bytes) else { panic!("a result") };
    assert_eq!(b.route, r.route);
    assert_eq!(b.searches.len(), 2);
    assert_eq!((b.focused, b.selected, b.t, b.end), (r.focused, r.selected, r.t, r.end));
    for (x, y) in r.bests.iter().zip(&b.bests) {
        assert_eq!((x.distance_nm.to_bits(), x.end, x.arrives, x.path.len()), (y.distance_nm.to_bits(), y.end, y.arrives, y.path.len()));
    }
    assert_eq!(b.alts.len(), 1);
    assert_eq!(b.alts[0].1, 2);
    assert_eq!(b.alts[0].0.distance_nm.to_bits(), r.alts[0].0.distance_nm.to_bits());
    assert_eq!(b.comparison.as_ref().unwrap().0.cells, r.comparison.as_ref().unwrap().0.cells);
    let (s1, s2) = (r.settings.as_ref().unwrap(), b.settings.as_ref().unwrap());
    assert_eq!((s1.step_minutes, s1.cell_nm, s1.prune, s1.allow_hold), (s2.step_minutes, s2.cell_nm, s2.prune, s2.allow_hold));
    assert_eq!(b.polar, r.polar);
    assert_eq!(b.currents_label, r.currents_label);
    assert_eq!(b.forecasts.len(), 2);
    let p = LatLon::new(46.1, -6.3);
    assert_eq!(b.forecasts[1].1.wind(p.lat, p.lon, t0() + Duration::hours(2)), forecast().wind(p.lat, p.lon, t0() + Duration::hours(2)));
    assert_eq!(b.land.as_ref().unwrap().base.parts().4, r.land.as_ref().unwrap().base.parts().4);
    assert_eq!(b.currents.as_ref().unwrap().sample(&LatLon::new(47.2, -3.8), t0()), r.currents.as_ref().unwrap().sample(&LatLon::new(47.2, -3.8), t0()));
}

/// A `.mar` with the manifest given and the other entries named.
fn zip_with(manifest: &serde_json::Value, entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = Zip::new();
    z.put("manifest.json", &serde_json::to_vec(manifest).unwrap(), true).unwrap();
    for (n, b) in entries {
        z.put(n, b, false).unwrap();
    }
    z.finish().unwrap()
}

/// The same file with its manifest changed by `f`.
fn rezip(bytes: &[u8], f: impl Fn(&str) -> String) -> Vec<u8> {
    let mut a = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut z = Zip::new();
    for i in 0..a.len() {
        let mut e = a.by_index(i).unwrap();
        let name = e.name().unwrap().to_string();
        let mut b = Vec::new();
        e.read_to_end(&mut b).unwrap();
        if name == "manifest.json" {
            b = f(&String::from_utf8(b).unwrap()).into_bytes();
        }
        z.put(&name, &b, true).unwrap();
    }
    z.finish().unwrap()
}

#[test]
fn a_newer_file_is_read_as_its_routes() {
    let gpx = gpx_of(vec![route()]);
    let m = serde_json::json!({ "format": "isomar", "kind": "routes", "version": 7, "reader": 5, "routes": [] });
    let Ok(Shared::Routes { routes, partial }) = read(&zip_with(&m, &[("routes.gpx", gpx.as_bytes())])) else { panic!() };
    assert!(partial);
    assert_eq!(routes[0].route.name, "Belle-Île");
    assert_eq!(routes[0].route.points.len(), 2);
}

#[test]
fn a_result_that_cannot_be_read_falls_back_to_its_routes() {
    // A model a later version added.
    let bytes = rezip(&write_result(&result(), "test").unwrap(), |m| m.replace("\"ifs\"", "\"xyz\""));
    match read(&bytes) {
        Ok(Shared::Routes { routes, partial }) => assert!(partial && routes.len() >= 3, "{}", routes.len()),
        _ => panic!("routes"),
    }
}

#[test]
fn hostile_files_are_refused() {
    assert_eq!(read(b"random bytes").err(), Some(ShareError::NotOurs));
    assert!(!looks_like(b"PK\x03\x04 nothing"));
    // Not ours: a zip without our manifest.
    let mut z = Zip::new();
    z.put("hello.txt", b"hi", false).unwrap();
    assert_eq!(read(&z.finish().unwrap()).err(), Some(ShareError::NotOurs));
    // An entry named outside the file's own.
    let mut m = serde_json::json!({ "format": "isomar", "kind": "routes", "version": 1, "reader": 1, "routes": [] });
    m["routes"] = serde_json::json!([{ "share_id": "a", "route": { "name": "x", "speed_kn": 5.0, "departure": null, "visible": true, "points": [] }, "plan": "../../etc/passwd" }]);
    assert!(matches!(read(&zip_with(&m, &[])), Err(ShareError::Damaged(_))));
    // A zip bomb in the manifest's place.
    let mut z = Zip::new();
    let mut bomb = br#"{"format":"isomar","kind":"routes","version":1,"reader":1,"app":""#.to_vec();
    bomb.extend(vec![b' '; 8 * 1024 * 1024]);
    bomb.extend(br#""}"#);
    z.put("manifest.json", &bomb, false).unwrap();
    assert_eq!(read(&z.finish().unwrap()).err(), Some(ShareError::NotOurs), "too big a manifest");
    // A point off the earth.
    m["routes"] = serde_json::json!([{ "share_id": "a", "route": { "name": "x", "speed_kn": 5.0, "departure": null, "visible": true, "points": [{ "name": "p", "lat": 91.0, "lon": 0.0, "arrival_radius_nm": 0.1 }] } }]);
    assert!(matches!(read(&zip_with(&m, &[])), Err(ShareError::Damaged(_))));
    // Truncated anywhere: refused or read whole, never a panic.
    let full = write_result(&result(), "test").unwrap();
    for cut in (0..full.len()).step_by(full.len() / 40 + 1) {
        let _ = read(&full[..cut]);
    }
    // A damaged plan is dropped and said.
    let mut r = shared_route();
    r.plan = Some(b"not a plan".to_vec());
    let Ok(Shared::Routes { routes, partial }) = read(&write_routes(&[r], "t").unwrap()) else { panic!() };
    assert!(partial && routes[0].plan.is_none());
}

#[test]
fn share_ids_differ() {
    let a = new_share_id();
    assert_eq!(a.len(), 32);
    assert_ne!(a, new_share_id());
}
