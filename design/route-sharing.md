# Sharing a route between devices: the `.mar` file

Research and plan, 2026-12-15. The owner's decisions are in §0. Nothing is built yet.

Users ask for what Windy's Passage Planner and Navionics offer: plan a passage on one device, open it on
another (the laptop at the chart table, the phone in the cockpit, a crew member's tablet). Those apps sync
through an account on their servers. Isomar has no server and no accounts and will not get them. This note
proposes a file instead: one `.mar` file holding everything needed to show the receiver **exactly** what
the sender sees. The user sends it with whatever their devices already have: AirDrop, Quick Share,
Messages, email, a USB stick.

## 0. Decisions (owner, 2026-12-15)

1. **No server, no accounts, no sync.** A route travels as a file the user sends themselves. The receiver
   gets a copy. Later edits on either side stay on that side until the route is sent again.
2. **The extension is `.mar`.** On the Apple silicon Mac it is an undeclared ("dynamic") type, so nothing
   else claims it. shared-mime-info on Fedora 44 has no entry for it. Mozilla's updater also writes `.mar`
   archives, but no sailor's device opens those. The reader checks the content, not the name (§4).
3. **The file shows exactly the same interface on both devices.** Every number, line, front, wind barb and
   current arrow the sender sees comes from data inside the file, never from what the receiver happens to
   have loaded or cached. The receiver's own preferences still apply: units, time zone, palette, language
   and text size. Those are how a device shows data, not data.
4. **No smaller files.** Forecasts travel at full precision, cut only to the area and time the passage
   covers, as saved plans already are. A file is as big as the data needs (§3).
5. **A whole multi-model routing result can be shared**, not only a saved route. The receiver gets the
   result card as the sender has it: every model's search and route, the cross-check, the verdict, the
   alternatives picked. From there they can do whatever the sender could.
6. **Isomar also opens `.gpx` files** it is sent or asked to open, through the same entry point.
7. **A received polar joins the receiver's polars** and shows in the polars dialog, unless the receiver
   already has the same polar, in which case that one is used and nothing is added. A later version of a
   polar received before asks to replace it (§2.4).
8. **Forecasts travel for the search area only** (§2.2), not the sender's whole loaded forecast.

## 1. Two kinds of `.mar`

| Kind | Shared from | The receiver gets |
|---|---|---|
| **Route** | A saved route's page, or the routes list | The route in their Routes, with its page, its Statistics, its replay, the sentence comparing models, and the ensemble check if one was run |
| **Result** | The weather-route result card, single- or multi-model | The result card open over the chart, as the sender left it. It shows every model's fronts, best way and wind, the alternatives the sender picked, which model is shown, the playback clock, the cross-check and the verdict. From there they can scrub, switch models, add alternatives on the fronts, open the cross-check and save a route |

Both are the same container (§4), with `kind` in the manifest. A hand-drawn route is a Route `.mar`
without a plan.

## 2. What "exactly the same" needs

### 2.1 A saved route

Today a weather route is stored as two things (`nav::store`):

- the **`Route`**: name, points (name, position, arrival radius), planned speed, departure, visible;
- its **`RoutePlan`** (`routing/plan.rs`), one blob in `route_plans` written by `RoutePlan::encode()`. It
  holds the boat's whole path (position, time, COG, SOG, heading, wind, motoring, and the current on each
  leg), the points when it was saved, the forecast it was routed on cut to the passage (±2°, ±6 h), the
  model, and the route sailed through each other model's forecast (`checks`).

Statistics, the model sentence and the replay's wind come from these two alone. Three things on the route
page and during replay come from elsewhere, so they must travel too:

| Shown | Comes today from | In the file |
|---|---|---|
| Currents layer during replay | The receiver's own `CurrentField` | The currents along the passage (§2.3) |
| Ensemble check on the route page | `AppState::ensembles`, in memory, by route id | The `Spread` and its run, when the sender has one |
| The polar the route was planned with | Not recorded today | The polar itself (§2.4) |

### 2.2 A routing result

The card and the chart during a preview are drawn from `RouterPreview` (`router.rs`) and the app's weather
and currents. Everything it reads must be in the file:

| Part | Where it lives | Why the receiver needs it |
|---|---|---|
| The search of each model | `RouterPreview::ex` and each `ModelRun::ex`: an `Exploration` (tree of nodes, fronts, joins, arrival or horizon, nearest) | The fronts drawn as the clock moves, the best way, and adding an alternative by clicking a front |
| Each model's best way | `ModelRun::best` | Model rows and their tracks |
| The alternatives picked, their colours, the one selected, the model shown, the clock | `alts`, `selected`, `focused()`, `t`, `end` | The card as the sender left it |
| The route asked for | `RouterPreview::source` | The card's title, and the via points when saving |
| Each model's forecast over the search area | `WeatherState::store_of(model)` | The wind shown when that model is focused, and the cross-check and arrival times when a route is saved (`check_route`) |
| GFS as well when ICON-EU is one of the models | `routing::nested` | ICON-EU's search was nested in GFS: outside its area and after its end, its wind is GFS's |
| The comparison | `Comparison`: polar, router `Settings`, area, `CrossCheck`, `agree` | The verdict, the cross-check table, and sailing a saved route through every forecast |
| The land mask | `RouterPreview::land` (`DetailedLand`: the base raster and the fine ones round the ends and the cuts) | A route saved from the result splits its legs where they would touch land (`plan::route_points`); the receiver's own tiles might differ or be missing |
| The currents | `RouterPreview::currents` (the words) and the `CurrentField` the search sailed in | The currents layer, the card's line, and the cross-check of a saved route |

**The search area is the edge of "exactly".** The file carries each model's forecast over the area the
search covered (`Comparison::area`, or the area of the single search), over the time from departure to the
last front plus 6 h. If the sender had a wider forecast loaded, they can still pan out and see wind beyond
the area while the receiver sees none. Carrying the sender's whole loaded forecast instead would make the
two match everywhere, at the cost of the sender's whole download (for ICON-EU over Europe, about 4.5 MB a
step). **Decided: the search area only** (decision 8). The router never looked outside it, and the chart
opens fitted to it.

### 2.3 Currents

`CurrentField` (`core/currents/field.rs`) blends layers: gridded forecasts (imported GRIB, Copernicus NW
Shelf, IBI, Med, Baltic, SMOC) and tidal atlases (`atlas::Phased`). The blend weights depend on each
layer's **original** bounds. To give the same stream at every point, the file carries the layers
themselves, not a resampled grid:

- each gridded layer: its `CurrentSource`, its original bounds and blend width, and its store cut to the
  passage's area and time;
- each atlas the passage touches: the `.isoatlas` file unchanged (0.2–5 MB on the website today), plus the
  tidal extremes that phase it: its reference port's and Brest's, over the passage's time;
- SMOC's residual, cut the same way.

The receiver builds a `CurrentField` from these with `CurrentField::of`. That field is used only while the
shared route or result is shown. The atlases are **not installed**: decision 2 of `currents-plan.md` (a
Shom zone is only ever installed by the user) stands. The Licence Ouverte allows passing them on with
credit, and the credit line already says "Shom" whenever an atlas is drawn. Copernicus data is passed on
under its licence, with the credit "E.U. Copernicus Marine Service Information" as now.

### 2.4 The polar

The file carries the polar a route was planned with, or a result searched with (`Comparison::polar`):
its table at full precision, its name, and its built-in id when it is one of `library::BUILTINS`. The
library writes tables to two decimals (`Polar::to_text`), so the file writes its own text with every digit
f64 needs; `Polar::parse` reads either form.

The polar has two jobs on the receiving device, kept apart:

- **The exact copy computes.** Sailing a saved route through the forecasts (`check_route`), the
  cross-check and Statistics use the table from the file, kept with the route's plan or the open result.
  Later edits to the receiver's library, or learning into it, cannot change what the shared route shows.
- **The library entry is what the user sees and can pick.** On opening the file, its polar is matched
  against every polar in the receiver's library (built-in, built-in as the user changed it, and their
  own), by table, not by name:
  - **Same table as one the receiver has**: that one is used. The route page and the card name it by the
    receiver's name for it, and nothing is added. Tables are compared in the library's two-decimal form,
    the precision the library keeps, so a sender's unchanged built-in polar matches the receiver's.
  - **No match**: it is added with `Library::save_as`, so it shows in the polars dialog in every shell.
    It is not made active. A toast says "Added the polar “First 31.7” to your polars". The name is the
    sender's. A built-in's name is translated, as the dialog shows it, so a sender's changed "Medium
    cruiser (11 m)" arrives as that name. When the receiver already has a polar of that name with a
    different table, the date is added: "First 31.7 (received 15 Dec)".

  - **A later version of a polar received before**: the sender's polar changes each time it learns
    (`perf`), so without this every route they share would bring another copy. A polar gets a share id
    the first time it is shared: a random 128-bit id, written as a `# share:` line in its library file
    beside `# name:`. A changed built-in polar's file gets the line too, and an unchanged built-in one
    needs none because its table matches. The copy added on the receiver keeps the same id. When a polar
    arrives whose table matches nothing but whose id is in the library, `Shell::confirm` asks:

    ```
    Replace the polar “First 31.7” with the one received?
    ```

    offering *Replace* or *Keep both*. It always asks, because the receiver may have made that polar
    active or let it learn from their own boat.
    - *Replace* saves over it with `Library::save`, keeping the receiver's id and name for it. It first
      calls `keep_previous`, so "Restore previous" in the polars dialog brings the old table back. If it
      is the active polar, it stays active with the new table.
    - *Keep both* adds it as a new polar under the dated name, without a share id, so the next version
      from the sender is again offered against the first copy.

  Matching runs in that order: table, then share id, then a new polar. It happens for both kinds of
  file: a result is never stored, but its polar is still added or replaced.

Re-routing on the receiver (a new search, not a replay) uses the receiver's active polar as always. That
is the received one only if they choose it in the dialog.

## 3. Measured sizes

### 3.1 Saved routes

**Method.** A throwaway program (not committed) loaded each model's cached forecast from
`~/.cache/isomar/weather` (runs of 2026-11-10: Biscay and Iberia, roughly 29–55 N, 15 W–4 E). It built a
`RoutePlan` for straight passages eastward at up to 6 kn with hourly nodes, and encoded each as the app
saves it. The cache holds wind U/V, gust, pressure, wave height, wave period and wave direction for GFS,
3-hourly over 16 days. It holds wind U/V only for IFS, AIFS and ICON-EU (routes leave pressure out of
whole-domain downloads, and no IFS wave run was current). The cached area limited the longest passage to
about 590 nm.

| Model | Passage | Fields | Values | Plan |
|---|---|---|---|---|
| GFS + GFS-Wave | 30 nm, 5 h | 39 | 13 k | 0.03 MB |
| | 120 nm, 20 h | 104 | 51 k | 0.12 MB |
| | 430 nm, 3 days | 280 | 298 k | 0.68 MB |
| | 590 nm, 5 days | 440 | 565 k | 1.26 MB |
| | 590 nm, the whole 16-day forecast | 1290 | 1.6 M | 3.50 MB |
| IFS | 430 nm, 3 days | 52 | 60 k | 0.13 MB |
| | 490 nm, 9 days | 122 | 151 k | 0.33 MB |
| AIFS | 430 nm, 3 days | 26 | 30 k | 0.07 MB |
| | 490 nm, 9 days | 76 | 94 k | 0.20 MB |
| ICON-EU (0.0625°) | 120 nm, 20 h | 18 | 131 k | 0.27 MB |
| | 430 nm, 3 days | 52 | 793 k | 1.72 MB |
| | 450 nm, all 104 h | 74 | 1.2 M | 2.50 MB |

The encoding costs about 2.2 bytes a value for every model. (Shuffled bytes, 16-bit values and time
differences were also tried: decision 4 settles that they are not used.)

**Ocean passage, extrapolated, not measured.** Canarias to Salvador on GFS: a box of 45° × 27° with the
margin, about 19 k cells a field, 129 steps, 7 parameters. That is about 17 M values, so **about 38 MB**.

### 3.2 Routing results

**Method.** `routebench` copied into the scratch program, with the four benchmark passages on the frozen
GFS forecast of 2026-11-02 (`testdata/bench-weather`, 3 days) and the cached land tiles. After each search
it encoded:
- the tree as f64 with a u32 parent, gzipped;
- the fronts and joins;
- the forecast cut to the search area and to departure − 6 h … last node + 6 h, as plans encode it;
- the land masks, one bit a cell, gzipped.

| Passage | Area | Tree | Fronts | GFS over the area | Land | **One model** |
|---|---|---|---|---|---|---|
| R20 Raz de Sein, 27 nm | 4.2° × 4.3° | 5.8 k nodes, 0.34 MB | < 0.01 MB | 0.05 MB | 0.02 MB | **0.4 MB** |
| R14 Almería–Gibraltar, 136 nm | 6.6° × 4.5° | 24 k, 0.98 MB | 0.03 MB | 0.14 MB | 0.01 MB | **1.2 MB** |
| R12 Liverpool–Hull by sea, 733 nm | 17.8° × 15.4° | 44 k, 1.81 MB | 0.04 MB | 3.01 MB | 0.03 MB | **4.9 MB** |
| R11 Chesapeake–Brittany, stopped after 2,700 nm when the 3-day forecast ended | 84.8° × 21.6° | 235 k, 9.56 MB | 0.26 MB | 51.5 MB | 0.06 MB | **61 MB** |

The tree costs about 40 bytes a node. The land mask is negligible.

**Several models, estimated from these figures** (the bench cache is GFS only). Each model adds its own
tree, about the same size as GFS's. IFS and AIFS forecasts are wind only, at the same 0.25° but 3- and
6-hourly, so about a sixth and a twelfth of GFS's over the same area and time. ICON-EU is about 16 times
as dense as GFS:
- R12 on GFS, IFS and AIFS: about 9 MB;
- the same with ICON-EU: about 35 MB (its forecast over 18° × 15° is the bulk);
- R11 on GFS, IFS and AIFS: about 95 MB, and more for a search that reaches the other side.

Currents add each layer cut to the area, plus whole atlases (up to about 5 MB each). The R20 case with
three Finistère atlases would add a few MB.

### 3.3 What this means for sending

Every saved coastal or offshore route, and every single-model result up to about 700 nm, fits in email.
Multi-model results with ICON-EU, and ocean passages, do not. AirDrop and Quick Share have no practical
limit. Messaging apps' limits vary and are often around 100 MB. Sharing warns above 20 MB:

```
This file is too big for most email. AirDrop, Quick Share or a messaging app will carry it.
```

## 4. The file

A `.mar` is a zip. Its entries:

| Entry | Compression | What |
|---|---|---|
| `manifest.json` | **stored, first** | Format, kind, versions, app, time created, and what each other entry is (below) |
| `routes.gpx` | deflate | Every route in the file (Route kind), or the route asked for and each model's best way (Result kind), as plain GPX |
| `plans/<n>.bin` | stored | `RoutePlan::encode()` of route *n* (Route kind) |
| `currents/<n>.bin` | stored | The current route *n* was planned in, or the result's (`share::parts::encode_currents`: each gridded layer with its source, original bounds, blend width and store; each atlas as its file bytes with the extremes phasing it; the residual) |
| `polars/<n>.csv` | deflate | A polar at full precision (§2.4), with its name, built-in id and share id in the manifest |
| `searches/<m>.bin` | stored | Model *m*'s search (Result kind, §5.2) |
| `paths.bin` | stored | Each model's best way, then each picked alternative's path (Result kind) |
| `forecasts/<m>.bin` | stored | One model's forecast over the area (Result kind), in the plan's field encoding (`weather::wire`) |
| `land.bin` | stored | The land masks (Result kind): bounds, resolution and cells one bit each, gzipped |

The exact routes travel in the manifest as JSON (GPX keeps seven decimals, so `routes.gpx` is only the
fallback); a route's ensemble check is a JSON value in the manifest too.

- **`manifest.json` first and stored**, so its name sits at byte 30, straight after the zip's first local
  header. The GNOME MIME rule (§7.4) can then recognise a `.mar` by content (`PK\3\4` at 0,
  `manifest.json` at 30), as ODF does with its `mimetype` entry. For example:

  ```json
  {"format":"isomar","kind":"result","version":1,"reader":1,"app":"0.7.3","created":"2026-12-15T10:00:00Z",
   "routes":[{"share_id":"9f…","plan":"plans/0.bin"}],
   "result":{"models":["gfs","ifs","aifs"],"focused":0,"selected":0,"clock":"…","alternatives":[…],
             "searches":["searches/0.bin","searches/1.bin","searches/2.bin"]},
   "polar":{"name":"First 31.7","builtin":null,"entry":"polar.csv"},"currents":{"label":"Copernicus NW Shelf","grids":[…],"atlases":[…]}}
  ```

- **`version`** is the format written. **`reader`** is the oldest reader version that understands it. A
  reader older than `reader` imports what it can from `routes.gpx` and says "Update Isomar to see this
  route's forecast and replay". A plan whose own version it does not know (`RoutePlan` rejects anything
  but `VERSION`) falls back the same way. Exactness (decision 3) means never showing a partial result as
  if it were whole: a Result the reader cannot fully read opens as routes, not as a card.
- **`share_id`**: a random 128-bit id in hex, made the first time a route is shared and kept with it, so
  receiving the same route again replaces it instead of making a copy (§6). Results have no share id:
  they are never stored, only shown.
- **Unknown entries are ignored**, so later versions can add parts without raising `reader`.
- **`routes.gpx` is a plain GPX.** Someone without Isomar can rename the file to `.zip` and load the
  routes into any plotter. Isomar's GPX extensions (`opencpn:arrival_radius`, `opencpn:planned_speed`)
  carry the rest of the `Route`.
- **MIME type `application/vnd.isomar.route`** (unregistered vendor type). It is deliberately not declared a
  subclass of `application/zip`, or file managers would offer to extract it. **Apple type
  `eu.6px.isomar.route`**, conforming to `public.data` and `public.content` (not `public.zip-archive`, which
  Files would unzip).
- **File name**: the route's name made safe for file systems, plus `.mar`. A result is named after the
  route asked for, with " (weather route)".

## 5. Encodings

### 5.1 Exact numbers

Decision 3 requires the receiver to compute what the sender computed. So every value travels at the
precision it has in memory: f64 for positions, times in milliseconds, courses, speeds and currents; f32
for forecast grids (their type in `Grid`); f64 with every digit for the polar (§2.4). Plan nodes today go through JSON (`plan::Wire`): serde_json
writes the shortest representation that reads back to the same f64, so that is exact too. Every reader is
tested by encoding, decoding and comparing bit for bit.

### 5.2 A search (`searches/<m>.bin`)

A gzipped JSON header followed by binary arrays, in the plan's style. The header holds the model, start,
destination, depart, lead, step, the arrival (`RouteResult`), horizon, stalled, nearest, and the best way
as tree indices. The arrays:
- the tree: per node, 10 f64 (lat, lon, time, COG, SOG, heading, TWS, TWD, current east, north), a
  motoring byte and a u32 parent (`u32::MAX` for none);
- the fronts: lengths, then indices;
- the joins, one byte each.

The best ways and the picked alternatives are stored as paths (`paths.bin`), with each alternative's colour
in the manifest, and rebuilt with `Alternative::new(path, dest, arrives)` as `alternatives::best` does, so
their statistics come out identical. (Rebuilding from tree indices was the first idea; a path is simpler
and the size is the same order as a front.)

### 5.3 Forecasts and land

A forecast entry is `RoutePlan`'s field encoding (JSON field headers, then little-endian f32), shared by
moving it out of `plan.rs` into `weather::wire`. A result carries, for each model searched and the model
it nests in (GFS for ICON-EU), the forecast cut to the area searched plus 2° (the margin a saved route's
plan keeps round its path) and to the time from 6 h before the departure to 6 h after the router's last
hour (`Settings::max_hours`), so a route saved from it and checked on every model meets the same values. The land entry is each
`RasterLand`'s bounds, resolution, columns, rows and cells one bit each. Its blocks are rebuilt on reading,
and its sea fields are worked out again when needed, as now.

## 6. Core and app

- **`core::nav::share`** (new):
  - `write_routes(…)` and `write_result(…)` take the in-memory parts; `read(bytes) -> Result<Shared,
    ShareError>` returns `Shared::Routes` or `Shared::Result` with warnings.
  - It uses the existing `zip` dependency, `nav::gpx`, `RoutePlan::decode` and the new
    `WeatherStore`, `Exploration`, `RasterLand`, `CurrentField` and polar encoders.
- **Reading untrusted files.** Today `RoutePlan::decode` trusts its database: it calls `read_to_end` on
  the gzip with no limit, so a small file could inflate to fill the memory. Every decoder gets limits,
  which protects the database path too:
  - the `.mar` at most 512 MB;
  - each entry read through `take` with a cap, because the sizes a zip declares can lie;
  - only entries the manifest names, and only names of the forms in §4, so no path from the file is ever
    joined to a local one;
  - a forecast entry inflates to at most 1 GB (R11 on three models is about 400 MB raw), with at most
    20 000 fields, 4 M cells a field and 256 M values in all;
  - at most 2 M tree nodes a search and 8 searches;
  - land rasters at most 64 M cells each;
  - positions finite and in range, times within ±50 years, indices in bounds (every parent earlier than
    its child, so the tree has no loops);
  - `routes.gpx` at most 16 MB and 10 000 points a route;
  - the manifest at most 256 KB.

  Every failure is an error the user can read ("This file is not an Isomar route", "This file is
  damaged"), never a panic. A test feeds each limit, truncated files, a zip bomb, a looping tree and
  random bytes.
- **Store** (schema 8): a nullable `routes.share_id TEXT` column, set when a route is first shared or
  received, and a `route_extras(route_id, kind, data)` table (deleted with the route) for what a route
  keeps beside its plan: `polar` (the exact text, its library id and name), `currents` (the field it was
  planned in, empty when none, so it plays back in no current anywhere), `ensemble` (the check, JSON) and
  `received` (when). Routes saved before keep showing what is loaded, as now.
- **Receiving a Route `.mar`:**
  - When no route has its `share_id`, insert the route, `save_plan` it, and keep its ensemble check and
    its currents and polar beside the plan. Then open its page and fit the chart to it. A toast says where
    it came from: "Received “Belle-Île” (GFS, run of 06 UTC 10 Nov)".
  - When a route already has that id, `Shell::confirm` asks "Replace “Belle-Île” with the route
    received?", offering *Replace* or *Keep both* (the copy then gets a new share id). Replace keeps the
    route's local id, so navigation that points to it carries on.
  - The currents, the polar and the ensemble check of a received route are stored with the plan, so its
    page and replay stay exact after a restart. So is the id of the library polar it matched or added.
    The ensemble check and the polar are saved for routes made on the device too, so sharing one is no
    different.
  - The polar is matched or added to the library as §2.4 says, for both kinds of file.
- **Receiving a Result `.mar`:**
  - `share::open_result` closes any preview, then puts the receiver's loaded forecasts for those models,
    and the receiver's `CurrentField`, aside in the preview (as `Replay` does with its one store).
  - It puts the file's forecasts and currents in their place, builds the `RouterPreview` with `runs`,
    `comparison`, `land`, `alts`, `selected`, the focus and the clock, and fits the chart to the area.
  - `close` puts back everything it set aside. Focusing another model (`focus_model`) shows that model's
    shared forecast, because it was put in `store_of(model)`.
  - Saving a route from it works as on the sender: the plan's forecast is cut from the shared store, and
    `check_route` sails it through every shared forecast with the shared polar and settings.
  - "Route again" from the card starts a new search with the receiver's own forecast, polar and land, and
    leaves the shared result: any search first closes a preview showing a shared forecast or current
    (`share::leave_shared`), including a saved route played back in the current it was planned in.
  - The forecasts are exchanged in memory only. A download that finishes while the card is open lands in
    the shared store and is lost when it closes, as the receiver's earlier store comes back.
- **`api`**:
  - `route_share {id, path?}` and `result_share {path?}` write the file as a job (in the cache's `share`
    folder without a path), then call `Shell::share_file(path, warning)`, where `warning` is the
    over-20-MB sentence; the FFI shells get it as `ISOMAR_UI_SHARE_FILE`. `share_file_name {id}` gives the
    name to offer in a save dialog;
  - `open_file {path}` reads the content, not the name: a zip with a manifest is opened as above, an XML
    file goes through the GPX import (decision 6).
  - `Shell::choose(heading, body, ok, other)` asks the Replace / Keep both questions; the FFI's
    `ISOMAR_UI_CONFIRM` carries the other button's label as `cancel`.
- **vm**: a `share` action on the route page and a "Share…" button on the router card
  (`Card::shareable`: single- and multi-model, not during a replay). `Card::received` and a sentence in its
  note say a result came from another device; `PlanInfo::received` says when a route was received and,
  for a snapshot, how old its forecast is.
- Strings through `i18n`; no new colours.

## 7. Shells

### 7.1 iOS and iPadOS (`IsomarTouch`)

- **Send**: "Share…" writes the file into a temporary folder, then presents `UIActivityViewController` (or
  `ShareLink` once the file exists). It offers AirDrop, Messages, Mail, WhatsApp, Signal and Save to Files.
  Writing a large result is a job (`isomar_app::jobs`), shown in the activity indicator, and the sheet opens
  when it ends.
- **Receive**:
  - in `project.yml`'s `info.properties`, add `UTExportedTypeDeclarations` (`eu.6px.isomar.route`,
    extension `mar`, MIME `application/vnd.isomar.route`);
  - add `CFBundleDocumentTypes` for it (rank `Owner`) and for `com.topografix.gpx` (rank `Alternate`);
  - set `LSSupportsOpeningDocumentsInPlace` to `NO`, so iOS copies the file into the app's Inbox;
  - handle it in `.onOpenURL`: copy it, call `open_file`, then delete the copy.

  AirDrop to an iPhone then opens Isomar straight away for a `.mar`, because only Isomar declares the
  type.
- Test on the simulator (drag a file onto it) and on the real iPhone with AirDrop from the Mac, without
  `ISOMAR_DEMO` on the phone.

### 7.2 macOS (`Isomar`)

- **Send**: "Share…" on the route page, the router card and in the File menu opens
  `NSSharingServicePicker` (AirDrop to the iPhone, Messages, Mail). "Export Route…" (a save dialog) goes
  beside Export GPX.
- **Receive**: the same type declarations in `macos/Isomar/Info.plist`, and `application(_:open:)` through
  the app delegate adaptor. Check whether SwiftUI's `.onOpenURL` receives file URLs on the macOS version the
  app targets, and use it if it does.

### 7.3 Android

- **Send**: write the file into `cacheDir/share/`, then offer `Intent.ACTION_SEND` with `EXTRA_STREAM` from
  a `FileProvider` (androidx.core is already a dependency; this needs a `<provider>` and its
  `file_paths.xml`), `FLAG_GRANT_READ_URI_PERMISSION` and `createChooser`. This offers Quick Share,
  Messages, WhatsApp, Gmail and Drive.
- **Receive**:
  - add intent filters on `MainActivity` for `ACTION_VIEW` and `ACTION_SEND`, with
    `application/vnd.isomar.route`, `application/gpx+xml` and `application/octet-stream`;
  - Android cannot match an extension on a `content://` link, and an unknown type arrives as octet-stream,
    so Isomar appears in the chooser for any unknown file. The content check turns away what is neither a
    route nor a GPX;
  - the activity is `singleTop`, so the intent arrives in `onCreate` or `onNewIntent`;
  - copy the `Uri` into `cacheDir/import/` as `importGpx` does now, then call `open_file`.
- Quick Share saves received files in Downloads, and tapping its notification opens the chooser. That and
  "Share to Isomar" from WhatsApp or Files are the two paths to test, on the emulator (`-gpu host`) and the
  phone.

### 7.4 GNOME

- **Send**: there is no share sheet on Linux. "Export Route…" and "Export Weather Route…" open a save
  dialog, and the file then goes by GSConnect/KDE Connect, a messaging app or a USB stick. The email
  portal (`org.freedesktop.portal.Email`, attachments as file descriptors) could add "Send by Email…" with
  no new dependency, through a gio D-Bus call.
- **Receive**:
  - add `data/eu._6px.isomar.mime.xml`, a shared-mime-info package: `application/vnd.isomar.route`, glob
    `*.mar`, and magic `PK\x03\x04` at 0 with `manifest.json` at 30;
  - add `MimeType=application/vnd.isomar.route;application/gpx+xml;` to the `.desktop` file;
  - install both in the Flatpak, which exports `share/mime/packages/<app id>.xml`;
  - set `ApplicationFlags::HANDLES_OPEN` and route `connect_open` to `open_file`.

  `isomar route.mar` from a terminal then works too.

## 8. Phasing

1. **Saved routes, core.**
   - `nav::share` for the Route kind, `WeatherStore::encode/decode` moved out of `plan.rs`, and hardened
     decoders.
   - Store the ensemble check, currents and polar beside a plan; the currents encoder (grids, atlases,
     tides) and the polar CSV.
   - `routes.share_id`, `route_share` and `open_file` with GPX.
   - Tests:
     - round trips bit for bit: plan, currents, polar, ensemble;
     - a received polar: matching a built-in one, a changed built-in one and a user's one, so nothing is
       added; added when new; given the date when only the name matches; never made active;
     - a later version of a received polar: the question asked; Replace keeping the receiver's id and
       name, with "Restore previous" bringing the old table back, and leaving it active if it was;
       Keep both adding a dated copy without a share id;
     - a newer `reader` falling back to the GPX;
     - the same share id twice;
     - the hostile files of §6;
     - the vm of the route page and Statistics being equal on the sending and receiving `AppState`.
2. **Results, core.**
   - The `Exploration` and `RasterLand` encoders, `write_result`, `result_share`, `router::open_shared`,
     and putting the receiver's forecasts aside and back.
   - The test: route R12 on two synthetic models in one `AppState`, share it, open it in a second, and
     compare the router card's vm, the cross-check, and a frame drawn by `Engine::draw` at three clock
     times. They must be identical. Saving a route on each side must give the same points and plan.
   - Measure a multi-model ocean result once forecasts for one are cached.
3. **Apple.** Type declarations, Share, and receiving on iOS, iPadOS and macOS. Done when a route and a
   result go by AirDrop from the Mac to the iPhone and back, with the same screens on both.
4. **Android.** FileProvider, the chooser, intent filters. Done when both kinds go by Quick Share between
   two Android devices, and by WhatsApp between Android and iPhone.
5. **GNOME.** MIME package, `.desktop`, `HANDLES_OPEN`, the two exports, and perhaps the email portal.
   Done when a `.mar` mailed from the iPhone opens from Files on the desktop.
6. **Later.** Tracks; a best-departure scan as a third kind; a QR code for a route without its forecast
   (points and departure fit in a few hundred bytes).

## 9. Open questions

None. The owner settled the last two on 2026-12-15 (decisions 7 and 8).

## 10. Risks

- **A stale forecast taken for a fresh one.** A shared route or result is a snapshot. The card and the
  route page must make its age plain on the receiving device, where the user did not see it being made:
  "Shared on <date>, forecast <age> old" while the forecast is older than the departure.
- **Confusion about what is shared.** The receiver gets a copy, and editing it does not change the
  sender's. The toast and the route page say "received", and the user guide says there is no sync.
- **Exactness drifts.** Any new thing the card or route page reads from local state breaks decision 3
  silently. The phase 1 and 2 tests (the vm and a drawn frame compared across two `AppState`s) catch it;
  a feature that adds such a read must add its data to the file.
- **Large files.** By decision 4, multi-model results with ICON-EU and ocean passages run to tens of MB,
  and ocean multi-model results to about 100 MB. Writing them is a job; reading them is a job with the
  card opening at its end. Memory on the receiving phone: R11 on three models is about 400 MB of f32 once
  read, as it was on the sender.
- **Android's chooser for every unknown file.** Claiming `application/octet-stream` is what other plotters
  do, but some users will find Isomar listed for a PDF from a strange source. The content check keeps that
  harmless.
- **ICON-EU saved plans** (existing, not caused by this feature): a route saved on ICON-EU keeps only
  ICON-EU fields (`flows::routing` passes `store_of(model)`), not the GFS that nests it. Past ICON-EU's end
  or outside its area, its replay has no wind on the sender's device either. A shared route copies that
  gap, so the two devices still match. A shared result carries GFS too (§2.2), so it does not have the
  gap. Fixing the saved plan is a separate change.
