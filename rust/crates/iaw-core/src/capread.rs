//! Reads a raw capture (see `capture`) back and says what each exchange on the wire was: the byte-by-byte record
//! a tester sends in when an ECU does not identify itself or a read goes wrong.
//!
//! The echo of the tester's own bytes (a K-line lead hears itself) is recognised and folded into the row of the
//! bytes sent. Early IAW (one command byte, one reply byte, a 6-byte ID frame at key-on) and KWP2000 (framed
//! requests and replies with a format byte, addresses, a service and a checksum) are each named in their own terms.

use crate::families::{Families, Family};
use crate::idframe::{frame_problem, hex_bytes};
use crate::kwp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Iaw,
    Kwp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    /// sent by OpenIAW
    Sent,
    /// from the ECU (or anything else on the line)
    Received,
    /// a baud change, a purge, the line held low, a note
    Event,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub time_ms: f64,
    pub dir: Dir,
    pub bytes: String,
    pub meaning: String,
    /// something went wrong here: no reply, a bad frame, a missing echo
    pub warn: bool,
}

#[derive(Debug, Clone)]
pub struct Capture {
    pub port: String,
    pub protocol: Protocol,
    /// the file's own header lines, without the leading "# "
    pub header: Vec<String>,
    pub summary: Vec<String>,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq)]
enum Ev {
    Tx(u8),
    Rx(u8),
    Baud(String),
    Purge,
    Break(bool),
    Note(String),
}

/// Bytes on one side further apart than this start a new row.
const GAP_MS: f64 = 50.0;
/// The echo of a byte comes back within this.
const ECHO_MS: f64 = 60.0;

/// Whether `text` looks like a raw capture at all (its first line).
pub fn is_capture(text: &str) -> bool {
    text.trim_start_matches('\u{feff}').starts_with("# OpenIAW raw capture")
}

/// Reads a capture. `families` names IAW read commands and test bytes; without it the bytes are given as they are.
pub fn read(text: &str, families: Option<&Families>) -> Result<Capture, String> {
    if !is_capture(text) {
        return Err("This is not an OpenIAW raw capture: its first line should be \"# OpenIAW raw capture, format 1\".".into());
    }
    let mut header = Vec::new();
    let mut port = String::new();
    let mut evs: Vec<(f64, Ev)> = Vec::new();
    let mut bad = 0usize;
    for line in text.lines() {
        let line = line.trim_start_matches('\u{feff}').trim_end();
        if let Some(h) = line.strip_prefix('#') {
            let h = h.trim();
            if let Some(p) = h.strip_prefix("port ") {
                port = p.to_string();
            }
            header.push(h.to_string());
            continue;
        }
        if line.is_empty() || line == "time_ms,event,data" {
            continue;
        }
        let mut parts = line.splitn(3, ',');
        let (Some(t), Some(kind)) = (parts.next(), parts.next()) else {
            bad += 1;
            continue;
        };
        let data = parts.next().unwrap_or("").trim();
        let Ok(t) = t.trim().parse::<f64>() else {
            bad += 1;
            continue;
        };
        let bytes = || data.split_whitespace().map(|b| u8::from_str_radix(b, 16)).collect::<Result<Vec<u8>, _>>();
        match kind.trim() {
            "tx" => match bytes() {
                Ok(b) => evs.extend(b.into_iter().map(|b| (t, Ev::Tx(b)))),
                Err(_) => bad += 1,
            },
            "rx" => match bytes() {
                Ok(b) => evs.extend(b.into_iter().map(|b| (t, Ev::Rx(b)))),
                Err(_) => bad += 1,
            },
            "baud" => evs.push((t, Ev::Baud(data.to_string()))),
            "purge" => evs.push((t, Ev::Purge)),
            "break_on" => evs.push((t, Ev::Break(true))),
            "break_off" => evs.push((t, Ev::Break(false))),
            "note" => evs.push((t, Ev::Note(data.to_string()))),
            _ => bad += 1,
        }
    }
    let protocol = if header.iter().any(|h| h.contains("KWP2000")) || evs.iter().any(|(_, e)| *e == Ev::Baud("10400".into())) {
        Protocol::Kwp
    } else {
        Protocol::Iaw
    };

    // ---- which received bytes are the echo of bytes sent
    let echoes = |evs: &[(f64, Ev)]| -> (Vec<bool>, usize, usize) {
        let mut is_echo = vec![false; evs.len()];
        let mut pending: std::collections::VecDeque<(f64, u8)> = Default::default();
        let (mut sent, mut matched) = (0, 0);
        for (i, (t, e)) in evs.iter().enumerate() {
            match e {
                Ev::Tx(b) => {
                    sent += 1;
                    pending.push_back((*t, *b));
                }
                Ev::Rx(b) => {
                    while pending.front().is_some_and(|(pt, _)| t - pt > ECHO_MS) {
                        pending.pop_front();
                    }
                    if pending.front().is_some_and(|(_, pb)| pb == b) {
                        pending.pop_front();
                        is_echo[i] = true;
                        matched += 1;
                    } else {
                        pending.clear();
                    }
                }
                _ => {}
            }
        }
        (is_echo, sent, matched)
    };
    let (is_echo, sent, matched) = echoes(&evs);
    let echo_line = sent > 0 && matched * 10 >= sent * 8;
    let is_echo = if echo_line { is_echo } else { vec![false; evs.len()] };

    // ---- rows: runs of bytes on one side, and the events between
    struct Run {
        t: f64,
        dir: Dir,
        bytes: Vec<u8>,
        /// sent bytes whose echo did not come back, on a line that echoes
        unechoed: usize,
    }
    let mut runs: Vec<Run> = Vec::new();
    let mut events: Vec<(usize, f64, Ev)> = Vec::new(); // (index in runs it comes before, time, event)
    let mut last_t = f64::NEG_INFINITY;
    for (i, (t, e)) in evs.iter().enumerate() {
        match e {
            Ev::Tx(b) | Ev::Rx(b) => {
                if is_echo[i] {
                    if let Some(r) = runs.last_mut().filter(|r| r.dir == Dir::Sent) {
                        r.unechoed = r.unechoed.saturating_sub(1);
                    }
                    continue;
                }
                let dir = if matches!(e, Ev::Tx(_)) { Dir::Sent } else { Dir::Received };
                let joins = runs.last().is_some_and(|r| r.dir == dir && t - last_t <= GAP_MS)
                    && events.last().is_none_or(|(at, _, _)| *at < runs.len());
                if joins {
                    let r = runs.last_mut().unwrap();
                    r.bytes.push(*b);
                    if dir == Dir::Sent {
                        r.unechoed += 1;
                    }
                } else {
                    runs.push(Run { t: *t, dir, bytes: vec![*b], unechoed: usize::from(dir == Dir::Sent) });
                }
                last_t = *t;
            }
            other => events.push((runs.len(), *t, other.clone())),
        }
    }

    // KWP: a run may hold several frames back to back, or a frame may be split over runs; split on the length byte
    if protocol == Protocol::Kwp {
        let mut split = Vec::new();
        let mut moved: Vec<usize> = Vec::new(); // new index of each old run
        for r in runs.drain(..) {
            moved.push(split.len());
            let mut rest: &[u8] = &r.bytes;
            let mut first = true;
            while !rest.is_empty() {
                let take = frame_len(rest).filter(|n| *n <= rest.len()).unwrap_or(rest.len());
                split.push(Run { t: r.t, dir: r.dir, bytes: rest[..take].to_vec(), unechoed: if first { r.unechoed } else { 0 } });
                rest = &rest[take..];
                first = false;
            }
        }
        for (at, _, _) in events.iter_mut() {
            *at = moved.get(*at).copied().unwrap_or(split.len());
        }
        runs = split;
    }

    // ---- what each run means
    let named = Names::new(families);
    let mut family: Option<&Family> = None;
    let mut rows = Vec::new();
    let mut summary_frames = Vec::new();
    let mut no_reply = 0usize;
    let mut ev_iter = events.into_iter().peekable();
    let mut key_bytes = false;
    let mut purges = 0usize;
    // the IAW exchanges so far, (command, reply), for the two halves of a 16-bit value
    let mut history: Vec<(u8, u8)> = Vec::new();
    let mut i = 0;
    while i < runs.len() || ev_iter.peek().is_some() {
        // the events that came before this run, with the line toggles folded together
        let mut toggles: Vec<(f64, bool)> = Vec::new();
        while let Some((at, t, e)) = ev_iter.peek().cloned() {
            if at > i {
                break;
            }
            ev_iter.next();
            if let Ev::Break(low) = e {
                toggles.push((t, low));
                continue;
            }
            flush_toggles(&mut rows, &mut toggles);
            let (meaning, warn) = match &e {
                Ev::Baud(b) if b.ends_with("refused") => (format!("Line speed {}: the lead refused it", b.trim_end_matches(" refused")), true),
                Ev::Baud(b) => (format!("Line speed set to {b} baud"), false),
                Ev::Purge => {
                    purges += 1;
                    continue;
                }
                Ev::Note(n) => (n.clone(), false),
                _ => unreachable!(),
            };
            rows.push(Row { time_ms: t, dir: Dir::Event, bytes: String::new(), meaning, warn });
        }
        flush_toggles(&mut rows, &mut toggles);
        let Some(r) = runs.get(i) else { break };
        let next = runs.get(i + 1);
        let (mut meaning, mut warn) = match (protocol, r.dir) {
            (Protocol::Iaw, Dir::Sent) => {
                let (m, w) = named.iaw_sent(&r.bytes, family);
                let replied = next.is_some_and(|n| n.dir == Dir::Received);
                if r.bytes.len() == 1 && r.bytes[0] < 0x80 && r.bytes[0] != 0 && !replied {
                    no_reply += 1;
                    (format!("{m}: no reply"), true)
                } else {
                    (m, w)
                }
            }
            (Protocol::Iaw, Dir::Received) => {
                let after = (i > 0).then(|| &runs[i - 1]).filter(|p| p.dir == Dir::Sent && p.bytes.len() == 1);
                if r.bytes.len() == 6 && r.bytes[0] == 0x55 {
                    let (m, w, fam) = named.id_frame(&r.bytes);
                    if fam.is_some() {
                        family = fam;
                    }
                    summary_frames.push(hex_bytes(&r.bytes));
                    (m, w)
                } else if let Some(p) = after {
                    let (m, w) = named.iaw_reply(p.bytes[0], &r.bytes, family, &history);
                    history.push((p.bytes[0], r.bytes[0]));
                    (m, w)
                } else {
                    (format!("{} byte(s) from the ECU with nothing asked", r.bytes.len()), false)
                }
            }
            (Protocol::Kwp, Dir::Sent) => {
                if r.bytes.len() == 1 && key_bytes {
                    key_bytes = false;
                    ("The second key byte inverted: the tester's answer to the 5-baud wake-up".into(), false)
                } else {
                    kwp_frame(&r.bytes, true)
                }
            }
            (Protocol::Kwp, Dir::Received) => {
                if r.bytes.first() == Some(&0x55) && r.bytes.len() <= 3 {
                    key_bytes = r.bytes.len() == 3;
                    ("Sync byte 0x55 and the two key bytes: the ECU answers the 5-baud wake-up".into(), false)
                } else if r.bytes == [0xCC] {
                    ("0xCC, address 0x33 inverted: the ECU is awake".into(), false)
                } else {
                    kwp_frame(&r.bytes, false)
                }
            }
            (_, Dir::Event) => unreachable!(),
        };
        if r.dir == Dir::Sent && echo_line && r.unechoed > 0 {
            meaning.push_str(&format!(" (the echo of {} byte(s) did not come back)", r.unechoed));
            warn = true;
        }
        rows.push(Row { time_ms: r.t, dir: r.dir, bytes: hex_bytes(&r.bytes), meaning, warn });
        i += 1;
    }

    // ---- the summary
    let count = |d: Dir| runs.iter().filter(|r| r.dir == d).map(|r| r.bytes.len()).sum::<usize>();
    let end = evs.last().map_or(0.0, |(t, _)| *t);
    let mut summary = vec![
        format!(
            "{} on {}, {:.1} s: {} bytes sent, {} received",
            if protocol == Protocol::Kwp { "KWP2000" } else { "Early IAW" },
            if port.is_empty() { "an unnamed port" } else { &port },
            end / 1000.0,
            count(Dir::Sent),
            count(Dir::Received)
        ),
        if sent == 0 {
            "Nothing was sent.".into()
        } else if echo_line {
            "The lead hears its own bytes (an echo), as a K-line lead does: echoes are left out below.".into()
        } else {
            "No echo of the bytes sent: the lead keeps send and receive apart.".into()
        },
    ];
    if protocol == Protocol::Iaw {
        summary.push(match summary_frames.len() {
            0 => "No ID frame: the ECU did not send one at key-on while this capture ran.".into(),
            n => format!("ID frame{}: {}", if n > 1 { "s" } else { "" }, summary_frames.join(", ")),
        });
        if let Some(f) = family {
            summary.push(format!("Named as {}.", f.data.label));
        }
        if no_reply > 0 {
            summary.push(format!("{no_reply} read(s) got no reply."));
        }
    }
    if purges > 0 {
        summary.push(format!("The {purges} purges (waiting bytes thrown away before a command) are left out."));
    }
    if bad > 0 {
        summary.push(format!("{bad} line(s) could not be read and were skipped."));
    }
    Ok(Capture { port, protocol, header, summary, rows })
}

fn flush_toggles(rows: &mut Vec<Row>, toggles: &mut Vec<(f64, bool)>) {
    if toggles.is_empty() {
        return;
    }
    let t0 = toggles[0].0;
    let lows = toggles.iter().filter(|(_, l)| *l).count();
    let meaning = if lows == 1 && toggles.len() == 2 {
        let ms = toggles[1].0 - t0;
        format!("Line held low for {ms:.0} ms{}", if (20.0..=35.0).contains(&ms) { ": the KWP2000 fast wake-up" } else { "" })
    } else if lows >= 3 {
        format!("Line toggled {} times over {:.0} ms: the 5-baud wake-up (address 0x33)", toggles.len(), toggles.last().unwrap().0 - t0)
    } else {
        toggles.iter().map(|(_, l)| if *l { "line held low" } else { "line released" }).collect::<Vec<_>>().join(", ")
    };
    rows.push(Row { time_ms: t0, dir: Dir::Event, bytes: String::new(), meaning, warn: false });
    toggles.clear();
}

/// The length of the KWP frame at the start of `bytes`, once its header is there.
fn frame_len(bytes: &[u8]) -> Option<usize> {
    let (len, start) = kwp::header_len(bytes)?;
    Some(start + len + 1)
}

fn service_name(sid: u8) -> &'static str {
    match sid {
        0x81 => "StartCommunication",
        0x82 => "StopCommunication",
        0x10 => "StartDiagnosticSession",
        0x1A => "ReadEcuIdentification",
        0x21 => "ReadDataByLocalIdentifier",
        0x18 => "ReadDiagnosticTroubleCodesByStatus",
        0x14 => "ClearDiagnosticInformation",
        0x30 => "InputOutputControlByLocalIdentifier",
        0x3E => "TesterPresent",
        0x27 => "SecurityAccess",
        0x31 => "StartRoutineByLocalIdentifier",
        0x23 => "ReadMemoryByAddress",
        _ => "",
    }
}

/// What a KWP2000 frame says.
fn kwp_frame(bytes: &[u8], sent: bool) -> (String, bool) {
    let data = match kwp::parse(bytes) {
        Ok(d) => d,
        Err(e) => return (format!("Not a whole KWP2000 frame: {e}"), true),
    };
    let Some(&sid) = data.first() else { return ("An empty frame".into(), true) };
    if !sent && sid == 0x7F {
        let asked = data.get(1).copied().unwrap_or(0);
        let code = data.get(2).copied().unwrap_or(0);
        return (format!("Refused: {} answered with \"{}\" (0x{code:02X})", named_sid(asked), kwp::negative_text(code)), true);
    }
    let (asked, reply) = if !sent && sid >= 0x40 { (sid - 0x40, true) } else { (sid, false) };
    let mut m = if reply { format!("Yes to {}", named_sid(asked)) } else { named_sid(asked) };
    match (asked, reply) {
        (0x21, false) => {
            if let Some(&lid) = data.get(1) {
                m.push_str(&format!(": {}", lid_name(lid)));
            }
        }
        (0x21, true) => {
            if let Some(&lid) = data.get(1) {
                m.push_str(&format!(": {}", lid_name(lid)));
                if let Some(v) = lid_value(lid, &data) {
                    m.push_str(&format!(" = {v}"));
                }
            }
        }
        (0x30, _) => {
            if let (Some(&lid), Some(&ctl)) = (data.get(1), data.get(2)) {
                let what = kwp::KwpFamily::ALL
                    .iter()
                    .flat_map(|f| f.tests())
                    .find(|t| t.lid == lid)
                    .map_or(format!("output 0x{lid:02X}"), |t| t.label.to_string());
                let act = match ctl {
                    kwp::START => "start",
                    kwp::STOP => "stop",
                    _ => "control",
                };
                m.push_str(&format!(": {act} {what}"));
            }
        }
        (0x18, true) => match kwp::parse_dtcs(&data) {
            Ok(d) if d.is_empty() => m.push_str(": no faults stored"),
            Ok(d) => m.push_str(&format!(": {}", d.iter().map(|d| format!("{} ({})", d.code, d.state())).collect::<Vec<_>>().join(", "))),
            Err(e) => return (format!("{m}: {e}"), true),
        },
        (0x1A, true) => {
            let text: String = data.iter().skip(2).filter(|b| b.is_ascii_graphic() || **b == b' ').map(|b| *b as char).collect();
            if !text.trim().is_empty() {
                m.push_str(&format!(": \"{}\"", text.trim()));
            }
        }
        _ => {}
    }
    (m, false)
}

fn named_sid(sid: u8) -> String {
    match service_name(sid) {
        "" => format!("service 0x{sid:02X}"),
        n => format!("{n} (0x{sid:02X})"),
    }
}

fn lid_name(lid: u8) -> String {
    let mut names: Vec<&str> = kwp::KwpFamily::ALL.iter().flat_map(|f| f.values()).filter(|v| v.lid == lid).map(|v| v.label).collect();
    names.dedup();
    names.sort();
    names.dedup();
    if names.is_empty() { format!("value 0x{lid:02X}") } else { format!("{} (0x{lid:02X})", names.join(" or ")) }
}

/// The value in a ReadDataByLocalIdentifier reply, when every family that has this identifier reads it the same way.
fn lid_value(lid: u8, data: &[u8]) -> Option<String> {
    let all: Vec<kwp::Value> = kwp::KwpFamily::ALL.iter().flat_map(|f| f.values()).filter(|v| v.lid == lid).collect();
    let first = *all.first()?;
    let same = all.iter().all(|v| v.size == first.size && v.divisor == first.divisor && v.offset == first.offset && v.unit == first.unit);
    let (raw, value) = kwp::decode(&first, data)?;
    Some(if same {
        format!("{value:.*} {}", first.decimals, first.unit).trim_end().to_string()
    } else {
        format!("raw {raw} (scaled by family)")
    })
}

/// Names for IAW bytes, from the family files.
struct Names<'a> {
    families: Option<&'a Families>,
}

impl<'a> Names<'a> {
    fn new(families: Option<&'a Families>) -> Self {
        Names { families }
    }

    fn id_frame(&self, frame: &[u8]) -> (String, bool, Option<&'a Family>) {
        if let Some(p) = frame_problem(frame) {
            return (format!("Looks like an ID frame, but {p}: a bad byte on the line, or a wrong speed"), true, None);
        }
        let Some(fams) = self.families else { return ("ID frame (valid)".into(), false, None) };
        match crate::families::identify(frame, fams) {
            (Some(f), Some(v)) => (format!("ID frame: {}, {}", f.data.label, v.label), false, Some(f)),
            (Some(f), None) => (format!("ID frame: {}, a variant OpenIAW does not list", f.data.label), false, Some(f)),
            _ => ("ID frame (valid), from a family OpenIAW does not know".into(), true, None),
        }
    }

    fn read_names(&self, cmd: u8, family: Option<&Family>) -> Vec<String> {
        let one = |f: &Family| {
            f.data
                .reads
                .iter()
                .filter(|(_, r)| r.cmds().contains(&cmd))
                .map(|(n, r)| match (r.bits, r.cmds().first() == Some(&cmd)) {
                    (16, true) => format!("{n} (high byte)"),
                    (16, false) => format!("{n} (low byte)"),
                    _ => n.clone(),
                })
                .collect::<Vec<_>>()
        };
        if let Some(f) = family {
            return one(f);
        }
        let mut all: Vec<String> = self.families.map(|fs| fs.values().flat_map(one).collect()).unwrap_or_default();
        all.sort();
        all.dedup();
        all
    }

    fn iaw_sent(&self, bytes: &[u8], family: Option<&Family>) -> (String, bool) {
        if bytes.len() != 1 {
            return (format!("{} bytes sent at once", bytes.len()), false);
        }
        let b = bytes[0];
        if b == 0xFF {
            return ("0xFF: stop (ends a running test)".into(), false);
        }
        if b == 0x00 {
            return ("0x00: the echo probe (no command; a lead that echoes sends it straight back)".into(), false);
        }
        if b >= 0x80 {
            let fams: Vec<&Family> = match (family, self.families) {
                (Some(f), _) => vec![f],
                (None, Some(fs)) => fs.values().collect(),
                _ => Vec::new(),
            };
            let mut names: Vec<String> = fams.iter().flat_map(|f| f.data.tests.items.iter()).filter(|t| t.byte.0 == b).map(|t| t.label.clone()).collect();
            names.sort();
            names.dedup();
            return (
                if names.is_empty() { format!("0x{b:02X}: an output test byte (bit 7 set)") } else { format!("Start test: {}", names.join(" or ")) },
                false,
            );
        }
        let names = self.read_names(b, family);
        (
            if names.is_empty() {
                format!("Read 0x{b:02X}")
            } else {
                format!("Read {}", names.iter().take(4).cloned().collect::<Vec<_>>().join(" or "))
            },
            false,
        )
    }

    fn iaw_reply(&self, cmd: u8, bytes: &[u8], family: Option<&Family>, history: &[(u8, u8)]) -> (String, bool) {
        let raw = bytes[0];
        let mut m = format!("Reply {raw}");
        if cmd < 0x80
            && let Some(f) = family
        {
            if let Some((_, r)) = f.data.reads.iter().find(|(_, r)| r.cmds() == [cmd] && r.bits == 8) {
                let v = r.formula.evaluate(u32::from(raw), &f.tables);
                m.push_str(&format!(" = {} {}", trim_num(v), r.unit));
            } else if let Some((n, r)) = f.data.reads.iter().find(|(_, r)| r.bits == 16 && r.cmds().first() == Some(&cmd))
                && let [.., (hi_cmd, hi), (lo_cmd, lo)] = history
                && *hi_cmd == cmd
                && r.cmds().get(1) == Some(lo_cmd)
            {
                // high, low, high again: the value stands when both highs agree (Link::read_word)
                if *hi == raw {
                    let v = r.formula.evaluate(u32::from(raw) << 8 | u32::from(*lo), &f.tables);
                    m.push_str(&format!(", high byte the same again: {n} = {} {}", trim_num(v), r.unit));
                } else {
                    m.push_str(", high byte changed while the low byte was read: read again");
                }
            }
        }
        if bytes.len() > 1 {
            m.push_str(&format!(", and {} more byte(s) after it", bytes.len() - 1));
            return (m, true);
        }
        (m.trim_end().to_string(), false)
    }
}

fn trim_num(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The capture as text, for copying: the summary, then one line per row.
pub fn to_text(c: &Capture) -> String {
    let mut out = c.summary.join("\n");
    out.push_str("\n\n");
    for r in &c.rows {
        let d = match r.dir {
            Dir::Sent => "sent",
            Dir::Received => "recv",
            Dir::Event => "    ",
        };
        out.push_str(&format!("{:>10.1}  {d}  {:<24}  {}{}\n", r.time_ms, r.bytes, if r.warn { "! " } else { "" }, r.meaning));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const IAW: &str = "# OpenIAW raw capture, format 1\n# port COM6\n# connection IAW\ntime_ms,event,data\n\
0.0,baud,7812\n1.0,purge,\n10.0,rx,55\n12.0,rx,B3\n14.0,rx,80\n16.0,rx,AD\n18.0,rx,08\n20.0,rx,3D\n\
200.0,tx,21\n201.0,rx,21\n203.0,rx,9A\n300.0,tx,22\n301.0,rx,22\n500.0,tx,FF\n501.0,rx,FF\n600.0,note,capture ends\n";

    #[test]
    fn iaw_capture_is_named_byte_by_byte() {
        let c = read(IAW, None).unwrap();
        assert_eq!(c.protocol, Protocol::Iaw);
        assert_eq!(c.port, "COM6");
        assert!(c.summary[1].contains("echo"), "{:?}", c.summary);
        let sent: Vec<&Row> = c.rows.iter().filter(|r| r.dir == Dir::Sent).collect();
        assert_eq!(sent.len(), 3);
        assert!(!sent[0].warn);
        assert!(sent[1].warn && sent[1].meaning.contains("no reply"), "{:?}", sent[1]);
        assert!(sent[2].meaning.contains("stop"));
        let got: Vec<&Row> = c.rows.iter().filter(|r| r.dir == Dir::Received).collect();
        assert_eq!(got.len(), 2, "echoes are folded away: {got:?}");
        assert!(got[0].meaning.starts_with("ID frame"), "{:?}", got[0]);
        assert_eq!(got[1].meaning, "Reply 154");
        assert!(c.rows.iter().any(|r| r.dir == Dir::Event && r.meaning.contains("7812")));
    }

    #[test]
    fn a_line_without_echo_keeps_replies_equal_to_the_command() {
        let text = "# OpenIAW raw capture, format 1\ntime_ms,event,data\n0,tx,21\n2,rx,21\n100,tx,22\n102,rx,40\n200,tx,23\n202,rx,41\n";
        let c = read(text, None).unwrap();
        assert!(c.summary[1].starts_with("No echo"), "{:?}", c.summary);
        assert_eq!(c.rows.iter().filter(|r| r.dir == Dir::Received).count(), 3);
        assert_eq!(c.rows[1].meaning, "Reply 33");
    }

    #[test]
    fn kwp_frames_are_split_and_named() {
        let req = kwp::frame(true, &[0x21, 0x30]);
        let rep = kwp::frame(true, &[0x61, 0x30, 0x03, 0x20]);
        let neg = kwp::frame(true, &[0x7F, 0x21, 0x12]);
        let mut text = String::from("# OpenIAW raw capture, format 1\n# connection KWP2000\ntime_ms,event,data\n0,break_on,\n25,break_off,\n");
        let mut t = 60.0;
        for b in kwp::frame(true, &[0x81]) {
            text.push_str(&format!("{t},tx,{b:02X}\n{},rx,{b:02X}\n", t + 1.0));
            t += 5.0;
        }
        text.push_str(&format!("{t},tx,{}\n", hex_bytes(&req)));
        for b in &req {
            t += 1.0;
            text.push_str(&format!("{t},rx,{b:02X}\n"));
        }
        for b in rep.iter().chain(neg.iter()) {
            t += 1.0;
            text.push_str(&format!("{t},rx,{b:02X}\n"));
        }
        let c = read(&text, None).unwrap();
        assert_eq!(c.protocol, Protocol::Kwp);
        assert!(c.rows[0].meaning.contains("fast wake-up"), "{:?}", c.rows[0]);
        assert!(c.rows[1].meaning.starts_with("StartCommunication"), "{:?}", c.rows[1]);
        assert!(c.rows[2].meaning.contains("Engine speed"), "{:?}", c.rows[2]);
        assert!(c.rows[3].meaning.contains("= 800 rpm"), "{:?}", c.rows[3]);
        assert!(c.rows[4].warn && c.rows[4].meaning.starts_with("Refused"), "{:?}", c.rows[4]);
    }

    #[test]
    fn other_files_are_refused() {
        assert!(read("time,rpm\n0,800\n", None).is_err());
    }
}
