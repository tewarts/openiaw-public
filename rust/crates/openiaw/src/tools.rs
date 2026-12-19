//! Two windows that need no car: the VIN decoder (opened from the Connect screen) and the raw capture reader
//! (opened from the recordings list, or "Open a recording or capture kept elsewhere").

use crate::{CaptureRow, CaptureWindow, VinLine, VinWindow};
use iaw_core::capread::{self, Dir};
use iaw_core::families::Families;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;

thread_local! {
    static VIN: RefCell<Option<VinWindow>> = const { RefCell::new(None) };
    static CAPTURE: RefCell<Option<(CaptureWindow, String)>> = const { RefCell::new(None) };
}

fn vin_lines(text: &str) -> ModelRc<VinLine> {
    let lines: Vec<VinLine> = iaw_core::vin::decode(text)
        .into_iter()
        .map(|l| VinLine { label: l.label.into(), value: l.value.into(), warn: l.warn })
        .collect();
    ModelRc::new(VecModel::from(lines))
}

/// Opens the VIN decoder, or brings it forward.
pub fn open_vin() -> Result<(), slint::PlatformError> {
    let existing = VIN.with(|v| v.borrow().as_ref().map(|w| w.clone_strong()));
    let w = match existing {
        Some(w) => w,
        None => {
            let w = VinWindow::new()?;
            let me = w.as_weak();
            w.on_edited(move |text| {
                if let Some(w) = me.upgrade() {
                    w.set_lines(vin_lines(&text));
                }
            });
            let me = w.as_weak();
            w.on_copy(move || {
                let Some(w) = me.upgrade() else { return };
                let mut out = vec![format!("VIN {}", iaw_core::vin::normalise(&w.get_vin()))];
                out.extend(iaw_core::vin::decode(&w.get_vin()).into_iter().map(|l| format!("{}: {}", l.label, l.value)));
                let _ = arboard::Clipboard::new().and_then(|mut c| c.set_text(out.join("\n")));
            });
            VIN.with(|v| *v.borrow_mut() = Some(w.clone_strong()));
            w
        }
    };
    w.show()
}

/// The VIN decoder, for the screen self-checks.
pub fn vin_window() -> Option<VinWindow> {
    VIN.with(|v| v.borrow().as_ref().map(|w| w.clone_strong()))
}

/// Whether `path` is a raw capture (by its first line), not a recording.
pub fn is_capture(path: &Path) -> bool {
    use std::io::{BufRead, BufReader};
    let Ok(f) = std::fs::File::open(path) else { return false };
    let mut first = String::new();
    BufReader::new(f).read_line(&mut first).is_ok() && capread::is_capture(&first)
}

/// Reads a capture into the capture window and shows it. An unreadable file is said in the window.
pub fn open_capture(path: &Path, families: &Arc<Families>) -> Result<(), slint::PlatformError> {
    let existing = CAPTURE.with(|c| c.borrow().as_ref().map(|(w, _)| w.clone_strong()));
    let w = match existing {
        Some(w) => w,
        None => {
            let w = CaptureWindow::new()?;
            w.on_copy(|| {
                CAPTURE.with(|c| {
                    if let Some((_, text)) = c.borrow().as_ref() {
                        let _ = arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.clone()));
                    }
                });
            });
            CAPTURE.with(|c| *c.borrow_mut() = Some((w.clone_strong(), String::new())));
            w
        }
    };
    w.set_file(path.display().to_string().into());
    let read = std::fs::read(path)
        .map_err(|e| format!("{} could not be read: {e}", path.display()))
        .and_then(|bytes| capread::read(&String::from_utf8_lossy(&bytes), Some(families)));
    let (summary, rows, text) = match read {
        Ok(c) => {
            let rows: Vec<CaptureRow> = c
                .rows
                .iter()
                .map(|r| CaptureRow {
                    time: format!("{:.1}", r.time_ms).into(),
                    dir: match r.dir {
                        Dir::Sent => 0,
                        Dir::Received => 1,
                        Dir::Event => 2,
                    },
                    bytes: r.bytes.clone().into(),
                    meaning: r.meaning.clone().into(),
                    warn: r.warn,
                })
                .collect();
            (c.summary.clone(), rows, capread::to_text(&c))
        }
        Err(e) => (vec![e.clone()], Vec::new(), e),
    };
    w.set_summary(ModelRc::new(VecModel::from(summary.into_iter().map(SharedString::from).collect::<Vec<_>>())));
    w.set_rows(ModelRc::new(VecModel::from(rows)));
    CAPTURE.with(|c| {
        if let Some(slot) = c.borrow_mut().as_mut() {
            slot.1 = text;
        }
    });
    w.show()
}

/// The capture window, for the screen self-checks.
pub fn capture_window() -> Option<CaptureWindow> {
    CAPTURE.with(|c| c.borrow().as_ref().map(|(w, _)| w.clone_strong()))
}

/// Closes both windows (the main window is closing).
pub fn hide_all() {
    if let Some(w) = vin_window() {
        let _ = w.hide();
    }
    if let Some(w) = capture_window() {
        let _ = w.hide();
    }
}
