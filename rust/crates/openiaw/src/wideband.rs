//! The wideband lead: a lambda controller read on its own serial port and thread, beside the ECU (iaw-core's
//! wideband module decodes it). The latest reading is merged into every ECU snapshot, so it shows on the Live
//! values and the dashboard and goes into recordings like any other read.

use iaw_core::link::open_port;
use iaw_core::poller::{Reading, Snapshot};
use iaw_core::wideband::{self, Decoder, FRESH_S, Kind, Sample, Status};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// No bytes, or no readings, for this long: say so.
const QUIET_S: f64 = 2.5;

#[derive(Default)]
struct Shared {
    running: bool,
    /// what is read: the controller, and the port
    label: String,
    /// the serial port held (None: the simulated controller)
    port: Option<String>,
    latest: Option<(Sample, Instant)>,
    text: String,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { running: false, label: String::new(), port: None, latest: None, text: String::new() });
/// Moves on at every start and stop: a reader thread ends when it no longer holds the current number.
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn shared() -> std::sync::MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts reading: `kind` None is the simulated controller (no port).
pub fn start(kind: Option<Kind>, port: Option<String>) {
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let label = match (kind, &port) {
        (Some(k), Some(p)) => format!("{} on {p}", k.label()),
        _ => "the simulated controller".to_string(),
    };
    {
        let mut s = shared();
        s.running = true;
        s.latest = None;
        s.text = format!("Opening {label}...");
        s.label = label;
        s.port = port.clone();
    }
    let spawned = std::thread::Builder::new().name("wideband".into()).spawn(move || match (kind, port) {
        (Some(k), Some(p)) => read_serial(generation, k, &p),
        _ => simulate(generation),
    });
    if let Err(e) = spawned {
        let mut s = shared();
        s.running = false;
        s.text = format!("Could not start the wideband reader: {e}");
    }
}

pub fn stop() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    let mut s = shared();
    s.running = false;
    s.latest = None;
    s.text.clear();
}

pub fn running() -> bool {
    shared().running
}

/// The serial port the wideband is read on, while it runs (None too for the simulated controller).
pub fn port() -> Option<String> {
    let s = shared();
    if s.running { s.port.clone() } else { None }
}

pub fn label() -> String {
    shared().label.clone()
}

/// (running, the latest reading and its age in seconds, what the lead is doing)
pub fn view() -> (bool, Option<(Sample, f64)>, String) {
    let s = shared();
    (s.running, s.latest.map(|(x, at)| (x, at.elapsed().as_secs_f64())), s.text.clone())
}

/// The latest reading as text for the screens: "14.7 AFR   lambda 1.00", or what the sensor is doing.
pub fn reading_text(sample: Option<(Sample, f64)>) -> String {
    match sample {
        Some((s, age)) if age <= FRESH_S => match (s.afr(), s.lambda) {
            (Some(afr), Some(l)) => format!("{afr:.1} AFR   lambda {l:.2}"),
            _ => s.status.words(),
        },
        _ => String::new(),
    }
}

/// The status of the latest reading, when it is not a lambda (warming up, free air, fault).
pub fn status_note() -> Option<String> {
    let s = shared();
    let (x, at) = s.latest?;
    (at.elapsed().as_secs_f64() <= FRESH_S && x.status != Status::Ready).then(|| x.status.words())
}

/// Puts the latest wideband reading into an ECU snapshot, as the reads wideband_afr and wideband_lambda. `now`
/// is the session clock's time, which the snapshot's times are in.
pub fn merge(snap: &mut Snapshot, now: f64) {
    let s = shared();
    if !s.running {
        return;
    }
    let (sample, age) = match s.latest {
        Some((x, at)) => (Some(x), at.elapsed().as_secs_f64()),
        None => (None, f64::INFINITY),
    };
    let at = if age.is_finite() { now - age } else { 0.0 };
    let lambda = sample.and_then(|x| x.lambda);
    let raw = sample.map_or(0, |x| x.raw);
    let stale = lambda.is_none() || age > FRESH_S;
    for (name, value) in [(wideband::AFR_READ, lambda.map(|l| l * wideband::STOICH_PETROL)), (wideband::LAMBDA_READ, lambda)] {
        snap.values.insert(name.to_string(), Reading { raw, value: value.unwrap_or(0.0), at, stale });
    }
}

fn alive(generation: u64) -> bool {
    GENERATION.load(Ordering::SeqCst) == generation
}

fn publish(generation: u64, sample: Option<Sample>, text: Option<String>) {
    if !alive(generation) {
        return;
    }
    let mut s = shared();
    if let Some(x) = sample {
        s.latest = Some((x, Instant::now()));
    }
    if let Some(t) = text {
        s.text = t;
    }
}

fn finish(generation: u64, text: String) {
    if alive(generation) {
        let mut s = shared();
        s.running = false;
        s.latest = None;
        s.text = text;
    }
}

fn read_serial(generation: u64, kind: Kind, port: &str) {
    // a reader just stopped on the same port lets it go within one read timeout: try for a second
    let opened_at = Instant::now();
    let mut line = loop {
        match open_port(port) {
            Ok(p) => break p,
            Err(_) if opened_at.elapsed() < Duration::from_secs(1) && alive(generation) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return finish(generation, format!("Could not open {port}: {e}. Is another program using it?")),
        }
    };
    if !alive(generation) {
        return;
    }
    if let Err(e) = line.set_baud(kind.baud()) {
        return finish(generation, format!("{port} refused {} baud: {e}", kind.baud()));
    }
    let _ = line.purge();
    let mut decoder = Decoder::new(kind);
    let started = Instant::now();
    let (mut bytes, mut readings) = (0u64, 0u64);
    let (mut last_byte, mut last_reading) = (None::<Instant>, None::<Instant>);
    let mut last_text = Instant::now() - Duration::from_secs(1);
    let mut chunk = Vec::with_capacity(64);
    while alive(generation) {
        match line.read_byte(Duration::from_millis(40)) {
            Ok(Some(b)) => {
                chunk.push(b);
                bytes += 1;
                last_byte = Some(Instant::now());
                if chunk.len() < 64 {
                    continue;
                }
            }
            Ok(None) => {}
            Err(e) => return finish(generation, format!("The wideband lead on {port} stopped working: {e}")),
        }
        for x in decoder.feed(&chunk) {
            readings += 1;
            last_reading = Some(Instant::now());
            publish(generation, Some(x), None);
        }
        chunk.clear();
        if last_text.elapsed() >= Duration::from_millis(500) {
            last_text = Instant::now();
            let quiet = |t: Option<Instant>| t.map_or(started.elapsed(), |t| t.elapsed()).as_secs_f64() > QUIET_S;
            let text = if quiet(last_byte) {
                format!(
                    "Nothing arrives on {port}{}: is the controller powered, and its serial output on this lead?",
                    if bytes > 0 { " now" } else { "" }
                )
            } else if quiet(last_reading) {
                format!(
                    "Bytes arrive on {port}, but not in the {} format: check the controller picked, and its serial output setting.",
                    kind.label()
                )
            } else {
                format!("Reading {} on {port}: {readings} readings.", kind.label())
            };
            publish(generation, None, Some(text));
        }
    }
}

/// A simulated controller: Innovate packets, decoded as a real lead's are. It warms up for 3 s, then the mixture
/// wanders between rich and lean.
fn simulate(generation: u64) {
    let mut decoder = Decoder::new(Kind::Innovate);
    let started = Instant::now();
    let mut n = 0u64;
    while alive(generation) {
        let t = started.elapsed().as_secs_f64();
        let packet = if t < 3.0 {
            wideband::innovate_packet(4, (t / 3.0 * 1000.0) as u16, 147)
        } else {
            let lambda = 0.93 + 0.09 * (t * 0.7).sin() + 0.02 * (t * 3.1).sin();
            wideband::innovate_packet(0, wideband::innovate_word(lambda), 147)
        };
        for x in decoder.feed(&packet) {
            n += 1;
            publish(generation, Some(x), Some(format!("Reading the simulated controller: {n} readings.")));
        }
        // Innovate's packet rate: 81.92 ms
        std::thread::sleep(Duration::from_micros(81_920));
    }
}
