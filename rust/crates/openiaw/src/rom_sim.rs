//! "Simulator: your EPROM image": a real early-IAW EPROM running on the emulator (iaw_sim::rom), in real time,
//! behind the same Port as a car. The Connect screen picks the image and checks the emulator can run it; while
//! connected, the controls turn the key, drive the engine speed and the sensor inputs (the ADC readings the ROM
//! converts itself) and pull the lead. Ported from the former Python version's "Simulated ECU (ROM)" mode.

use crate::{App, MainWindow, RomAdc};
use iaw_sim::rom::{ADC_CHANNELS, EarlyIawEcu, KOEO_ADC, RomShared, RomState, check_rom, keep_running};
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const PATH_KEY: &str = "rom_path";
const PULL_S: f64 = 5.0;

thread_local! {
    static RUNNING: RefCell<Option<(RomShared, Arc<AtomicBool>)>> = const { RefCell::new(None) };
}

fn adc_rows() -> Vec<RomAdc> {
    ADC_CHANNELS
        .iter()
        .map(|(ch, label, _)| {
            let raw = KOEO_ADC.iter().find(|k| k.0 == *ch).map_or(0x80, |k| k.1);
            RomAdc { channel: *ch as i32, label: (*label).into(), raw: raw as f32 }
        })
        .collect()
}

/// The image to run: the one chosen last, else the stock 16v from MARELLI_ROM_DIR.
fn default_path() -> String {
    if let Some(p) = crate::prefs::get_str(PATH_KEY).filter(|p| std::path::Path::new(p).is_file()) {
        return p;
    }
    std::env::var_os("MARELLI_ROM_DIR")
        .map(|d| PathBuf::from(d).join("i16VMK1.bin"))
        .filter(|p| p.is_file())
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

fn check(app: &App) {
    let path = app.get_rom_path().to_string();
    let text = if path.is_empty() {
        "Choose the EPROM image (.bin) for the simulated ECU. The emulator runs the early IAW: 16v, 16v Mk2, Evo 1, 8v Kat and Evo 8v Kat images.".to_string()
    } else {
        match std::fs::read(&path) {
            Err(e) => format!("Could not read {path}: {e}"),
            Ok(bytes) => crate::display::with_families(|f| match check_rom(&bytes, f) {
                Ok((_, words)) => words,
                Err(e) => e,
            }),
        }
    };
    app.set_rom_check_text(text.into());
}

/// Starts the emulator for a connection: the ECU powers up when the program first listens.
pub fn start(app: &App) -> Result<RomShared, String> {
    stopped();
    let path = app.get_rom_path().to_string();
    if path.is_empty() {
        return Err("Choose the EPROM image for the ROM simulator first.".into());
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("Could not read {path}: {e}"))?;
    crate::display::with_families(|f| check_rom(&bytes, f))?;
    let mut ecu = EarlyIawEcu::new(&bytes)?;
    for row in app.get_rom_adc().iter() {
        ecu.board.adc[row.channel.clamp(0, 15) as usize] = row.raw.round().clamp(0.0, 255.0) as u8;
    }
    let mut st = RomState::new(ecu);
    st.key_on_pending = true;
    let shared = st.shared();
    let stop = Arc::new(AtomicBool::new(false));
    keep_running(&shared, stop.clone());
    RUNNING.with(|r| *r.borrow_mut() = Some((shared.clone(), stop)));
    app.set_rom_key_on(true);
    app.set_rom_rpm(0.0);
    Ok(shared)
}

/// The connection ended: the emulator stops.
pub fn stopped() {
    RUNNING.with(|r| {
        if let Some((_, stop)) = r.borrow_mut().take() {
            stop.store(true, Ordering::Relaxed);
        }
    });
}

fn with_ecu(f: impl FnOnce(&mut RomState)) {
    RUNNING.with(|r| {
        if let Some((shared, _)) = r.borrow().as_ref() {
            f(&mut shared.lock().unwrap_or_else(|e| e.into_inner()));
        }
    });
}

fn status() -> Option<String> {
    RUNNING.with(|r| {
        let r = r.borrow();
        let (shared, _) = r.as_ref()?;
        let s = shared.lock().ok()?;
        let mut text = if s.ecu.powered {
            if s.ecu.rpm > 0.0 { format!("Key on, engine at {:.0} rpm.", s.ecu.rpm) } else { "Key on, engine stopped.".into() }
        } else {
            "Key off.".into()
        };
        if s.cut_until.is_some_and(|t| Instant::now() < t) {
            text += " The lead is pulled.";
        }
        if let Some(e) = &s.crashed {
            text += &format!(" The emulator stopped: {e}.");
        } else if s.behind_s > 0.5 {
            text += &format!(" The emulator has fallen {:.1} s behind real time (a busy PC).", s.behind_s);
        }
        Some(text)
    })
}

pub fn setup(window: &MainWindow) {
    let app = window.global::<App>();
    app.set_rom_index(crate::ROM_INDEX as i32);
    app.set_rom_path(default_path().into());
    app.set_rom_adc(ModelRc::new(VecModel::from(adc_rows())));
    check(&app);

    let weak = window.as_weak();
    app.on_rom_choose(move || {
        let w = weak.unwrap();
        let app = w.global::<App>();
        let mut dialog = rfd::FileDialog::new().add_filter("EPROM image", &["bin", "BIN"]).set_title("The EPROM image to simulate");
        let current = app.get_rom_path().to_string();
        if let Some(dir) = std::path::Path::new(&current).parent().filter(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(p) = dialog.pick_file() {
            let p = p.display().to_string();
            app.set_rom_path(p.clone().into());
            if !crate::snapshot::running() {
                crate::prefs::put(PATH_KEY, p.into());
            }
            check(&app);
        }
    });
    let weak = window.as_weak();
    app.on_rom_choose_checked(move || {
        let w = weak.unwrap();
        check(&w.global::<App>());
    });
    app.on_rom_key(move |on| {
        with_ecu(|s| if on { s.key_on() } else { s.key_off() });
    });
    let weak = window.as_weak();
    app.on_rom_rpm_changed(move || {
        let w = weak.unwrap();
        let rpm = f64::from(w.global::<App>().get_rom_rpm());
        with_ecu(|s| {
            if s.ecu.powered {
                s.ecu.set_rpm(rpm);
            }
        });
    });
    app.on_rom_adc_changed(move |ch, raw| {
        with_ecu(|s| s.ecu.board.adc[ch.clamp(0, 15) as usize] = raw.round().clamp(0.0, 255.0) as u8);
    });
    app.on_rom_pull_lead(move || {
        with_ecu(|s| s.cut_until = Some(Instant::now() + Duration::from_secs_f64(PULL_S)));
    });

    // the status line under the controls
    let weak = window.as_weak();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        if app.get_rom_controls() {
            let text = status().unwrap_or_default();
            if app.get_rom_status() != text.as_str() {
                app.set_rom_status(text.into());
            }
        }
    });
    std::mem::forget(timer);
}
