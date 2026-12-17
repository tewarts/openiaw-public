//! The EPROM screen's state: the image loaded (iaw-core's eprom inspector), the map shown, and the live cell.

use crate::{App, MapCell, MapRow, TableLine, strings};
use iaw_core::eprom::{Image, MapView};
use iaw_core::families::Families;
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
}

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
