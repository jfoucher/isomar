//! Sharing a route, or a whole weather-route result, as a `.mar` file the user sends to another device
//! (`core::nav::share`, `design/route-sharing.md`), and opening one, or a GPX file, sent here.
//!
//! The receiving device shows exactly what the sending one does: every number, line, front and arrow
//! comes from the file, never from what happens to be loaded here. What a route keeps beside its plan for
//! that (the polar it was planned with, the current it sailed in, its ensemble check) is kept from the
//! moment it is saved, in `route_extras`.

use crate::app::{AppState, Selection};
use crate::core::currents::CurrentField;
use crate::core::nav::gpx::GpxDoc;
use crate::core::nav::share::{self, Shared, SharedPolar, SharedResult, SharedRoute, parts};
use crate::core::routing::library::Library;
use crate::core::routing::polar::Polar;
use crate::core::vector::Bounds;
use crate::flows::routing::SavedWith;
use crate::i18n::{gettext, gettext_f};
use chrono::{Duration, Local, Utc};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

const POLAR: &str = "polar";
const CURRENTS: &str = "currents";
const ENSEMBLE: &str = "ensemble";
const RECEIVED: &str = "received";

/// Above this a file is too big for most email.
pub const EMAIL_LIMIT: u64 = 20 * 1024 * 1024;

/// Forecasts carried in a result: the area searched and this much round it, so a route saved from it cuts
/// its plan's forecast (two degrees round the path) from the same values.
const FORECAST_MARGIN_DEG: f64 = 2.0;

fn polar_json(id: Option<&str>, name: Option<&str>, p: &Polar) -> Vec<u8> {
    serde_json::json!({ "id": id, "name": name, "text": p.to_exact_text() }).to_string().into_bytes()
}

/// Keeps beside a route just saved from a search what a shared copy needs: the polar it sailed with and
/// the current it sailed in (an empty one when none, so it plays back with none anywhere).
pub fn keep_with_route(app: &AppState, id: i64, with: &SavedWith) {
    let lib = crate::polars::library();
    let s = app.session.borrow();
    if let Some(p) = &with.polar {
        let name = with.polar_id.as_deref().and_then(|i| lib.name(i));
        let _ = s.store.set_extra(id, POLAR, Some(&polar_json(with.polar_id.as_deref(), name.as_deref(), p)));
    }
    let currents = match &with.currents {
        Some(c) => parts::encode_currents(c),
        None => parts::encode_currents(&CurrentField::new()),
    };
    let _ = s.store.set_extra(id, CURRENTS, Some(&currents));
}

/// The current route `id` was planned in, when it keeps one.
pub fn kept_currents(app: &AppState, id: i64) -> Option<CurrentField> {
    parts::decode_currents(&app.session.borrow().store.extra(id, CURRENTS).ok()??)
}

pub fn keep_ensemble(app: &AppState, id: i64, c: &crate::flows::ensemble::Check) {
    let _ = app.session.borrow().store.set_extra(id, ENSEMBLE, Some(c.to_json().to_string().as_bytes()));
}

pub fn kept_ensemble(s: &crate::core::session::Session, id: i64) -> Option<crate::flows::ensemble::Check> {
    let bytes = s.store.extra(id, ENSEMBLE).ok()??;
    crate::flows::ensemble::Check::from_json(&serde_json::from_slice(&bytes).ok()?)
}

/// When route `id` was received, if it was.
pub fn received_at(app: &AppState, id: i64) -> Option<chrono::DateTime<Utc>> {
    let bytes = app.session.borrow().store.extra(id, RECEIVED).ok()??;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    chrono::TimeZone::timestamp_opt(&Utc, v.get("at")?.as_i64()?, 0).single()
}

/// Closes a preview that shows forecasts or a current not loaded here (a received result, a route played
/// back in the current it was planned in), so a search about to start sails in what is loaded here.
pub fn leave_shared(app: &Rc<AppState>) {
    let shared = app.router.borrow().as_ref().is_some_and(|p| p.received.is_some() || p.replay.is_some()) || app.weather.borrow().currents.showing_shared();
    if shared {
        crate::router::close(app);
    }
}

/// A copy of `f` (a field is shared by `Arc` and not `Clone`).
fn copy_field(f: &CurrentField) -> CurrentField {
    let (layers, residual) = f.parts();
    CurrentField::from_parts(layers, residual)
}

// Sending.

/// The polar `id` with table `p`, as a shared copy carries it. A user's polar, or a built-in one they
/// changed, gets a share id the first time (`routing::library`), so the receiver knows a later version.
fn shared_polar(lib: &Library, id: Option<&str>, name: Option<&str>, p: &Polar) -> SharedPolar {
    let builtin = id.filter(|i| crate::core::routing::library::builtin_name(i).is_some()).map(str::to_string);
    let entry = id.and_then(|i| lib.list().into_iter().find(|e| e.id == i));
    let share_id = match &entry {
        Some(e) if !e.builtin || e.modified => lib.share_id(&e.id).or_else(|| {
            let sh = share::new_share_id();
            lib.set_share_id(&e.id, &sh).ok().map(|_| sh)
        }),
        _ => None,
    };
    let name = entry.map(|e| e.name).or_else(|| name.map(str::to_string)).unwrap_or_else(|| gettext("Received polar"));
    SharedPolar { name, builtin, share_id, polar: p.clone() }
}

/// Route `id` as a shared copy carries it.
fn route_parts(app: &AppState, lib: &Library, id: i64) -> Option<SharedRoute> {
    let s = app.session.borrow();
    let route = s.routes.iter().find(|r| r.id == id)?.clone();
    let share_id = match s.store.share_id(id).ok().flatten() {
        Some(x) => x,
        None => {
            let x = share::new_share_id();
            let _ = s.store.set_share_id(id, Some(&x));
            x
        }
    };
    let plan = s.store.plan(id).ok().flatten();
    let currents = s.store.extra(id, CURRENTS).ok().flatten();
    let ensemble = app.ensembles.borrow().get(&id).map(|c| c.to_json()).or_else(|| kept_ensemble(&s, id).map(|c| c.to_json()));
    let polar = s.store.extra(id, POLAR).ok().flatten().and_then(|b| {
        let v: serde_json::Value = serde_json::from_slice(&b).ok()?;
        let p = Polar::parse(v.get("text")?.as_str()?).ok()?;
        Some(shared_polar(lib, v.get("id").and_then(|x| x.as_str()), v.get("name").and_then(|x| x.as_str()), &p))
    });
    Some(SharedRoute { route, share_id, plan, currents, ensemble, polar })
}

/// The result being previewed as a shared copy carries it; `None` without one, or while a saved route is
/// played back (its route is shared instead).
fn result_parts(app: &AppState, lib: &Library) -> Option<SharedResult> {
    let r = app.router.borrow();
    let p = r.as_ref().filter(|p| p.replay.is_none())?;
    let focused = p.focused().unwrap_or(0);
    let searches: Vec<(crate::core::weather::source::Source, crate::core::routing::isochrone::Exploration)> = if p.runs.is_empty() {
        vec![(p.model, p.ex.clone())]
    } else {
        p.runs.iter().map(|run| (run.model, run.ex.clone().unwrap_or_else(|| p.ex.clone()))).collect()
    };
    let area = p.area.or(p.comparison.as_ref().map(|c| c.area)).unwrap_or_else(|| crate::router::preview_bounds(&p.ex));
    // Every forecast the searches read, cut to the area (with room for a saved route's plan) and to the
    // time the router may sail: before the departure to the end of its longest passage, so a route saved
    // and sailed through them on the other device meets the same values.
    let depart = p.ex.depart;
    let max_hours = p.settings.as_ref().map_or(24.0 * 16.0, |s| s.max_hours);
    let (from, to) = (depart - Duration::hours(6), depart + Duration::minutes((max_hours * 60.0) as i64) + Duration::hours(6));
    let b = area.expanded(FORECAST_MARGIN_DEG);
    let mut models: Vec<crate::core::weather::source::Source> = Vec::new();
    for (m, _) in &searches {
        for x in std::iter::once(*m).chain(m.parent()) {
            if !models.contains(&x) {
                models.push(x);
            }
        }
    }
    let forecasts = {
        let w = app.weather.borrow();
        models.into_iter().filter_map(|m| Some((m, w.store_of(m)?.clipped(&b, from, to)))).collect()
    };
    let polar = p.polar.as_ref().map(|pol| {
        let name = p.polar_id.as_deref().and_then(|i| lib.name(i));
        shared_polar(lib, p.polar_id.as_deref(), name.as_deref(), pol)
    });
    Some(SharedResult {
        route: p.source.clone(),
        bests: p.runs.iter().map(|run| run.best.clone()).collect(),
        searches,
        focused,
        alts: p.alts.iter().map(|c| (c.alt.clone(), c.colour)).collect(),
        selected: p.selected,
        t: p.t,
        end: p.end,
        currents_label: p.currents.clone(),
        currents: p.sailed_in.as_deref().map(copy_field),
        area,
        settings: p.settings.clone().or(p.comparison.as_ref().map(|c| c.settings.clone())),
        comparison: p.comparison.as_ref().map(|c| (c.cross.clone(), c.agree)),
        polar,
        forecasts,
        land: p.land.as_deref().map(|l| crate::core::routing::land::DetailedLand::new(l.base.clone(), l.detail.clone())),
    })
}

/// Where a file to send is written when the shell gives no place: the cache's `share` folder.
fn default_path(name: &str) -> PathBuf {
    crate::core::datadir::cache_dir().join("share").join(format!("{}.{}", file_name(name), share::EXTENSION))
}

/// `name` made safe for a file name, "Weather route: Belle-Île" reading "Weather route - Belle-Île".
fn file_name(name: &str) -> String {
    crate::api::file_stem(&name.replace(": ", " - "))
}

/// The name a shared copy of route `id` is offered under.
pub fn route_file_name(app: &AppState, id: i64) -> Option<String> {
    app.session.borrow().routes.iter().find(|r| r.id == id).map(|r| format!("{}.{}", file_name(&r.name), share::EXTENSION))
}

/// The name a shared copy of the result previewed is offered under.
pub fn result_file_name(app: &AppState) -> Option<String> {
    app.router.borrow().as_ref().filter(|p| p.replay.is_none()).map(|p| format!("{}.{}", file_name(&gettext_f("{name} (weather route)", &[("name", &p.source.name)])), share::EXTENSION))
}

enum What {
    Route(Box<SharedRoute>),
    Result(Box<SharedResult>),
}

/// Writes `what` to `path` (or the default place) as a job, then hands it to the shell to send.
async fn write(app: &Rc<AppState>, what: What, name: String, path: Option<PathBuf>) {
    let path = path.unwrap_or_else(|| default_path(&name));
    let job = app.jobs.start("share", &gettext("Preparing the file to send"), None);
    let p2 = path.clone();
    let res = crate::platform::bg(move || -> std::io::Result<u64> {
        let version = env!("CARGO_PKG_VERSION");
        let bytes = match &what {
            What::Route(r) => share::write_routes(std::slice::from_ref(r.as_ref()), version)?,
            What::Result(r) => share::write_result(r, version)?,
        };
        if let Some(dir) = p2.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = p2.with_extension("mar.tmp");
        std::fs::write(&tmp, &bytes)?;
        std::fs::rename(&tmp, &p2)?;
        Ok(bytes.len() as u64)
    })
    .await;
    drop(job);
    match res {
        Ok(n) => {
            crate::core::log!("share: wrote {} ({n} bytes)", path.display());
            let warning = (n > EMAIL_LIMIT).then(|| gettext("This file is too big for most email. AirDrop, Quick Share or a messaging app will carry it."));
            match app.shell() {
                Some(sh) => sh.share_file(&path.to_string_lossy(), warning.as_deref()),
                None => app.toast(&gettext("Exported")),
            }
        }
        Err(e) => app.show_error(&gettext("Could not write the file"), &e.to_string()),
    }
}

/// Shares route `id`: writes it to `path` (or a file of its own to send) and hands it to the shell.
pub async fn share_route(app: &Rc<AppState>, id: i64, path: Option<PathBuf>) {
    let Some(r) = route_parts(app, &crate::polars::library(), id) else { return };
    let name = r.route.name.clone();
    write(app, What::Route(Box::new(r)), name, path).await;
}

/// Shares the weather-route result being previewed.
pub async fn share_result(app: &Rc<AppState>, path: Option<PathBuf>) {
    let Some(r) = result_parts(app, &crate::polars::library()) else {
        app.toast(&gettext("There is no weather route to share"));
        return;
    };
    let name = gettext_f("{name} (weather route)", &[("name", &r.route.name)]);
    write(app, What::Result(Box::new(r)), name, path).await;
}

// Receiving.

/// Asks the user to choose; without a shell (tests) the first way.
async fn choose(app: &AppState, heading: &str, body: &str, ok: &str, other: &str) -> bool {
    match app.shell() {
        Some(sh) => sh.choose(heading, body, ok, other).await,
        None => true,
    }
}

/// The library's id for a polar received: the one with the same table; else, when a later version of
/// one received before (the same share id), that one replaced if the user wants; else a new one, added.
/// Never made active.
pub async fn adopt_polar(app: &AppState, lib: &Library, p: &SharedPolar) -> Option<String> {
    if let Some(id) = lib.find_same(&p.polar) {
        return Some(id);
    }
    let name = p.builtin.as_deref().and_then(crate::core::routing::library::builtin_name).unwrap_or_else(|| p.name.clone());
    let name = if name.trim().is_empty() { gettext("Received polar") } else { name };
    let dated = || gettext_f("{name} (received {date})", &[("name", &name), ("date", &Local::now().format("%-d %b").to_string())]);
    if let Some(sh) = &p.share_id
        && let Some(id) = lib.find_shared(sh)
    {
        let theirs = lib.name(&id).unwrap_or_else(|| name.clone());
        let replace = choose(
            app,
            &gettext_f("Replace the polar “{name}” with the one received?", &[("name", &theirs)]),
            &gettext("The route was planned with a newer version of this polar. Replace yours with it (Restore previous brings yours back), or keep both."),
            &gettext("Replace"),
            &gettext("Keep both"),
        )
        .await;
        if replace {
            let _ = lib.keep_previous(&id);
            if lib.save(&id, &p.polar).is_ok() {
                if crate::polars::active_id(app) == id {
                    crate::polars::active_changed(app);
                }
                app.toast(&gettext_f("Replaced the polar “{name}”", &[("name", &theirs)]));
                return Some(id);
            }
        }
        let id = lib.save_as_shared(&dated(), &p.polar, None).ok()?;
        app.toast(&gettext_f("Added the polar “{name}” to your polars", &[("name", &lib.name(&id).unwrap_or_default())]));
        return Some(id);
    }
    let shown = if lib.name_taken(&name) { dated() } else { name.clone() };
    let id = lib.save_as_shared(&shown, &p.polar, p.share_id.as_deref()).ok()?;
    app.toast(&gettext_f("Added the polar “{name}” to your polars", &[("name", &shown)]));
    Some(id)
}

/// What a file sent here holds.
enum Opened {
    Mar(Shared),
    Gpx(GpxDoc),
}

fn read_file(path: &Path) -> Result<Opened, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > share::bin::MAX_FILE {
        return Err(gettext("The file is too big"));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.starts_with(b"PK") {
        return share::read(&bytes).map(Opened::Mar).map_err(|e| match e {
            share::ShareError::NotOurs => gettext("This file is not an Isomar route"),
            share::ShareError::Damaged(d) => gettext_f("This file is damaged ({why})", &[("why", &d)]),
        });
    }
    let text = String::from_utf8(bytes).map_err(|_| gettext("This file is neither an Isomar route nor a GPX file"))?;
    crate::core::nav::gpx::parse(&text).map(Opened::Gpx).map_err(|e| gettext_f("This is not a usable GPX file: {error}", &[("error", &e)]))
}

/// Opens a file sent here, by what it holds rather than its name: a `.mar` (a route, or a weather-route
/// result shown as on the device it came from) or a GPX file.
pub async fn open_file(app: &Rc<AppState>, path: PathBuf) {
    let job = app.jobs.start("open-file", &gettext("Opening a shared route"), None);
    let p2 = path.clone();
    let read = crate::platform::bg(move || read_file(&p2)).await;
    drop(job);
    match read {
        Ok(Opened::Gpx(doc)) => {
            if let Err(e) = import_gpx(app, &doc) {
                app.show_error(&gettext("Could not import the file"), &e);
            }
        }
        Ok(Opened::Mar(Shared::Routes { routes, partial })) => receive_routes(app, &crate::polars::library(), routes, partial).await,
        Ok(Opened::Mar(Shared::Result(r))) => open_result(app, &crate::polars::library(), *r).await,
        Err(e) => app.show_error(&gettext("Could not open the file"), &e),
    }
}

/// Adds what a GPX file holds, and says how much.
pub fn import_gpx(app: &AppState, doc: &GpxDoc) -> Result<(), String> {
    let res = {
        let mut sess = app.session.borrow_mut();
        let r = sess.store.import(doc);
        if r.is_ok() {
            sess.waypoints = sess.store.waypoints().unwrap_or_default();
            sess.routes = sess.store.routes().unwrap_or_default();
            sess.tracks = sess.store.tracks().unwrap_or_default();
        }
        r
    };
    match res {
        Ok((w, r, t)) => {
            let mut msg = gettext_f("Imported {w} waypoints, {r} routes, {t} tracks", &[("w", &w.to_string()), ("r", &r.to_string()), ("t", &t.to_string())]);
            if !doc.warnings.is_empty() {
                msg.push_str(&format!(" ({})", gettext_f("{n} items skipped", &[("n", &doc.warnings.len().to_string())])));
            }
            app.toast(&msg);
            app.refresh();
            Ok(())
        }
        Err(e) => Err(gettext_f("Could not store the data: {error}", &[("error", &e.to_string())])),
    }
}

/// Adds the routes of a file: a route received before (the same share id) is replaced if the user wants,
/// keeping its id here. Each keeps what came with it, and its polar joins the library.
pub async fn receive_routes(app: &Rc<AppState>, lib: &Library, routes: Vec<SharedRoute>, partial: bool) {
    let mut last = None;
    let mut first_note = None;
    for r in routes {
        let polar_id = match &r.polar {
            Some(p) => adopt_polar(app, lib, p).await,
            None => None,
        };
        let existing = app.session.borrow().store.route_with_share_id(&r.share_id).ok().flatten();
        let mut route = r.route.clone();
        route.id = 0;
        let mut share_id = r.share_id.clone();
        if let Some(id) = existing {
            let name = app.session.borrow().routes.iter().find(|x| x.id == id).map(|x| x.name.clone()).unwrap_or_default();
            let replace = choose(
                app,
                &gettext_f("Replace “{name}” with the route received?", &[("name", &name)]),
                &gettext("You already have this route. Replace it with the one received, or keep both."),
                &gettext("Replace"),
                &gettext("Keep both"),
            )
            .await;
            if replace {
                route.id = id;
            } else {
                share_id = share::new_share_id();
            }
        }
        let saved = app.session.borrow_mut().save_route(&route);
        let saved = match saved {
            Ok(s) => s,
            Err(e) => {
                app.show_error(&gettext("Could not save the route"), &e.to_string());
                continue;
            }
        };
        let id = saved.id;
        {
            let mut s = app.session.borrow_mut();
            let _ = s.store.set_share_id(id, Some(&share_id));
            match &r.plan {
                Some(b) => {
                    let _ = s.save_plan_bytes(id, b);
                }
                None => {
                    let _ = s.forget_plan(id);
                }
            }
            let _ = s.store.set_extra(id, CURRENTS, r.currents.as_deref());
            let polar = r.polar.as_ref().map(|p| polar_json(polar_id.as_deref(), Some(&p.name), &p.polar));
            let _ = s.store.set_extra(id, POLAR, polar.as_deref());
            let _ = s.store.set_extra(id, ENSEMBLE, r.ensemble.as_ref().map(|v| v.to_string().into_bytes()).as_deref());
            let _ = s.store.set_extra(id, RECEIVED, Some(serde_json::json!({ "at": Utc::now().timestamp() }).to_string().as_bytes()));
        }
        app.ensembles.borrow_mut().remove(&id);
        if first_note.is_none() {
            first_note = Some(received_note(app, id, &saved.name));
        }
        last = Some(saved);
    }
    let Some(route) = last else { return };
    if partial {
        app.show_error(&gettext("Part of the file could not be read"), &gettext("It was written by a newer version of Isomar, or part of it is damaged: its routes were added without all their forecast and replay. Update Isomar to see them whole."));
    } else if let Some(n) = first_note {
        app.toast(&n);
    }
    app.select(Selection::Route(route.id));
    let mut b = Bounds::EMPTY;
    for p in &route.points {
        b.extend([p.pos.lon, p.pos.lat]);
    }
    if !b.is_empty() {
        app.canvas.fit_bounds(&b.expanded(0.05 * b.width().max(b.height()).max(0.1)));
    }
    app.refresh();
    if let Some(sh) = app.shell() {
        sh.open(crate::shell::Dialog::RouteProperties(route.id));
    }
}

/// "Received “Belle-Île” (GFS, run of 06 UTC 10 Nov)".
fn received_note(app: &AppState, id: i64, name: &str) -> String {
    let plan = app.session.borrow().plan(id);
    match plan.as_ref().and_then(|p| Some((p.source?, p.run()?))) {
        Some((m, run)) => gettext_f("Received “{name}” ({model}, run of {run})", &[("name", name), ("model", m.label()), ("run", &run.format("%H UTC %-d %b").to_string())]),
        None => gettext_f("Received “{name}”", &[("name", name)]),
    }
}

/// Shows a received weather-route result as it was on the device it came from. Its forecasts and current
/// stand in for what is loaded here until the card closes (`router::close` puts them back).
pub async fn open_result(app: &Rc<AppState>, lib: &Library, r: SharedResult) {
    let polar_id = match &r.polar {
        Some(p) => adopt_polar(app, lib, p).await,
        None => None,
    };
    crate::router::close(app);
    let SharedResult { route, mut searches, bests, focused, alts, selected, t, end, currents_label, currents, area, settings, comparison, polar, forecasts, land } = r;
    let model = searches[focused].0;
    // What this device has loaded is put aside, the file's put in its place.
    let (saved, source, setting) = {
        let mut w = app.weather.borrow_mut();
        let saved = forecasts.into_iter().map(|(m, st)| (m, std::mem::replace(w.store_of_mut(m), st))).collect::<Vec<_>>();
        w.currents.show_shared(Some(Arc::new(currents.unwrap_or_default())));
        (saved, w.source, app.settings.borrow().weather_source)
    };
    crate::flows::weather::show_source(app, model);
    let sailed_in = app.weather.borrow().currents.for_route(&area);
    let ex = searches[focused].1.clone();
    let weather_time = app.weather.borrow().time;
    let mut preview = crate::router::RouterPreview::new(crate::flows::routing::next_preview_id(), route, ex, weather_time);
    preview.model = model;
    preview.alts = alts.into_iter().map(|(alt, colour)| crate::router::Choice { alt, colour }).collect();
    preview.selected = selected.min(preview.alts.len().saturating_sub(1));
    if !bests.is_empty() {
        preview.runs = searches
            .drain(..)
            .zip(bests)
            .enumerate()
            .map(|(i, ((m, ex), best))| crate::router::ModelRun { model: m, ex: (i != focused).then_some(ex), best })
            .collect();
    }
    preview.t = t;
    preview.end = end;
    let polar = polar.map(|p| Arc::new(p.polar));
    if let (Some((cross, agree)), Some(pol), Some(s)) = (comparison, &polar, &settings) {
        preview.comparison = Some(crate::router::Comparison { polar: pol.clone(), settings: s.clone(), area, cross, agree });
    }
    preview.land = land.map(Arc::new);
    preview.currents = currents_label;
    preview.polar = polar;
    preview.polar_id = polar_id;
    preview.settings = settings;
    preview.area = Some(area);
    preview.sailed_in = sailed_in;
    preview.received = Some(crate::router::Received { saved, source, setting });
    crate::router::follow_weather(app, preview.t);
    app.canvas.fit_bounds(&crate::router::preview_bounds(&preview.ex));
    *app.router.borrow_mut() = Some(preview);
    app.toast(&gettext("Received weather route: as it was on the device it came from"));
    app.refresh();
}

#[cfg(test)]
mod tests;
