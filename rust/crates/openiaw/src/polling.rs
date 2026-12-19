//! Which values are read from the ECU (a port of the former Python version's ui/poll_picker.py). Fewer values make each
//! cycle of reads shorter, and the schedule moves the rest up to faster refresh when there is room, so each value
//! updates more often. Engine speed and the battery are always read: the test interlock and the low-battery
//! warning need them. AFR tuning is a preset: only what fuel tuning needs, each in a fixed refresh class, with the
//! fault registers checked every 5 s. The choice is remembered for each ECU family, in ui_settings.json (key
//! polled_reads, as the former Python version kept it).

use crate::{App, PollRow, tiles};
use iaw_core::families::ReadSpec;
use iaw_core::poller::FAULT_PERIOD_S;
use iaw_core::scheduler::{AFR_FAULT_PERIOD_S, AFR_TUNING, ALWAYS_POLLED, ReadScheduler};
use indexmap::IndexMap;
use slint::{ModelRc, VecModel};
use std::cell::RefCell;

const SETTINGS_KEY: &str = "polled_reads";
const AFR: &str = "afr";

#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    All,
    /// the values (tiles) chosen
    Reads(Vec<String>),
    Afr,
}

pub fn saved(family_id: &str) -> Choice {
    match crate::prefs::get(SETTINGS_KEY).as_ref().and_then(|v| v.get(family_id)) {
        Some(serde_json::Value::String(a)) if a == AFR => Choice::Afr,
        Some(serde_json::Value::Array(list)) => Choice::Reads(list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()),
        _ => Choice::All,
    }
}

/// Keeps the file's other settings as they are.
pub fn save(family_id: &str, choice: &Choice) {
    let mut map = crate::prefs::get(SETTINGS_KEY).and_then(|v| v.as_object().cloned()).unwrap_or_default();
    match choice {
        Choice::All => {
            map.remove(family_id);
        }
        Choice::Afr => {
            map.insert(family_id.into(), AFR.into());
        }
        Choice::Reads(r) => {
            let mut r = r.clone();
            r.sort();
            map.insert(family_id.into(), r.into());
        }
    }
    crate::prefs::put(SETTINGS_KEY, map.into());
}

fn is_tile(name: &str) -> bool {
    tiles::group(name).is_some()
}

/// The schedule for a choice, and how often the fault registers are read with it.
pub fn scheduler_for(reads: &IndexMap<String, ReadSpec>, choice: &Choice) -> (ReadScheduler, f64) {
    // reads that are not values on screen (raw registers and the like) keep their default class
    let fixed: Vec<String> = reads.keys().filter(|n| !is_tile(n)).cloned().collect();
    match choice {
        Choice::All => (ReadScheduler::new(reads), FAULT_PERIOD_S),
        Choice::Afr => (ReadScheduler::preset(reads, &AFR_TUNING), AFR_FAULT_PERIOD_S),
        Choice::Reads(chosen) => {
            let keep: Vec<String> = reads.keys().filter(|n| chosen.contains(n) || !is_tile(n)).cloned().collect();
            (ReadScheduler::chosen(reads, Some(&keep), &fixed), FAULT_PERIOD_S)
        }
    }
}

pub fn rate_text(every: u64, cycle_s: Option<f64>) -> String {
    match cycle_s {
        None => match every {
            1 => "every cycle".into(),
            4 => "every 4th cycle".into(),
            16 => "every 16th cycle".into(),
            n => format!("every {n} cycles"),
        },
        Some(c) => {
            let period = c * every as f64;
            if period < 1.0 { format!("every {period:.2} s") } else { format!("every {period:.1} s") }
        }
    }
}

// ---- the window's dialog --------------------------------------------------------------------------------------

#[derive(Default)]
struct Picker {
    family: String,
    reads: IndexMap<String, ReadSpec>,
    /// the choice the worker polls now, and its measured cycle time
    current: Option<Choice>,
    cycle_s: Option<f64>,
    /// the boxes as ticked, and whether the AFR preset is on
    ticked: Vec<String>,
    afr: bool,
}

/// How a new choice reaches the worker.
type Sender = Box<dyn Fn(Choice)>;

thread_local! {
    static P: RefCell<Picker> = RefCell::new(Picker::default());
    static SEND: RefCell<Option<Sender>> = const { RefCell::new(None) };
}

/// How a new choice reaches the worker (set by main).
pub fn set_sender(f: Box<dyn Fn(Choice)>) {
    SEND.with(|s| *s.borrow_mut() = Some(f));
}

/// The worker's schedule now: the family, its reads, the choice in use and the measured cycle time.
pub fn update(app: &App, family: String, reads: IndexMap<String, ReadSpec>, choice: Choice, cycle_s: Option<f64>) {
    P.with(|p| {
        let mut p = p.borrow_mut();
        let fresh = p.family != family || p.current.as_ref() != Some(&choice);
        p.family = family;
        p.reads = reads;
        p.cycle_s = cycle_s;
        if fresh {
            p.afr = choice == Choice::Afr;
            p.ticked = ticked_for(&p.reads, &choice);
            p.current = Some(choice);
        }
    });
    app.set_polling_note(note().into());
    if app.get_polling_open() {
        show(app);
    }
}

pub fn ended(app: &App) {
    P.with(|p| *p.borrow_mut() = Picker::default());
    app.set_polling_open(false);
    app.set_polling_note("".into());
}

fn cards(reads: &IndexMap<String, ReadSpec>) -> Vec<String> {
    tiles::READS.iter().map(|r| r.0).filter(|n| reads.contains_key(*n)).map(str::to_string).collect()
}

fn ticked_for(reads: &IndexMap<String, ReadSpec>, choice: &Choice) -> Vec<String> {
    let cards = cards(reads);
    let mut t: Vec<String> = match choice {
        Choice::All => cards.clone(),
        Choice::Afr => AFR_TUNING.iter().map(|a| a.0.to_string()).filter(|n| cards.contains(n)).collect(),
        Choice::Reads(r) => r.iter().filter(|n| cards.contains(n)).cloned().collect(),
    };
    for a in ALWAYS_POLLED {
        if cards.iter().any(|c| c == a) && !t.iter().any(|x| x == a) {
            t.push(a.to_string());
        }
    }
    t
}

fn choice_now(p: &Picker) -> Choice {
    if p.afr {
        return Choice::Afr;
    }
    let cards = cards(&p.reads);
    if cards.iter().all(|c| p.ticked.contains(c)) { Choice::All } else { Choice::Reads(p.ticked.clone()) }
}

/// The line under the Live values heading: what is polled, when it is not everything.
fn note() -> String {
    P.with(|p| match p.borrow().current {
        Some(Choice::Afr) => "Polling: AFR tuning.".into(),
        Some(Choice::Reads(_)) => "Polling: a choice of values; the others show as not read.".into(),
        _ => String::new(),
    })
}

pub fn open(app: &App) {
    app.set_polling_open(true);
    show(app);
}

fn show(app: &App) {
    P.with(|p| {
        let p = p.borrow();
        if p.reads.is_empty() {
            app.set_polling_rows(ModelRc::new(VecModel::from(Vec::<PollRow>::new())));
            app.set_polling_cycle(
                if app.get_replaying() {
                    "A replay shows the values as they were recorded: which values are read is chosen while connected."
                } else {
                    "Connect first: the values to choose from come from the ECU."
                }
                .into(),
            );
            app.set_polling_afr_text("".into());
            return;
        }
        let new_choice = choice_now(&p);
        let (new, _) = scheduler_for(&p.reads, &new_choice);
        // the measured cycle of the schedule in use, scaled by what the new schedule's cycle costs
        let cycle = p.cycle_s.and_then(|measured| {
            let (now, _) = scheduler_for(&p.reads, p.current.as_ref().unwrap_or(&Choice::All));
            let cost = now.exchanges_per_cycle();
            (cost > 0.0).then(|| measured * new.exchanges_per_cycle() / cost)
        });
        let mut rows = Vec::new();
        let mut last_group = "";
        for name in cards(&p.reads) {
            let group = tiles::group(&name).unwrap_or("");
            let always = ALWAYS_POLLED.contains(&name.as_str());
            rows.push(PollRow {
                group: if group != last_group { group.into() } else { "".into() },
                label: format!("{}{}", tiles::label(&name), if always { " (always)" } else { "" }).into(),
                checked: p.ticked.contains(&name),
                always,
                rate: if new.polls(&name) { rate_text(new.every(&name), cycle) } else { "not read".into() }.into(),
            });
            last_group = group;
        }
        app.set_polling_rows(ModelRc::new(VecModel::from(rows)));
        let ex = new.exchanges_per_cycle();
        app.set_polling_cycle(
            format!(
                "One cycle: {ex:.1} exchanges on average{}",
                cycle.map(|c| format!(", about {:.0} ms", c * 1000.0)).unwrap_or_else(|| " (its time shows once the link has been measured)".into())
            )
            .into(),
        );
        app.set_polling_afr(p.afr);
        app.set_polling_afr_text(
            if p.afr {
                format!("AFR tuning: only what fuel tuning needs, for a wideband logged alongside. Engine speed, MAP, throttle and injection time every cycle; the ECU's lambda values every 4th; temperatures, battery and CO trim every 16th. Faults are checked every {AFR_FAULT_PERIOD_S:.0} s instead of every second.")
            } else {
                String::new()
            }
            .into(),
        );
    });
}

fn apply(app: &App) {
    let (family, choice) = P.with(|p| {
        let p = p.borrow();
        (p.family.clone(), choice_now(&p))
    });
    if family.is_empty() {
        return;
    }
    save(&family, &choice);
    SEND.with(|s| {
        if let Some(f) = s.borrow().as_ref() {
            f(choice);
        }
    });
    show(app);
}

pub fn toggle(app: &App, index: usize) {
    P.with(|p| {
        let mut p = p.borrow_mut();
        let Some(name) = cards(&p.reads).get(index).cloned() else { return };
        if ALWAYS_POLLED.contains(&name.as_str()) {
            return;
        }
        p.afr = false; // a box ticked or cleared by hand: an ordinary choice from here
        if let Some(i) = p.ticked.iter().position(|n| *n == name) {
            p.ticked.remove(i);
        } else {
            p.ticked.push(name);
        }
    });
    apply(app);
}

pub fn set_all(app: &App) {
    P.with(|p| {
        let mut p = p.borrow_mut();
        p.afr = false;
        p.ticked = cards(&p.reads);
    });
    apply(app);
}

pub fn set_none(app: &App) {
    P.with(|p| {
        let mut p = p.borrow_mut();
        p.afr = false;
        p.ticked = ticked_for(&p.reads, &Choice::Reads(vec![]));
    });
    apply(app);
}

pub fn set_afr(app: &App) {
    P.with(|p| {
        let mut p = p.borrow_mut();
        p.afr = true;
        p.ticked = ticked_for(&p.reads, &Choice::Afr);
    });
    apply(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_read_as_in_python() {
        assert_eq!(rate_text(4, None), "every 4th cycle");
        assert_eq!(rate_text(1, Some(0.05)), "every 0.05 s");
        assert_eq!(rate_text(16, Some(0.1)), "every 1.6 s");
    }

    #[test]
    fn choice_round_trips_through_the_settings_file() {
        let dir = std::env::temp_dir().join(format!("openiaw-poll-{}", std::process::id()));
        // SAFETY: this test is the only one that reads MARELLI_CONFIG_DIR
        unsafe { std::env::set_var("MARELLI_CONFIG_DIR", &dir) };
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ui_settings.json"), r#"{"theme": "dark"}"#).unwrap();
        save("iaw-early-b380", &Choice::Reads(vec!["map".into(), "coolant_temp".into()]));
        save("iaw-p8-cd85", &Choice::Afr);
        assert_eq!(saved("iaw-early-b380"), Choice::Reads(vec!["coolant_temp".into(), "map".into()]));
        assert_eq!(saved("iaw-p8-cd85"), Choice::Afr);
        save("iaw-p8-cd85", &Choice::All);
        assert_eq!(saved("iaw-p8-cd85"), Choice::All);
        let text = std::fs::read_to_string(dir.join("ui_settings.json")).unwrap();
        assert!(text.contains("\"theme\": \"dark\""), "other settings are kept: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
