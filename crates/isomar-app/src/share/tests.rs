//! Two apps, one sending and one receiving: what each shows must be the same (decision 3 of
//! `design/route-sharing.md`). These catch a page or card that reads something from the device rather
//! than from the file.

use super::*;
use crate::aidinfo::Description;
use crate::core::chart::grid::Grid;
use crate::core::config::{Settings, ViewState};
use crate::core::geo::LatLon;
use crate::core::nav::model::{Route, RoutePoint};
use crate::core::nav::store::NavStore;
use crate::core::routing::isochrone::{self, Bounded};
use crate::core::routing::land::{DetailedLand, RasterLand};
use crate::core::routing::plan::RoutePlan;
use crate::core::session::Session;
use crate::core::weather::model::{Field, Param};
use crate::core::weather::source::Source;
use crate::core::weather::store::WeatherStore;
use crate::shell::{Dialog, Menu, Shell};
use chrono::TimeZone;
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;

fn block_on<T>(f: impl Future<Output = T>) -> T {
    use std::task::{Context, Poll, Wake, Waker};
    struct Thread(std::thread::Thread);
    impl Wake for Thread {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Thread(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = Box::pin(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}

/// A shell that answers every question the same way and remembers the files it was given.
#[derive(Default)]
struct Spy {
    answer: Cell<bool>,
    asked: RefCell<Vec<String>>,
    files: RefCell<Vec<String>>,
}

impl Shell for Spy {
    fn toast(&self, _: &str) {}
    fn show_error(&self, h: &str, d: &str) {
        panic!("an error: {h}: {d}");
    }
    fn sound(&self, _: crate::shell::Sound) {}
    fn confirm(&self, h: &str, _: &str, _: &str, _: bool) -> Pin<Box<dyn Future<Output = bool>>> {
        self.asked.borrow_mut().push(h.to_string());
        let a = self.answer.get();
        Box::pin(async move { a })
    }
    fn context_menu(&self, _: Menu, _: f64, _: f64) {}
    fn object_info(&self, _: &Description, _: f64, _: f64) {}
    fn open(&self, _: Dialog) {}
    fn share_file(&self, path: &str, _: Option<&str>) {
        self.files.borrow_mut().push(path.to_string());
    }
}

fn app() -> Rc<AppState> {
    let canvas = crate::engine::Engine::new(ViewState { lat: 47.5, lon: -4.0, zoom: 8.0 }, crate::palette::Mode::Day);
    AppState::new(canvas, Session::new(NavStore::open_memory().unwrap()).unwrap(), Settings::default())
}

fn lib() -> (tempfile::TempDir, Library) {
    let d = tempfile::tempdir().unwrap();
    let l = Library::new(d.path().join("polars"));
    (d, l)
}

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 6, 1, 6, 0, 0).unwrap()
}

fn area() -> Bounds {
    Bounds { min_lon: -6.0, min_lat: 46.5, max_lon: -2.5, max_lat: 48.5 }
}

/// A wind over the passage from `from` degrees, stronger to the south: each model a different one.
fn forecast(from: f64, kn: f64) -> WeatherStore {
    let mut s = WeatherStore::new();
    let (ncols, nrows) = (40, 30);
    for h in 0..=48 {
        let (mut u, mut v) = (Vec::new(), Vec::new());
        for r in 0..nrows {
            for c in 0..ncols {
                let speed = (kn + r as f64 * 0.2 + h as f64 * 0.05 + c as f64 * 0.03) * 0.514;
                let dir = (from + h as f64 * 1.5).to_radians();
                u.push((-speed * dir.sin()) as f32);
                v.push((-speed * dir.cos()) as f32);
            }
        }
        for (p, data) in [(Param::WindU, u), (Param::WindV, v)] {
            s.add(Field { param: p, time: t0() + Duration::hours(h), run: Some(t0()), grid: Grid { ncols, nrows, xll: -8.0, yll: 45.0, dx: 0.15, dy: 0.15, data } });
        }
    }
    s
}

fn passage() -> Route {
    let mut r = Route::new("Belle-Île");
    r.points = vec![RoutePoint::new("Start", LatLon::new(47.6, -5.2)), RoutePoint::new("End", LatLon::new(47.2, -3.3))];
    r.departure = Some(t0());
    r
}

fn land() -> DetailedLand {
    let a = area();
    let (cols, rows) = (70, 40);
    // An island in the way.
    let cells = (0..cols * rows).map(|i| (30..36).contains(&(i % cols)) && (18..22).contains(&(i / cols))).collect();
    DetailedLand::new(RasterLand::from_cells(a, 0.05, cols, rows, cells).unwrap(), vec![])
}

fn currents() -> CurrentField {
    let mut s = WeatherStore::new();
    for h in 0..30 {
        for (p, v) in [(Param::CurrentU, 0.4f32), (Param::CurrentV, -0.2)] {
            let data = (0..400).map(|i| v * (1.0 + (i % 20) as f32 / 20.0) * (1.0 + h as f32 / 30.0)).collect();
            s.add(Field { param: p, time: t0() + Duration::hours(h), run: Some(t0()), grid: Grid { ncols: 20, nrows: 20, xll: -5.5, yll: 46.8, dx: 0.1, dy: 0.1, data } });
        }
    }
    CurrentField::of([(crate::core::currents::CurrentSource::Ibi, s)], [])
}

/// Sends `bytes` to `b`: what `open_file` does once it has read them.
fn receive(b: &Rc<AppState>, lib: &Library, bytes: &[u8]) {
    match share::read(bytes).expect("a .mar") {
        Shared::Routes { routes, partial } => {
            assert!(!partial);
            block_on(receive_routes(b, lib, routes, partial));
        }
        Shared::Result(r) => block_on(open_result(b, lib, *r)),
    }
}

// Routes.

/// A weather route saved on `a`, with its plan, polar, current and ensemble check.
fn saved_route(a: &Rc<AppState>, polar_id: &str, polar: &Polar) -> i64 {
    let mut r = Route::new("Weather route: Belle-Île");
    let nodes: Vec<isochrone::Node> = (0..8)
        .map(|i| isochrone::Node {
            pos: LatLon::new(47.6 - i as f64 * 0.05, -5.2 + i as f64 * 0.25),
            time: t0() + Duration::minutes(97 * i),
            cog: 110.0 + i as f64 / 3.0,
            sog_kn: 6.0 + i as f64 / 7.0,
            heading: 112.0,
            tws_kn: 15.0 + i as f64 / 9.0,
            twd: 300.0,
            motoring: i == 3,
            current: (0.3, -0.1),
        })
        .collect();
    r.points = nodes.iter().map(|n| RoutePoint::new("", n.pos)).collect();
    r.departure = Some(t0());
    let r = a.session.borrow_mut().save_route(&r).unwrap();
    let mut plan = RoutePlan::new(t0(), nodes[7].pos, true, nodes, r.points.iter().map(|p| p.pos).collect(), &forecast(250.0, 14.0));
    plan.source = Some(Source::Gfs);
    a.session.borrow_mut().save_plan(r.id, &plan).unwrap();
    keep_with_route(a, r.id, &SavedWith { polar: Some(Arc::new(polar.clone())), polar_id: Some(polar_id.into()), currents: Some(Arc::new(currents())) });
    let check = crate::flows::ensemble::Check {
        points: r.points.iter().map(|p| p.pos).collect(),
        depart: t0(),
        run: t0(),
        limit_kn: 30.0,
        spread: crate::core::routing::ensemble::Spread { members: 31, arrived: 29, p10: Some(t0() + Duration::hours(10)), p50: Some(t0() + Duration::hours(11)), p90: Some(t0() + Duration::hours(13)), over_limit: 2, max_wind_p50: 18.5, max_wind_p90: 24.25, motor_p50: 0.5 },
    };
    keep_ensemble(a, r.id, &check);
    r.id
}

fn route_bytes(a: &Rc<AppState>, lib: &Library, id: i64) -> Vec<u8> {
    share::write_routes(&[route_parts(a, lib, id).unwrap()], "test").unwrap()
}

#[test]
fn a_shared_route_shows_the_same_on_both_devices() {
    let (a, b) = (app(), app());
    let (_d, la) = lib();
    let (_e, lb) = lib();
    let polar = crate::core::routing::library::original("medium-cruiser").unwrap();
    let id = saved_route(&a, "medium-cruiser", &polar);
    receive(&b, &lb, &route_bytes(&a, &la, id));
    let bid = b.session.borrow().routes.last().unwrap().id;
    let (ra, rb) = (a.session.borrow().routes[0].clone(), b.session.borrow().routes[0].clone());
    assert_eq!(Route { id: 0, ..ra }, Route { id: 0, ..rb }, "the route to the bit");
    let (mut ia, mut ib) = (crate::vm::plan::info(&a, id).unwrap(), crate::vm::plan::info(&b, bid).unwrap());
    assert!(ia.received.is_empty() && ib.received.starts_with("Received"), "{}", ib.received);
    (ia.received, ib.received) = (String::new(), String::new());
    assert_eq!(ia, ib, "the route page");
    assert!(!ib.edited);
    assert_eq!(crate::vm::plan::stats(&a, id), crate::vm::plan::stats(&b, bid), "its statistics");
    assert_eq!(crate::flows::ensemble::lines(&a, id), crate::flows::ensemble::lines(&b, bid), "its ensemble check");
    assert!(!crate::flows::ensemble::lines(&b, bid).is_empty());
    let (ca, cb) = (kept_currents(&a, id).unwrap(), kept_currents(&b, bid).unwrap());
    for m in [0, 45, 200] {
        let p = LatLon::new(47.3, -4.9);
        assert_eq!(ca.sample(&p, t0() + Duration::minutes(m)), cb.sample(&p, t0() + Duration::minutes(m)));
    }
    // Played back in the stream it was planned in, on both.
    for app in [&a, &b] {
        let rid = app.session.borrow().routes[0].id;
        assert!(crate::router::replay(app, rid));
        assert!(app.weather.borrow().currents.showing_shared());
        crate::router::close(app);
        assert!(!app.weather.borrow().currents.showing_shared(), "and what is loaded again after");
    }
    // An unchanged built-in polar is the receiver's own: nothing is added.
    assert!(lb.list().iter().all(|e| e.builtin && !e.modified));
}

#[test]
fn a_route_received_again_replaces_it_or_both_are_kept() {
    let (a, b) = (app(), app());
    let (_d, la) = lib();
    let (_e, lb) = lib();
    let polar = crate::core::routing::library::original("small-cruiser").unwrap();
    let id = saved_route(&a, "small-cruiser", &polar);
    let bytes = route_bytes(&a, &la, id);
    receive(&b, &lb, &bytes);
    let spy = Rc::new(Spy::default());
    b.set_shell(spy.clone());
    spy.answer.set(true);
    receive(&b, &lb, &bytes);
    assert_eq!(b.session.borrow().routes.len(), 1, "replaced");
    assert_eq!(spy.asked.borrow().len(), 1);
    spy.answer.set(false);
    receive(&b, &lb, &bytes);
    assert_eq!(b.session.borrow().routes.len(), 2, "both kept");
    let s = b.session.borrow();
    let ids: Vec<Option<String>> = s.routes.iter().map(|r| s.store.share_id(r.id).unwrap()).collect();
    assert_ne!(ids[0], ids[1], "the copy kept gets an id of its own");
}

#[test]
fn a_received_polar_joins_the_library_once() {
    let (a, b) = (app(), app());
    let (_d, la) = lib();
    let (_e, lb) = lib();
    let mut p = crate::core::routing::library::original("cruiser-racer").unwrap();
    p.speeds[5][5] += 0.37;
    let pid = la.save_as("First 31.7", &p).unwrap();
    let id = saved_route(&a, &pid, &p);
    receive(&b, &lb, &route_bytes(&a, &la, id));
    let added: Vec<_> = lb.list().into_iter().filter(|e| !e.builtin).collect();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].name, "First 31.7");
    assert_eq!(lb.load(&added[0].id).unwrap().to_text(), p.to_text());
    assert_ne!(crate::polars::active_id(&b), added[0].id, "never made active");
    assert_eq!(lb.share_id(&added[0].id), la.share_id(&pid), "it keeps the sender's share id");
    // The same again: nothing new.
    receive(&b, &lb, &route_bytes(&a, &la, id));
    assert_eq!(lb.list().into_iter().filter(|e| !e.builtin).count(), 1);
    // The sender's polar learns: a later version asks to replace.
    let mut q = p.clone();
    q.speeds[6][6] += 0.5;
    la.save(&pid, &q).unwrap();
    let id2 = saved_route(&a, &pid, &q);
    let spy = Rc::new(Spy::default());
    b.set_shell(spy.clone());
    spy.answer.set(true);
    receive(&b, &lb, &route_bytes(&a, &la, id2));
    assert!(spy.asked.borrow().iter().any(|h| h.contains("polar")), "{:?}", spy.asked.borrow());
    assert_eq!(lb.load(&added[0].id).unwrap().to_text(), q.to_text(), "replaced");
    assert!(lb.has_previous(&added[0].id), "the old one can be restored");
    // Keep both: a dated copy without the share id.
    let mut r = q.clone();
    r.speeds[7][7] += 0.5;
    la.save(&pid, &r).unwrap();
    let id3 = saved_route(&a, &pid, &r);
    spy.answer.set(false);
    receive(&b, &lb, &route_bytes(&a, &la, id3));
    let customs: Vec<_> = lb.list().into_iter().filter(|e| !e.builtin).collect();
    assert_eq!(customs.len(), 2);
    let copy = customs.iter().find(|e| e.id != added[0].id).unwrap();
    assert!(copy.name.contains("received"), "{}", copy.name);
    assert_eq!(lb.share_id(&copy.id), None);
    // A different polar of the same name: dated.
    let (c, _l) = (app(), ());
    let (_f, lc) = lib();
    lc.save_as("First 31.7", &crate::core::routing::library::original("ultim").unwrap()).unwrap();
    receive(&c, &lc, &route_bytes(&a, &la, id));
    assert!(lc.list().iter().any(|e| e.name.starts_with("First 31.7 (received")));
}

// Results.

/// A weather-route result on `a`, routed on GFS and IFS as `flows::routing::compute_models` would, with a
/// picked alternative and the clock part way.
fn result_on(a: &Rc<AppState>) {
    {
        let mut w = a.weather.borrow_mut();
        *w.store_of_mut(Source::Gfs) = forecast(250.0, 14.0);
        w.show(Source::Ifs);
        *w.store_of_mut(Source::Ifs) = forecast(320.0, 11.0);
        w.currents.add(crate::core::currents::CurrentSource::Ibi, currents_fields());
    }
    let route = passage();
    let (start, dest, b) = (route.points[0].pos, route.points[1].pos, area());
    let polar = Arc::new(crate::core::routing::library::original("medium-cruiser").unwrap());
    let settings = crate::core::routing::passage::settings_for_distance(90.0);
    let land = Arc::new(land());
    let models = [Source::Gfs, Source::Ifs];
    let mws: Vec<crate::flows::routing::ModelWeather> = models.iter().map(|m| crate::flows::routing::ModelWeather::of(&a.weather.borrow(), *m, &b).unwrap()).collect();
    let runs: Vec<isochrone::Exploration> = mws
        .iter()
        .map(|mw| {
            let env = mw.env();
            isochrone::explore(start, dest, t0(), &polar, &Bounded { env: env.as_ref(), bounds: b }, land.as_ref(), &settings, None).unwrap()
        })
        .collect();
    let bests: Vec<crate::core::routing::alternatives::Alternative> = runs.iter().map(|ex| crate::core::routing::alternatives::best(ex).unwrap()).collect();
    let ways: Vec<Vec<LatLon>> = bests.iter().map(|x| x.path.iter().map(|n| n.pos).collect()).collect();
    let envs: Vec<Box<dyn isochrone::Environment + '_>> = mws.iter().map(|m| m.env()).collect();
    let bounded: Vec<Bounded<dyn isochrone::Environment>> = envs.iter().map(|e| Bounded { env: e.as_ref(), bounds: b }).collect();
    let refs: Vec<&dyn isochrone::Environment> = bounded.iter().map(|e| e as &dyn isochrone::Environment).collect();
    let cross = crate::core::routing::compare::CrossCheck::run(&ways, &refs, t0(), &polar, &settings);
    let agree = crate::core::routing::compare::agree(&ways, start.distance_nm(&dest), 3.0);
    drop(bounded);
    drop(envs);
    crate::flows::weather::show_source(a, Source::Gfs);
    let mut runs = runs.into_iter();
    let mut p = crate::router::RouterPreview::new(7, route, runs.next().unwrap(), a.weather.borrow().time);
    p.model = Source::Gfs;
    p.runs.push(crate::router::ModelRun { model: Source::Gfs, ex: None, best: bests[0].clone() });
    p.runs.push(crate::router::ModelRun { model: Source::Ifs, ex: runs.next(), best: bests[1].clone() });
    p.comparison = Some(crate::router::Comparison { polar: polar.clone(), settings: settings.clone(), area: b, cross, agree });
    p.land = Some(land);
    p.polar = Some(polar);
    p.polar_id = Some("medium-cruiser".into());
    p.settings = Some(settings);
    p.area = Some(b);
    p.currents = Some("Copernicus IBI".into());
    p.sailed_in = a.weather.borrow().currents.for_route(&b);
    let front = p.ex.fronts[p.ex.fronts.len() / 2].clone();
    p.t = p.ex.depart + (p.end - p.ex.depart) / 2;
    crate::router::follow_weather(a, p.t);
    *a.router.borrow_mut() = Some(p);
    a.router.borrow_mut().as_mut().unwrap().add(front[front.len() / 3]);
}

fn currents_fields() -> Vec<Field> {
    let (layers, _) = currents().parts();
    match layers.into_iter().next() {
        Some(crate::core::currents::field::LayerPart::Grid { store, .. }) => store.fields().cloned().collect(),
        _ => unreachable!(),
    }
}

/// Panics, naming where they differ, when two frames do.
fn same_frame(a: &[u8], b: &[u8], what: &str) {
    let diff: Vec<usize> = (0..a.len() / 4).filter(|i| a[i * 4..i * 4 + 4] != b[i * 4..i * 4 + 4]).collect();
    if std::env::var("SHARE_DUMP").is_ok() {
        let _ = std::fs::write(std::env::temp_dir().join("share-a.raw"), a);
    }
    if !diff.is_empty() {
        let (xs, ys): (Vec<usize>, Vec<usize>) = diff.iter().map(|i| (i % 400, i / 400)).unzip();
        let _ = std::fs::write(std::env::temp_dir().join("share-a.raw"), a);
        let _ = std::fs::write(std::env::temp_dir().join("share-b.raw"), b);
        panic!("{what}: {} pixels differ, x {}..{}, y {}..{}", diff.len(), xs.iter().min().unwrap(), xs.iter().max().unwrap(), ys.iter().min().unwrap(), ys.iter().max().unwrap());
    }
}

/// The card without what says it was received.
fn card(app: &AppState) -> crate::vm::router::Card {
    let mut c = crate::vm::router::card(app).unwrap();
    c.note = String::new();
    c.received = false;
    c
}

/// The chart drawn with the router's, the wind's and the current's layers.
fn frame(app: &Rc<AppState>) -> Vec<u8> {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 400, 300).unwrap();
    {
        let cr = cairo::Context::new(&surface).unwrap();
        app.canvas.draw(&cr, 400.0, 300.0, 1, false);
    }
    surface.flush();
    surface.take_data().unwrap().to_vec()
}

#[test]
fn a_shared_result_shows_the_same_card_and_chart_on_both_devices() {
    let (a, b) = (app(), app());
    let (_d, la) = lib();
    let (_e, lb) = lib();
    for app in [&a, &b] {
        app.canvas.add_layer(Rc::new(crate::currents::layer::CurrentLayer::new(app)));
        app.canvas.add_layer(Rc::new(crate::weather::layer::WeatherLayer::new(app)));
        app.canvas.add_layer(Rc::new(crate::layers::router::RouterLayer::new(app)));
    }
    result_on(&a);
    // The receiver has a forecast of its own loaded, and another current.
    *b.weather.borrow_mut().store_of_mut(Source::Gfs) = forecast(10.0, 25.0);
    let own = b.weather.borrow().store_of(Source::Gfs).unwrap().field_count();
    let bytes = share::write_result(&result_parts(&a, &la).unwrap(), "test").unwrap();
    receive(&b, &lb, &bytes);
    assert!(crate::vm::router::card(&b).unwrap().received);
    assert_eq!(card(&a), card(&b), "the card");
    assert_eq!(crate::vm::router::cross_check(&a), crate::vm::router::cross_check(&b), "the cross-check");
    assert_eq!(crate::vm::router::stats(&a), crate::vm::router::stats(&b), "the statistics");
    // The same view, the same chart: fronts, tracks, the boats at the clock, the current's arrows.
    b.canvas.set_view(a.canvas.view_state());
    same_frame(&frame(&a), &frame(&b), "the chart");
    // The other model shown, on both.
    crate::vm::router::focus_model(&a, 1);
    crate::vm::router::focus_model(&b, 1);
    assert_eq!(card(&a), card(&b), "the card on the other model");
    same_frame(&frame(&a), &frame(&b), "the chart on the other model");
    crate::vm::router::focus_model(&a, 0);
    crate::vm::router::focus_model(&b, 0);
    // A route saved from it: the same points, the same plan to the byte.
    crate::router::use_choice(&a, 0);
    crate::router::use_choice(&b, 0);
    let (ra, rb) = (a.session.borrow().routes[0].clone(), b.session.borrow().routes[0].clone());
    assert_eq!(ra.points, rb.points, "the route's points");
    let (pa, pb) = (a.session.borrow().store.plan(ra.id).unwrap().unwrap(), b.session.borrow().store.plan(rb.id).unwrap().unwrap());
    assert!(pa == pb, "the plan to the byte");
    assert_eq!(crate::vm::plan::info(&a, ra.id), crate::vm::plan::info(&b, rb.id));
    // Closed, the receiver has its own forecast and current back.
    assert!(b.router.borrow().is_none());
    assert_eq!(b.weather.borrow().store_of(Source::Gfs).unwrap().field_count(), own);
    assert!(!b.weather.borrow().currents.showing_shared());
    // A route saved from a received result shares the same as one saved where it was routed.
    let (ba, bb) = (route_bytes(&a, &la, ra.id), route_bytes(&b, &lb, rb.id));
    let (Ok(Shared::Routes { routes: x, .. }), Ok(Shared::Routes { routes: y, .. })) = (share::read(&ba), share::read(&bb)) else { panic!() };
    assert_eq!((&x[0].plan, &x[0].currents), (&y[0].plan, &y[0].currents));
}

#[test]
fn sharing_writes_a_file_and_hands_it_to_the_shell() {
    let a = app();
    let spy = Rc::new(Spy::default());
    a.set_shell(spy.clone());
    let (_d, _la) = lib();
    let id = saved_route(&a, "medium-cruiser", &crate::core::routing::library::original("medium-cruiser").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.mar");
    block_on(share_route(&a, id, Some(path.clone())));
    assert_eq!(spy.files.borrow().as_slice(), &[path.to_string_lossy().to_string()]);
    assert!(share::looks_like(&std::fs::read(&path).unwrap()));
    // Opened as a file: a GPX goes through the GPX import.
    let gpx = dir.path().join("y.gpx");
    std::fs::write(&gpx, crate::core::nav::gpx::write(&crate::core::nav::gpx::GpxDoc { routes: vec![passage()], ..Default::default() })).unwrap();
    let n = a.session.borrow().routes.len();
    block_on(open_file(&a, gpx));
    assert_eq!(a.session.borrow().routes.len(), n + 1);
}

/// Writes a shared route and a shared two-model result, made up off Quiberon, into `$SHARE_SAMPLES`, for
/// trying the shells' opening of files: `SHARE_SAMPLES=/tmp/s cargo test -p isomar-app samples -- --ignored`.
#[test]
#[ignore]
fn samples() {
    let Ok(dir) = std::env::var("SHARE_SAMPLES") else { return };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let a = app();
    let (_d, la) = lib();
    let mut p = crate::core::routing::library::original("cruiser-racer").unwrap();
    p.speeds[5][5] += 0.37;
    let pid = la.save_as("First 31.7", &p).unwrap();
    let id = saved_route(&a, &pid, &p);
    std::fs::write(dir.join("Belle-Ile.mar"), route_bytes(&a, &la, id)).unwrap();
    result_on(&a);
    std::fs::write(dir.join("Belle-Ile (weather route).mar"), share::write_result(&result_parts(&a, &la).unwrap(), "test").unwrap()).unwrap();
    std::fs::write(dir.join("Belle-Ile.gpx"), crate::core::nav::gpx::write(&crate::core::nav::gpx::GpxDoc { routes: vec![passage()], ..Default::default() })).unwrap();
}
