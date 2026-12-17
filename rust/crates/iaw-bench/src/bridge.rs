//! A ROM-simulated early IAW in real time where any scan tool can talk to it (the former Python version's
//! sim/rom_bridge.py): on localhost TCP (the tool opens socket://127.0.0.1:PORT) or on a serial port, for a
//! virtual null-modem pair such as com0com.
//!
//! A virtual pair carries bytes, not bit timing, and the bridge cannot see the line speed the tool picked on its
//! end. So bytes cross as the ECU means them: the key-on burst at 5000 baud, replies at the SCI rate.
//!
//! Console commands while it runs (type and press Enter):
//! ```text
//!     k            key off, wait 1 s, key on (a new ID burst)
//!     off / on     key off / key on
//!     adc N V      ADC channel N to raw value V (16v: 0 coolant, 2 MAP, 3 air, 4 battery, 5 throttle,
//!                  8 MAP 3 bar, 10 CO trim)
//!     rpm N        engine speed N on the crank and sync sensors (0 stops the engine; key off stops it too)
//!     cut S        cut the line for S seconds, like pulling the lead: the ECU runs on, nothing crosses
//!     status       what the ECU is doing
//!     q            quit
//! ```

use crate::{flag, opt};
use iaw_sim::rom::{EarlyIawEcu, KOEO_ADC, RomShared, RomState};
use std::io::{BufRead, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Where the tool is: a TCP client, or a serial port.
enum Wire {
    Tcp { listener: TcpListener, conn: Option<TcpStream> },
    Serial(Box<dyn iaw_core::link::Port>),
}

impl Wire {
    fn read(&mut self) -> Vec<u8> {
        match self {
            Wire::Tcp { listener, conn } => {
                if conn.is_none()
                    && let Ok((c, addr)) = listener.accept()
                {
                    let _ = c.set_nonblocking(true);
                    let _ = c.set_nodelay(true);
                    println!("tool connected from {addr}");
                    *conn = Some(c);
                }
                let Some(c) = conn.as_mut() else { return Vec::new() };
                let mut buf = [0u8; 4096];
                match c.read(&mut buf) {
                    Ok(0) => {
                        println!("tool disconnected");
                        *conn = None;
                        Vec::new()
                    }
                    Ok(n) => buf[..n].to_vec(),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Vec::new(),
                    Err(_) => {
                        println!("tool disconnected");
                        *conn = None;
                        Vec::new()
                    }
                }
            }
            Wire::Serial(port) => {
                let mut out = Vec::new();
                while let Ok(Some(b)) = port.read_byte(Duration::ZERO) {
                    out.push(b);
                }
                out
            }
        }
    }

    fn write(&mut self, data: &[u8]) {
        match self {
            Wire::Tcp { conn: Some(c), .. } => {
                let _ = c.write_all(data);
            }
            Wire::Tcp { .. } => {}
            Wire::Serial(port) => {
                let _ = port.write_bytes(data);
            }
        }
    }
}

/// One console command; false to quit.
pub fn command(shared: &RomShared, line: &str) -> bool {
    let parts: Vec<&str> = line.split_whitespace().collect();
    let Some(cmd) = parts.first() else { return true };
    let num = |i: usize| parts.get(i).and_then(|p| {
        p.strip_prefix("0x").map_or_else(|| p.parse::<f64>().ok(), |h| u32::from_str_radix(h, 16).ok().map(f64::from))
    });
    let mut s = shared.lock().unwrap();
    match (cmd.to_lowercase().as_str(), parts.len()) {
        ("q", _) => return false,
        ("k", _) => {
            s.key_off();
            println!("key OFF");
            let to = s.ecu.cycles() as f64 + 1e6;
            s.run_until(to);
            s.key_on();
            println!("key ON");
        }
        ("on", _) => {
            s.key_on();
            println!("key ON");
        }
        ("off", _) => {
            s.key_off();
            println!("key OFF");
        }
        ("adc", 3) => match (num(1), num(2)) {
            (Some(ch), Some(v)) if (ch as usize) < 16 => {
                s.ecu.board.adc[ch as usize] = v as u8;
                println!("ADC channel {} = {}", ch as usize, v as u8);
            }
            _ => println!("adc N V: N 0-15, V 0-255"),
        },
        ("rpm", 2) => {
            s.ecu.set_rpm(num(1).unwrap_or(0.0));
            if s.ecu.rpm > 0.0 {
                println!("engine speed {:.0} rpm", s.ecu.rpm);
            } else {
                println!("engine stopped");
            }
        }
        ("cut", 2) => {
            match num(1).and_then(|secs| Duration::try_from_secs_f64(secs).ok().filter(|d| d.as_secs() < 3600)) {
                Some(d) => {
                    s.cut_until = Some(Instant::now() + d);
                    println!("line cut for {} s", d.as_secs_f64());
                }
                None => println!("cut takes a number of seconds, 0 to 3600"),
            }
        }
        ("status", _) => println!(
            "powered={} rpm={:.0} pc=${:04X} t={:.1}s behind={:.2}s test bytes={} adc={:?}",
            s.ecu.powered,
            s.ecu.rpm,
            s.ecu.cpu.pc,
            s.ecu.seconds(),
            s.behind_s,
            s.test_bytes.len(),
            &s.ecu.board.adc[..11]
        ),
        _ => println!("unknown command: {line}"),
    }
    true
}

/// The ECU from --rom, with --adc N=V settings (default: key on, engine off).
pub fn load_ecu(args: &[String]) -> Result<EarlyIawEcu, String> {
    let rom = opt(args, "--rom").ok_or("--rom is needed")?;
    let bytes = std::fs::read(&rom).map_err(|e| format!("could not read {rom}: {e}"))?;
    let mut ecu = EarlyIawEcu::new(&bytes)?;
    for (ch, v) in KOEO_ADC {
        ecu.board.adc[ch] = v;
    }
    for (i, a) in args.iter().enumerate() {
        let item = if a == "--adc" { args.get(i + 1).map(String::as_str) } else { a.strip_prefix("--adc=") };
        if let Some((ch, v)) = item.and_then(|x| x.split_once('=')) {
            let (Ok(ch), Ok(v)) = (ch.parse::<usize>(), v.parse::<u8>()) else { return Err(format!("--adc {ch}={v}?")) };
            ecu.board.adc[ch & 15] = v;
        }
    }
    Ok(ecu)
}

pub fn main(args: &[String]) -> ExitCode {
    let ecu = match load_ecu(args) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let (mut wire, where_txt) = if let Some(port) = opt(args, "--tcp") {
        let Ok(listener) = TcpListener::bind(format!("127.0.0.1:{port}")) else {
            eprintln!("could not listen on 127.0.0.1:{port}");
            return ExitCode::from(2);
        };
        let _ = listener.set_nonblocking(true);
        (Wire::Tcp { listener, conn: None }, format!("socket://127.0.0.1:{port}"))
    } else if let Some(name) = opt(args, "--port") {
        match iaw_core::link::open_port(&name) {
            Ok(mut p) => {
                let _ = p.set_baud(7812);
                (Wire::Serial(p), name)
            }
            Err(e) => {
                eprintln!("could not open {name}: {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        eprintln!("--tcp PORT or --port NAME is needed");
        return ExitCode::from(2);
    };
    let mut st = RomState::new(ecu);
    st.echo = flag(args, "--echo");
    let shared = st.shared();
    let key_on_at = (!flag(args, "--key-off")).then(|| Instant::now() + Duration::from_secs(2));
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    println!(
        "Simulated ECU on {where_txt}. {}; 'k' cycles the key, 'q' quits.",
        if key_on_at.is_some() { "Key on in 2 s" } else { "Key off" }
    );
    let mut key_on_at = key_on_at;
    loop {
        if key_on_at.is_some_and(|t| Instant::now() >= t) {
            key_on_at = None;
            shared.lock().unwrap().key_on();
            println!("key ON");
        }
        while let Ok(line) = rx.try_recv() {
            if !command(&shared, line.trim()) {
                return ExitCode::SUCCESS;
            }
        }
        let incoming = wire.read();
        let out = {
            let mut s = shared.lock().unwrap();
            if !incoming.is_empty() {
                for b in incoming.iter().filter(|b| *b & 0x80 != 0) {
                    println!("tester sent test byte 0x{b:02X}");
                }
                s.from_tester(&incoming);
            }
            let out = s.pump();
            if let Some(e) = &s.crashed {
                eprintln!("the simulated ECU stopped: {e}");
                return ExitCode::from(1);
            }
            out // with --echo, the tool's own bytes come back in here too, as on a K-line lead
        };
        if !out.is_empty() {
            wire.write(&out);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}
