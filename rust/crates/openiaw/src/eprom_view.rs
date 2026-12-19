//! The EPROM screen's state: the image loaded (iaw-core's eprom inspector), the map shown, and the live cell; and
//! the measured AFR table: wideband readings by injection map cell, from the live wideband, recordings and other
//! programs' wideband logs.

use crate::{App, MapCell, MapRow, TableLine, strings};
use iaw_core::eprom::{Image, MapView};
use iaw_core::families::Families;
use iaw_core::logfile;
use iaw_core::wideband::{self, AfrTable, Point};
use slint::{ModelRc, VecModel};
use std::cell::RefCell;
use std::path::Path;

#[derive(Default)]
struct View {
    image: Option<Image>,
    maps: Vec<MapView>,
    index: usize,
    /// the engine now: rpm and manifold pressure in mbar, from the live values
    live: Option<(f64, f64)>,
    shown_cell: Option<(usize, usize)>,
    /// every AFR sample gathered, so the table can be binned again when the axes change (another image)
    points: Vec<Point>,
    table: AfrTable,
    /// the time of the last live wideband reading taken (a reading is taken once)
    last_live_at: f64,
    /// where the samples came from
    sources: Vec<String>,
    afr_cell: Option<(usize, usize)>,
}

/// More samples than this: the oldest are dropped (a long drive at 12 readings a second is about 40,000 an hour).
const MAX_POINTS: usize = 500_000;

thread_local! {
    static VIEW: RefCell<View> = RefCell::new(View::default());
}

pub fn load(app: &App, families: &Families, path: &Path) {
    match Image::load(path) {
        Err(e) => {
            app.set_eprom_error(e.into());
        }
        Ok(image) => {
            app.set_eprom_error("".into());
            app.set_eprom_file(format!("{}{}", image.name, image.size_note).into());
            app.set_eprom_findings(strings(image.findings(families)));
            let table: Vec<TableLine> = image
                .read_table(families)
                .into_iter()
                .map(|r| TableLine {
                    cmd: format!("0x{:02X}", r.cmd).into(),
                    ram: format!("${:04X}", r.ptr).into(),
                    reads: r.reads.into(),
                    compared: r.compared.into(),
                })
                .collect();
            app.set_eprom_table(ModelRc::new(VecModel::from(table)));
            let maps = image.maps();
            app.set_eprom_map_names(strings(maps.iter().map(|m| m.spec.name.to_string())));
            VIEW.with(|v| {
                let mut v = v.borrow_mut();
                v.maps = maps;
                v.image = Some(image);
                v.index = 0;
                v.shown_cell = None;
                show(&mut v, app);
                rebin(&mut v);
                show_afr(&mut v, app);
            });
        }
    }
}

pub fn pick(app: &App, index: usize) {
    VIEW.with(|v| {
        let mut v = v.borrow_mut();
        if index < v.maps.len() {
            v.index = index;
            v.shown_cell = None;
            show(&mut v, app);
        }
    });
}

/// The engine now (None: no fresh rpm or pressure, or no session). Redraws only when the cell changes.
pub fn live(app: &App, now: Option<(f64, f64)>) {
    VIEW.with(|v| {
        let mut v = v.borrow_mut();
        v.live = now;
        // no engine data: the measured AFR table outlines no cell
        if now.is_none() && v.afr_cell.is_some() {
            v.afr_cell = None;
            show_afr(&mut v, app);
        }
        let Some(map) = v.maps.get(v.index) else { return };
        let cell = now.map(|(rpm, mbar)| {
            let (r, c, _, _) = map.locate(rpm, mbar);
            (r, c)
        });
        if cell != v.shown_cell {
            show(&mut v, app);
        } else {
            set_live_text(&v, app);
        }
    });
}

fn set_live_text(v: &View, app: &App) {
    let Some(map) = v.maps.get(v.index) else { return };
    let text = match v.live {
        None => "Connect to see where the engine is on the map: its 2 x 2 block of cells is outlined.".to_string(),
        Some((rpm, mbar)) => {
            let (r, c, _, _) = map.locate(rpm, mbar);
            let value = map.value_at(rpm, mbar) / map.spec.cell_div;
            format!(
                "Engine now: {rpm:.0} rpm, {mbar:.0} mbar. Row {r} ({:.2} bar), column {c} ({} rpm); the map gives about {} {} here.",
                map.map_bar[r],
                map.rpm[c],
                if map.spec.cell_div == 1.0 { format!("{value:.0}") } else { format!("{value:.1}") },
                map.spec.unit
            )
        }
    };
    app.set_eprom_live_text(text.into());
}

fn show(v: &mut View, app: &App) {
    let Some(map) = v.maps.get(v.index) else {
        app.set_eprom_rows(ModelRc::new(VecModel::from(Vec::<MapRow>::new())));
        return;
    };
    let s = map.spec;
    app.set_eprom_map_index(v.index as i32);
    app.set_eprom_map_title(format!("{} map, {} x {} at 0x{:04X} ({})", s.name, s.rows, s.cols, s.cells, s.unit).into());
    app.set_eprom_rpm(strings(map.rpm.iter().map(|r| r.to_string())));
    let lo = map.raw.iter().flatten().copied().min().unwrap_or(0);
    let hi = map.raw.iter().flatten().copied().max().unwrap_or(1);
    // a blank map (every cell 0xFF) has no spread: shade it flat, never divide by zero or overflow
    let span = f32::from(hi.saturating_sub(lo).max(1));
    let block = v.live.map(|(rpm, mbar)| {
        let (r, c, _, _) = map.locate(rpm, mbar);
        (r, c)
    });
    let rows: Vec<MapRow> = (0..s.rows)
        .map(|r| MapRow {
            label: format!("{:.2}", map.map_bar[r]).into(),
            cells: ModelRc::new(VecModel::from(
                (0..s.cols)
                    .map(|c| MapCell {
                        text: if s.cell_div == 1.0 { map.raw[r][c].to_string() } else { format!("{:.1}", map.value(r, c)) }.into(),
                        shade: f32::from(map.raw[r][c] - lo) / span,
                        live: block.is_some_and(|(br, bc)| (r == br || r == (br + 1).min(s.rows - 1)) && (c == bc || c == (bc + 1).min(s.cols - 1))),
                    })
                    .collect::<Vec<_>>(),
            )),
        })
        .collect();
    app.set_eprom_rows(ModelRc::new(VecModel::from(rows)));
    v.shown_cell = block;
    set_live_text(v, app);
}

// ---- the measured AFR table -------------------------------------------------------------------------------------

/// The injection map of the image loaded, whose axes the table uses; else the plain grid.
fn injection(v: &View) -> Option<&MapView> {
    v.maps.iter().find(|m| m.spec.name == "Injection")
}

/// The cell nearest to the engine's point: (row, column) as the map shows them.
fn cell_of(v: &View, rpm: f64, mbar: f64) -> (usize, usize) {
    match injection(v) {
        Some(map) => {
            let (r, c, rf, cf) = map.locate(rpm, mbar);
            ((r + usize::from(rf > 0.5)).min(map.spec.rows - 1), (c + usize::from(cf > 0.5)).min(map.spec.cols - 1))
        }
        None => {
            let (rpm_axis, mbar_axis) = wideband::plain_axes();
            (wideband::nearest(&mbar_axis, mbar), wideband::nearest(&rpm_axis, rpm))
        }
    }
}

fn rebin(v: &mut View) {
    let mut table = AfrTable::default();
    for p in &v.points {
        let (r, c) = cell_of(v, p.rpm, p.mbar);
        table.add(r, c, p.afr);
    }
    v.table = table;
}

fn add_point(v: &mut View, p: Point) {
    if v.points.len() >= MAX_POINTS {
        v.points.drain(..MAX_POINTS / 10);
        v.points.push(p);
        rebin(v);
        return;
    }
    let (r, c) = cell_of(v, p.rpm, p.mbar);
    v.table.add(r, c, p.afr);
    v.points.push(p);
}

/// A live wideband reading with the engine's speed and pressure; `at`: the reading's time (taken once).
pub fn add_live_afr(app: &App, rpm: f64, mbar: f64, afr: f64, at: f64) {
    VIEW.with(|v| {
        let mut v = v.borrow_mut();
        if at == v.last_live_at {
            return;
        }
        v.last_live_at = at;
        if !v.sources.iter().any(|s| s == "the live wideband") {
            v.sources.push("the live wideband".into());
        }
        add_point(&mut v, Point { rpm, mbar, afr });
        let cell = cell_of(&v, rpm, mbar);
        // redraw at most once a second, or at once when the engine moves to another cell
        if cell != v.afr_cell.unwrap_or((usize::MAX, 0)) || v.points.len() % 12 == 0 {
            v.afr_cell = Some(cell);
            show_afr(&mut v, app);
        }
    });
}

pub fn clear_afr(app: &App) {
    VIEW.with(|v| {
        let mut v = v.borrow_mut();
        v.points.clear();
        v.sources.clear();
        v.table = AfrTable::default();
        v.afr_cell = None;
        show_afr(&mut v, app);
    });
}

/// Adds an OpenIAW recording (its wideband columns) or another program's wideband log (CSV). Returns what was
/// added, for the screen.
pub fn add_file(app: &App, path: &Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let text = match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).to_string(),
        Err(e) => return format!("Could not read {name}: {e}"),
    };
    let found = if text.trim_start_matches('\u{feff}').starts_with(logfile::MAGIC) {
        from_recording(&text)
    } else {
        wideband::read_csv_log(&text).map(|i| (i.points, i.notes.join(" "), i.skipped))
    };
    match found {
        Err(e) => format!("Nothing added from {name}: {e}"),
        Ok((points, note, skipped)) => {
            let n = points.len();
            VIEW.with(|v| {
                let mut v = v.borrow_mut();
                for p in points {
                    add_point(&mut v, p);
                }
                v.sources.push(name.clone());
                v.afr_cell = None;
                show_afr(&mut v, app);
            });
            let skipped = if skipped > 0 { format!(" {skipped} rows without all three were left out.") } else { String::new() };
            format!("Added {n} readings from {name}. {note}{skipped}")
        }
    }
}

/// The rows of a recording with engine speed, manifold pressure and a fresh wideband AFR together.
fn from_recording(text: &str) -> Result<(Vec<Point>, String, usize), String> {
    let log = logfile::read_log(std::io::Cursor::new(text)).map_err(|e| e.to_string())?;
    if !log.reads.iter().any(|r| r == wideband::AFR_READ) {
        return Err("this recording was made without a wideband running, so it has no AFR".into());
    }
    // the pressure's unit, from the units line (map=mmHg for the early IAW)
    let unit = log
        .get("units")
        .and_then(|u| u.split(", ").find_map(|kv| kv.strip_prefix("map=")))
        .unwrap_or("mbar")
        .to_string();
    let mut points = Vec::new();
    let mut skipped = 0;
    // a row is written for every poll, faster than the wideband sends: each wideband reading (its own time) once
    let mut last_t = None;
    for row in log.data_rows() {
        let v = |n: &str| row.values.get(n).map(|x| x.value);
        let wb_t = row.values.get(wideband::AFR_READ).map(|x| x.t);
        if wb_t.is_some() && wb_t == last_t {
            continue;
        }
        match (v("rpm"), v("map"), v(wideband::AFR_READ)) {
            (Some(rpm), Some(map), Some(afr)) if rpm > 0.0 => {
                last_t = wb_t;
                points.push(Point { rpm, mbar: crate::tiles::display_value(map, &unit).0, afr });
            }
            _ => skipped += 1,
        }
    }
    if points.is_empty() {
        return Err("no row has the engine running with a wideband reading".into());
    }
    Ok((points, format!("The recording's manifold pressure is in {unit}, shown here in bar."), skipped))
}

/// Draws the measured AFR table: each cell's mean AFR, shaded darker the richer it is; the engine's cell outlined.
fn show_afr(v: &mut View, app: &App) {
    let (rpm_labels, row_labels, rows, cols, axes) = match injection(v) {
        Some(map) => (
            map.rpm.iter().map(|r| r.to_string()).collect::<Vec<_>>(),
            map.map_bar.iter().map(|b| format!("{b:.2}")).collect::<Vec<_>>(),
            map.spec.rows,
            map.spec.cols,
            format!("the injection map's own cells, from {}", v.image.as_ref().map_or(String::new(), |i| i.name.clone())),
        ),
        None => {
            let (r, m) = wideband::plain_axes();
            (
                r.iter().map(|x| format!("{x:.0}")).collect(),
                m.iter().map(|x| format!("{:.2}", x / 1000.0)).collect(),
                m.len(),
                r.len(),
                "a plain grid (open an EPROM image to use its injection map's own cells)".to_string(),
            )
        }
    };
    let n = v.table.samples();
    app.set_afr_title(format!("Measured AFR by map cell ({n} readings)").into());
    let from = if v.sources.is_empty() { String::new() } else { format!(" From: {}.", v.sources.join(", ")) };
    app.set_afr_text(
        format!(
            "The mean wideband AFR (petrol, 14.7 x lambda) in each cell, binned by engine speed and manifold pressure on {axes}. While a wideband and the ECU are both connected, every reading is added to the cell the engine is in, outlined. A cell with fewer than 5 readings is shown in brackets.{from}"
        )
        .into(),
    );
    if n == 0 {
        app.set_afr_rows(ModelRc::new(VecModel::from(Vec::<MapRow>::new())));
        return;
    }
    let live = v.afr_cell;
    app.set_afr_rpm(strings(rpm_labels));
    let table: Vec<MapRow> = (0..rows)
        .map(|r| MapRow {
            label: row_labels[r].clone().into(),
            cells: ModelRc::new(VecModel::from(
                (0..cols)
                    .map(|c| {
                        let cell = v.table.get(r, c);
                        let mean = cell.and_then(|x| x.mean());
                        MapCell {
                            text: match (cell, mean) {
                                (Some(x), Some(m)) if x.n < 5 => format!("({m:.1})"),
                                (_, Some(m)) => format!("{m:.1}"),
                                _ => String::new(),
                            }
                            .into(),
                            // richer is darker: 16 AFR and leaner white, 11 and richer the darkest
                            shade: mean.map_or(0.0, |m| ((16.0 - m) / 5.0).clamp(0.0, 1.0) as f32),
                            live: live == Some((r, c)),
                        }
                    })
                    .collect::<Vec<_>>(),
            )),
        })
        .collect();
    app.set_afr_rows(ModelRc::new(VecModel::from(table)));
}

/// The table's first drawing (its title and words), before anything is added.
pub fn init_afr(app: &App) {
    VIEW.with(|v| show_afr(&mut v.borrow_mut(), app));
}
