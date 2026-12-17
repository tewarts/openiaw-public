//! The Rust stack against real early-IAW ROMs running on the emulator: the ECU's own ID burst, its read handling,
//! its own fault logic and engine-speed measurement, with no hand-written ECU model in between. Ported from the
//! Python version's tests/test_rom_sim.py.
//!
//! Needs MARELLI_ROM_DIR (the decoded EPROM folder; ROMs stay out of git): without it each test returns at once.
//! No test may put a byte with bit 7 on the wire.

use iaw_core::families::{Families, builtin_families};
use iaw_core::link::Link;
use iaw_core::poller::Poller;
use iaw_core::session::{IdSource, Session, State};
use iaw_sim::rom::line::UartRx;
use iaw_sim::rom::{EarlyIawEcu, RomPort, RomShared, RomState, check_rom, sensor_edges, test_rom};
use std::collections::BTreeMap;
use std::sync::Arc;

const BOOTING: [(&str, &str); 5] = [
    ("i16VMK1.bin", "55 B3 80 AD 08 3D"),
    ("i16VMK2.bin", "55 B3 80 23 89 34"),
    ("i16VEVO.bin", "55 B3 80 02 91 9B"),
    ("i8VKATMK1.bin", "55 B3 80 AE 08 3E"),
    ("i8VEVOKAT.bin", "55 B3 80 04 91 9D"),
];
const COOLANT: usize = 0;
const MAP: usize = 2;
const AIR: usize = 3;
const BATTERY: usize = 4;
const THROTTLE: usize = 5;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
}

fn families() -> Arc<Families> {
    Arc::new(builtin_families().unwrap())
}

fn ecu(name: &str) -> Option<EarlyIawEcu> {
    test_rom(name).map(|r| EarlyIawEcu::new(&r).unwrap())
}

fn session_on(ecu: EarlyIawEcu, echo: bool) -> (RomShared, Session) {
    let mut st = RomState::new(ecu);
    st.echo = echo;
    st.key_on_pending = true;
    let shared = st.shared();
    let (port, clock) = RomPort::emulated(shared.clone());
    (shared, Session::new(Link::new(Box::new(port), clock), families()))
}

fn connected(ecu: EarlyIawEcu, echo: bool) -> (RomShared, Session) {
    let (shared, mut s) = session_on(ecu, echo);
    assert_eq!(s.connect(2.0, None, None).unwrap(), State::Identified);
    (shared, s)
}

fn no_test_bytes(shared: &RomShared) {
    assert!(shared.lock().unwrap().test_bytes.is_empty(), "a bit-7 byte reached the ECU");
}

fn regs(s: &mut Session) -> BTreeMap<u8, u8> {
    [0x0F, 0x10, 0x11].into_iter().map(|c| (c, s.link.exchange(c, true).unwrap())).collect()
}

#[test]
fn the_16v_burst_is_bit_banged_at_exactly_5000_baud() {
    let Some(mut ecu) = ecu("i16VMK1.bin") else { return };
    ecu.power_on();
    ecu.run_cycles(60_000).unwrap();
    let frames = UartRx::new(200.0).poll(ecu.tx(), ecu.cycles() as f64);
    let bytes: Vec<u8> = frames.iter().map(|f| f.0).collect();
    assert_eq!(hex(&bytes), "55 B3 80 AD 08 3D");
    assert!(frames.iter().all(|f| f.1));
    for &(_, _, stop) in &frames {
        // every edge inside a frame falls on a 200-cycle bit cell
        let start = stop - 9.5 * 200.0;
        for &t in ecu.tx().times.iter().filter(|&&t| t >= start && t < start + 12.0 * 200.0) {
            assert_eq!((t - start) % 200.0, 0.0);
        }
    }
    assert!(frames[0].2 < 30_000.0, "burst within 30 ms of key-on");
}

#[test]
fn every_booting_rom_is_identified_as_its_own_variant_and_checks_as_runnable() {
    let fams = families();
    for (name, frame) in BOOTING {
        let Some(rom) = test_rom(name) else { return };
        // ROMs that keep their read table in the same place (16v Mk2 and Evo 1) match alike: the burst decides
        let (_, words) = check_rom(&rom, &fams).unwrap();
        assert!(words.starts_with("Simulated ECU: "), "{name}: {words}");
        let (shared, s) = connected(EarlyIawEcu::new(&rom).unwrap(), false);
        assert_eq!(hex(s.frame.as_deref().unwrap()), frame, "{name}");
        assert_eq!(s.id_source, Some(IdSource::Burst));
        no_test_bytes(&shared);
    }
    if let Some(rom) = test_rom("i8VHF4WD.bin") {
        assert!(check_rom(&rom, &fams).is_err(), "the HF 4WD image does not start on the emulator yet");
    }
}

#[test]
fn listening_at_the_wrong_speed_misses_the_burst() {
    let Some(ecu) = ecu("i16VMK1.bin") else { return };
    let (shared, mut s) = session_on(ecu, false);
    assert_ne!(s.connect(1.0, Some(7812.5), None).unwrap(), State::Identified);
    no_test_bytes(&shared);
}

#[test]
fn reads_through_both_lead_types_and_the_clean_self_test_pattern() {
    for echo in [false, true] {
        let Some(mut ecu) = ecu("i16VMK1.bin") else { return };
        ecu.board.adc[COOLANT] = 52;
        ecu.board.adc[BATTERY] = 200;
        ecu.board.adc[MAP] = 60;
        let (shared, mut s) = connected(ecu, echo);
        assert_eq!(s.link.echo, Some(echo));
        let mut p = Poller::new(&s);
        let snap = p.poll_once(&mut s).unwrap();
        let v = |n: &str| snap.values[n].value;
        assert!((v("coolant_temp") - 73.8).abs() < 0.06, "{}", v("coolant_temp"));
        assert_eq!(snap.values["battery"].raw, 200);
        assert!((v("battery") - 12.5).abs() < 1e-9);
        assert_eq!(snap.values["map"].raw, 60);
        assert_eq!(v("rpm"), 0.0, "engine stopped");
        assert!(s.link.mean_latency_ms().unwrap() < 10.0);
        assert_eq!(regs(&mut s), BTreeMap::from([(0x0F, 0x00), (0x10, 0x01), (0x11, 0x00)]));
        no_test_bytes(&shared);
    }
}

#[test]
fn zero_and_high_commands_get_no_reply() {
    let Some(ecu) = ecu("i16VMK1.bin") else { return };
    let (shared, mut s) = connected(ecu, false);
    for cmd in [0x00, 0x2E, 0x30, 0x35, 0x7F] {
        assert!(s.link.exchange(cmd, true).is_err(), "0x{cmd:02X}");
    }
    no_test_bytes(&shared);
}

#[test]
fn the_roms_fault_logic_matches_the_family_file() {
    let cases = [
        (COOLANT, 5, "Coolant temperature sensor", "low"),
        (COOLANT, 250, "Coolant temperature sensor", "high"),
        (AIR, 5, "Air temperature sensor", "low"),
        (MAP, 0, "Pressure (MAP) sensor", "low"),
        (THROTTLE, 255, "Throttle sensor", "high"),
    ];
    let fams = families();
    let early = &fams["iaw-early-b380"];
    for (ch, raw, name, reason) in cases {
        let Some(mut ecu) = ecu("i16VMK1.bin") else { return };
        ecu.board.adc[ch] = raw;
        let (shared, mut s) = connected(ecu, false);
        s.link.clock().sleep(0.6);
        let r = regs(&mut s);
        let faults = iaw_core::faults::decode_faults(&early.data.faults, &[("active".into(), r.clone())], &[]);
        let names: Vec<&str> = faults.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, [name], "channel {ch} raw {raw}: {r:?}");
        assert!(faults[0].reason.as_deref().unwrap_or("").contains(reason), "{:?}", faults[0].reason);
        no_test_bytes(&shared);
    }
}

#[test]
fn the_rom_measures_the_driven_speed() {
    for name in ["i16VMK1.bin", "i8VKATMK1.bin"] {
        let Some(mut ecu) = ecu(name) else { return };
        ecu.board.adc[COOLANT] = 52;
        ecu.board.adc[BATTERY] = 200;
        ecu.power_on();
        ecu.run_cycles(500_000).unwrap();
        let word = |e: &EarlyIawEcu| (e.ram(0xB5) as u32) << 8 | e.ram(0xB6) as u32;
        for (rpm, settle_s) in [(900.0, 4), (3000.0, 2), (6000.0, 2)] {
            ecu.set_rpm(rpm);
            ecu.run_cycles(settle_s * 1_000_000).unwrap();
            let read = 30e6 / word(&ecu) as f64;
            assert!((read - rpm).abs() < rpm * 0.01, "{name} {rpm}: {read}");
            assert!(ecu.ram(0x81) & 0x80 != 0, "the ROM's own engine-running flag");
            assert_eq!(ecu.ram(0xCE), 0, "no cam or sequence fault");
        }
        ecu.set_rpm(0.0);
        ecu.run_cycles(4_000_000).unwrap();
        assert_eq!(word(&ecu), 0, "stopped: the ROM drops the speed to 0");
    }
}

#[test]
fn the_tester_is_answered_while_the_engine_turns_and_misplaced_syncs_are_a_sequence_error() {
    let Some(mut e) = ecu("i16VMK1.bin") else { return };
    e.board.adc[COOLANT] = 52;
    e.board.adc[BATTERY] = 200;
    let (shared, mut s) = connected(e, false);
    let mut p = Poller::new(&s);
    for rpm in [900.0, 3000.0] {
        shared.lock().unwrap().ecu.set_rpm(rpm);
        s.link.clock().sleep(4.0);
        let snap = p.poll_once(&mut s).unwrap();
        let read = snap.values["rpm"].value;
        assert!((read - rpm).abs() < rpm * 0.01, "{rpm}: {read}");
        assert_eq!(regs(&mut s)[&0x0F] & 0x02, 0, "no sequence fault");
    }
    for sync_at in [vec![], vec![45.0, 405.0]] {
        let Some(mut e) = ecu("i16VMK1.bin") else { return };
        e.edges = sensor_edges(&sync_at);
        e.board.adc[COOLANT] = 52;
        e.board.adc[BATTERY] = 200;
        let (shared, mut s) = connected(e, false);
        shared.lock().unwrap().ecu.set_rpm(900.0);
        s.link.clock().sleep(4.0);
        assert!(s.link.exchange(0x0F, true).unwrap() & 0x02 != 0, "error in sequence for {sync_at:?}");
    }
}
