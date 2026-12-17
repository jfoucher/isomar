//! Importing and exporting GPX files (OpenCPN-compatible; the format is `core::nav::gpx`), and
//! routes shared with another device as `.mar` files (`isomar_app::share`).

use crate::core::nav::gpx;
use crate::i18n::gettext;
use crate::ui::app::AppState;
use crate::ui::{show_error, spawn};
use adw::prelude::*;
use gtk::gio;
use serde_json::json;
use std::rc::Rc;

/// A route or weather route sent from another device.
const MAR_MIME: &str = "application/vnd.isomar.route";

fn gpx_filter() -> gio::ListStore {
    let f = gtk::FileFilter::new();
    f.set_name(Some(&gettext("GPX files")));
    f.add_pattern("*.gpx");
    f.add_pattern("*.xml");
    let store = gio::ListStore::new::<gtk::FileFilter>();
    store.append(&f);
    store
}

fn mar_filter() -> gio::ListStore {
    let f = gtk::FileFilter::new();
    f.set_name(Some(&gettext("Isomar routes")));
    f.add_pattern("*.mar");
    f.add_mime_type(MAR_MIME);
    let store = gio::ListStore::new::<gtk::FileFilter>();
    store.append(&f);
    store
}

/// What Import offers: both kinds together first, then each on its own.
fn import_filters() -> gio::ListStore {
    let both = gtk::FileFilter::new();
    both.set_name(Some(&gettext("Routes and GPX files")));
    for p in ["*.mar", "*.gpx", "*.xml"] {
        both.add_pattern(p);
    }
    both.add_mime_type(MAR_MIME);
    let store = gio::ListStore::new::<gtk::FileFilter>();
    store.append(&both);
    for list in [mar_filter(), gpx_filter()] {
        if let Some(f) = list.item(0) {
            store.append(&f);
        }
    }
    store
}

fn window_of(_app: &AppState) -> Option<gtk::Window> {
    crate::ui::chart_widget().root().and_then(|r| r.downcast::<gtk::Window>().ok())
}

/// Imports a file the user picks: a route or weather route sent from another device (`.mar`) or
/// a GPX file. The engine tells them apart by what they hold (`open_file`).
pub fn import_gpx(app: &Rc<AppState>) {
    let app = app.clone();
    spawn(async move {
        let dialog = gtk::FileDialog::builder().title(gettext("Import")).filters(&import_filters()).modal(false).build();
        let Ok(file) = dialog.open_future(window_of(&app).as_ref()).await else { return };
        open_files(&app, &[file]).await;
    });
}

/// Opens files given to the app (a file manager, `isomar route.mar`) or picked, one after the other:
/// each may ask a question. A file with no local path (a remote location) is copied into the cache
/// first.
pub async fn open_files(app: &Rc<AppState>, files: &[gio::File]) {
    for file in files {
        let path = match file.path() {
            Some(p) => p,
            None => match copy_to_cache(file).await {
                Ok(p) => p,
                Err(e) => {
                    show_error(&gettext("Could not open the file"), &format!("{}\n{e}", file.uri()));
                    continue;
                }
            },
        };
        // What the `open_file` call runs, awaited here so that the questions of two files do not overlap.
        isomar_app::share::open_file(app, path).await;
    }
}

async fn copy_to_cache(file: &gio::File) -> Result<std::path::PathBuf, String> {
    let (bytes, _) = file.load_contents_future().await.map_err(|e| e.to_string())?;
    let name = file.basename().unwrap_or_else(|| "received".into());
    let dir = crate::core::datadir::cache_dir().join("import");
    let path = dir.join(name.file_name().unwrap_or(name.as_os_str()));
    let p2 = path.clone();
    crate::ui::bg(move || std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&p2, &bytes))).await.map_err(|e| e.to_string())?;
    Ok(path)
}

/// Saves route `id` as a `.mar` file to send to another device, where it opens with its plan.
pub fn share_route(app: &Rc<AppState>, id: i64) {
    let name = isomar_app::api::call(app, "share_file_name", &json!({ "id": id }));
    save_shared(app, name.as_str().unwrap_or("route.mar").to_string(), gettext("Export Route"), move |path| ("route_share", json!({ "id": id, "path": path })));
}

/// Saves the weather-route result previewed (every model it was routed on) as a `.mar` file: it opens
/// on the other device as the same card.
pub fn share_result(app: &Rc<AppState>) {
    let name = isomar_app::api::call(app, "share_file_name", &json!({}));
    save_shared(app, name.as_str().unwrap_or("route.mar").to_string(), gettext("Export Weather Route"), |path| ("result_share", json!({ "path": path })));
}

/// Asks where to save, then has the engine write it there (a job); the shell's `share_file` says
/// when it is written.
fn save_shared(app: &Rc<AppState>, initial_name: String, title: String, call: impl FnOnce(String) -> (&'static str, serde_json::Value) + 'static) {
    let app = app.clone();
    spawn(async move {
        let dialog = gtk::FileDialog::builder().title(title).initial_name(initial_name).filters(&mar_filter()).modal(false).build();
        let Ok(file) = dialog.save_future(window_of(&app).as_ref()).await else { return };
        let Some(mut path) = file.path() else { return };
        if path.extension().is_none() {
            path.set_extension("mar");
        }
        let (name, args) = call(path.to_string_lossy().into_owned());
        let answer = isomar_app::api::call(&app, name, &args);
        if let Some(e) = answer.get("error").and_then(|e| e.as_str()) {
            show_error(&gettext("Could not write the file"), e);
        }
    });
}

pub fn export_gpx(app: &Rc<AppState>) {
    let doc = {
        let s = app.session.borrow();
        gpx::GpxDoc { waypoints: s.waypoints.clone(), routes: s.routes.clone(), tracks: s.tracks.clone(), warnings: vec![] }
    };
    save_gpx(app, doc, "isomar.gpx".into());
}

/// One route on its own, for apps that import a GPX file (Navionics, phones).
pub fn export_route_gpx(app: &Rc<AppState>, id: i64) {
    let Some(r) = app.session.borrow().routes.iter().find(|r| r.id == id).cloned() else { return };
    let name = format!("{}.gpx", file_stem(&r.name));
    save_gpx(app, gpx::GpxDoc { waypoints: vec![], routes: vec![r], tracks: vec![], warnings: vec![] }, name);
}

/// A route name as a file name: no path separators or characters some file systems refuse.
fn file_stem(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let s = s.trim().trim_start_matches('.');
    if s.is_empty() { "route".into() } else { s.into() }
}

fn save_gpx(app: &Rc<AppState>, doc: gpx::GpxDoc, initial_name: String) {
    let app = app.clone();
    spawn(async move {
        let dialog = gtk::FileDialog::builder().title(gettext("Export GPX")).initial_name(initial_name).filters(&gpx_filter()).modal(false).build();
        let Ok(file) = dialog.save_future(window_of(&app).as_ref()).await else { return };
        let Some(path) = file.path() else { return };
        let xml = gpx::write(&doc);
        match crate::ui::bg(move || std::fs::write(path, xml)).await {
            Ok(()) => app.toast(&gettext("Exported")),
            Err(e) => show_error(&gettext("Could not write the file"), &e.to_string()),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn route_names_make_safe_file_names() {
        assert_eq!(file_stem("Brest → Penmarc'h"), "Brest → Penmarc'h");
        assert_eq!(file_stem("a/b:c"), "a_b_c");
        assert_eq!(file_stem("  ../x "), "_x");
        assert_eq!(file_stem("..."), "route");
        assert_eq!(file_stem(""), "route");
    }
}
