//! The bench tools, from the former Python version's bench/ and sim/rom_bridge.py:
//!
//! ```text
//!     iaw-bench gate --port COM5 [--burst-capture pin8.csv] [--tests a,b] [--out bench_reports]
//!         the phase 2 bench gate on a bench ECU: a person at the bench switches the ignition, pulls the 3-pin
//!         plug when told and answers what they saw
//!     iaw-bench gate --port COM5 --car
//!         the same steps with the ECU in the car, engine off: only the car-safe tests (fuel pump, idle valve,
//!         overboost valve); the injector and ignition tests are never run in the car
//!     iaw-bench gate --rom i16VMK1.bin
//!         a rehearsal on the ROM simulator: proves the procedure, not the ECU
//!     iaw-bench rom-bridge --rom i16VMK1.bin (--tcp 7000 | --port COM10) [--echo] [--key-off]
//!         a ROM-simulated ECU in real time for any scan tool: socket://127.0.0.1:7000, or a virtual
//!         null-modem pair such as com0com
//!     iaw-bench burst capture.csv [--channel 1]
//!         decodes a logic-analyser capture of the pin 8 ID burst
//!     iaw-bench capture "2026-12-18 141706 capture IAW COM2.txt"
//!         reads an OpenIAW raw capture and says what each byte on the wire means
//! ```

mod bridge;
mod gate;

use std::path::Path;
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!("{}", include_str!("main.rs").lines().take_while(|l| l.starts_with("//!")).filter(|l| !l.contains("```")).map(|l| { let l = l.trim_start_matches("//!"); l.strip_prefix(' ').unwrap_or(l) }).collect::<Vec<_>>().join("\n"));
    ExitCode::from(2)
}

/// `--name value` from the arguments.
pub fn opt(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

pub fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn burst(args: &[String]) -> ExitCode {
    let Some(path) = args.iter().find(|a| !a.starts_with("--") && Some(*a) != opt(args, "--channel").as_ref()) else {
        return usage();
    };
    let channel = opt(args, "--channel").and_then(|c| c.parse().ok()).unwrap_or(1);
    match iaw_core::burst::decode_file(Path::new(path), channel) {
        Ok(cap) => {
            for note in &cap.notes {
                println!("note: {note}");
            }
            println!("{}", cap.summary());
            let good = cap.frame().is_some_and(|f| iaw_core::idframe::frame_problem(&f).is_none());
            if good { ExitCode::SUCCESS } else { ExitCode::from(1) }
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn capture(args: &[String]) -> ExitCode {
    let Some(path) = args.first() else { return usage() };
    let families = match iaw_core::families::builtin_families() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let read = std::fs::read(path)
        .map_err(|e| format!("{path} could not be read: {e}"))
        .and_then(|b| iaw_core::capread::read(&String::from_utf8_lossy(&b), Some(&families)));
    match read {
        Ok(c) => {
            print!("{}", iaw_core::capread::to_text(&c));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else { return usage() };
    let rest = &args[1..];
    match cmd.as_str() {
        "burst" => burst(rest),
        "rom-bridge" => bridge::main(rest),
        "gate" => gate::main(rest),
        "capture" => capture(rest),
        _ => usage(),
    }
}
