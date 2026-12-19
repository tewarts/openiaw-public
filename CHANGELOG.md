# Changelog

The family definition files in `rust/crates/iaw-core/families/` carry their own version, separate from the
application's. Every log records the definition version it was made with (the `definition_version` header line),
so an old log can be re-read with the facts that were current at the time. Bump a file's `version` whenever one of
its facts changes, and list it here.

## Family definition files

### 2026-12-19.1 (early IAW file)

- Early IAW: the overboost command's note says why it reads 95 % at idle and with the engine off. The 16v ROM sets
  0x7BB3 (95 %) at power-on and holds it, with the regulator cleared, while the throttle is closed (raw 80 or less;
  it regulates again above raw 88), and 95 % is also its ceiling (`$C0B8`, `$CA27`, `$CBB3`; period 33,333 ticks
  at `$FC30`). A real 16v read 95 % at idle in a tester's capture.

### 2026-12-17.3 (both files)

- P8: the ID burst is confirmed in both Evo 2 ROMs (routine `$95CD`): 5000 baud, 1 start, 8 data, 3 stop, not
  inverted. The 1200-baud second try is gone.
- P8: the single-injector tests note RP Lab's P8 test list; their bytes are still from one lineage only.

### 2026-12-17.2 (both files)

Every formula and constant was traced to its source; see `rust/docs/GROUND_TRUTH.md`.

- Early IAW: the 16v's 3-bar MAP takes over at raw 211 and up (M6-A `$8216`), not above 211.
- Early IAW: the CO trimmer shows the raw value, as FLT M6-B does. Variants can now override a read's formula
  (`read_overrides`), and four carry the factory tester's own trimmer centre: 170 on 90K-9B, 8JD-SJ and 0A0-F6,
  128 on the HF 4WD (M6-A `$C9B4`, M1-C `$C198`). It was 170 on every ECU before.
- P8: TRIMRAM is factory (M23-A conversion `$8F5C`: raw minus 128).
- P8: the injector test's help is the factory's text, not "5 clicks".

### 2026-12-17.1 (both files)

- `confirm_reads` is 3: the FLT cartridges report a bit only after it is seen on 3 or 4 passes in a row.
- The cam and TDC / rpm sensors' reason bits keep neutral words: the stuck-low / stuck-high polarity is proven for
  the `$EB5C` range checks only.
- Early IAW status 0x10 bit 3 is "Throttle at idle or wide open": the ROM also sets it above raw 210.

### 2026-10-26.2 (both files)

Wording only, no fact or scaling changed: the notes now read right in the Live data "?" help.

- **Early IAW:** the rpm note says the ECU does not latch the two bytes and how this program reads them (the
  factory tester's high-low-high check, then sliding windows and the low byte across a byte boundary).
- **P8:** the injection-time note says 0 ms with the engine running is fuel cut-off on the overrun.

### 2026-10-26.1 (both files)

**Early IAW (`iaw-early-b380`)**

- Injection phase `0x0C`: confidence raised from unverified to factory. FLT M6-A's display page, run in the
  emulator over every raw value, shows 720 − 90 × ⌊raw ÷ 4⌋ down to 270° at raw 20, then 270°. That equals
  M6-B's 720 − 22.5 × raw at every 90° step. The formula is unchanged. Values below 270° come only from M6-B, and
  what the angle is measured from is still to be checked on an engine.

**P8 (`iaw-p8-cd85`)**

- Mixture strength (`0F` bit 1) now shows a cause: `11` bit 0 set means running lean, clear means running rich.
  FLT M23-A's guided procedure for this fault tests that bit (or its stored copy `1F` bit 0) and lists lean or
  rich causes accordingly. IAWDiag's bit 5 does not apply to these ECUs.
- Throttle sensor (`0F` bit 7): reason bit 3 removed, so no cause is shown. M23-A never reads a throttle reason
  bit, and IAW Scan 2 (bit 3) and LanciaTrek (bit 4) disagree. The early IAW keeps its ROM-proven bit 3.
- Cam sensor (bit 6) and rpm sensor (bit 5) reasons: unchanged, now backed by M23-A's own procedures, which test
  them after a start attempt.
- Register `0x0B`: renamed from `raw_0b` to `co_trim`, confidence factory. FLT M19-A (P8 4T/4U/4S/4J, Dedra
  471–474) reads it and labels it TRIMMER, shown raw. M23-A, the Evo 2's module, never reads it and shows TRIMRAM
  `0x19` instead. IAW Scan 2's "idle stepper" label has no factory support.
- Injection phase `0x0C`: confidence raised to factory (same scale as on the early IAW).
- TRIMRAM `0x19`: source now cites M23-A's item label; its −128 centre still comes from IAW Scan 2 (derived).

Schema: a fault's `reason` may carry its own `words` when its cause is not the sensor stuck-low / stuck-high
polarity.

### 2026-10-25.1 (both files, first version)

The family files as they stood at the end of 25 October. The version was set when they were created and not bumped
for three later same-day revisions, which added the early tests' durations and behaviour measured on the ROMs, the
P8 test framing (`end_by`, `stopped_status`), and the early IAW's note that faults clear only at key-off.

- **Early IAW:** Delta HF 4WD, 8v, 8v Kat (8JD-SJ, 8PI-SS), Evo 8v Kat, 16v (90K-9B, 90M-9C) and Evo 1. Factory
  scalings from the FLT M6-B golden vectors, per-variant read-table limits (`0x18`, `0x14`, `0x11`), the early fault
  layout with ROM-proven reason polarity, status bits, and tests `0x80`–`0x84` with no unlock and no clear command.
- **P8:** Evo 2 (PTP-CF and late). FLT M23-A scalings, read table to `0x40`, active / confirmed / stored fault views
  with counters, the P8 fault layout, and the `AA nn FF` test list including the `0x86` clear; the special routines
  (`0x87`, `0x91`, `0x92`) disabled.

## Application

### Not released yet

- Lead list: each port names the chip behind it (FTDI, CH340, Prolific, Silicon Labs, Bluetooth), FTDI leads come
  first, and a lead plugged in is found and picked within two seconds (back from the Python version).
- Check the lead: also says when the port is not there, what chip it is, and for an FTDI lead whether its latency
  timer is 1 ms (read only).
- Simulator controls in their own window again, opened when a bench simulator is picked (back from the Python
  version).
- Raw capture reader: captures are listed with the recordings and open byte by byte with what each byte means, for
  early IAW and KWP2000.
- VIN decoder window on the Connect screen, with no car needed.
- Dashboard in its own window (**Own window** under the cluster), for a second screen or a laptop on the passenger
  seat: keep on top, full screen with F11, night mode shared with the main window.
- F1 to F9 open the screens in the tabs' order (F1 Connect ... F9 KWP2000).
- A warning while connected when the lead answers slowly (more than 10 ms a reply, judged with the engine stopped
  only: a running ECU answers more slowly by itself).
- The main window and the dashboard window open where they were left, if that is still on a screen.
- **Wideband lambda:** a wideband controller on its own lead, read beside the ECU (Innovate LC-1, LC-2, LM-2 and
  MTX-L; AEM UEGO gauge and X-Series; PLX SM-AFR; Zeitronix Zt-2 and Zt-3), or a simulated one. Its AFR and lambda
  show on the Live values and the dashboard and go into recordings. Only published serial formats are read; the
  Zeitronix scale is not published and is marked so.
- **Measured AFR by map cell** on the EPROM screen: the live wideband, recordings and other programs' wideband logs
  (CSV from Zeitronix, Innovate or a spreadsheet) binned on the injection map's own cells, or a plain grid with no
  image (back from the Python version).
- **Export .dif** for any recording: the table format LogWorks exports, which spreadsheets open (back from the
  Python version).
- `iaw-bench capture <file>` prints what each byte of a raw capture means.
- Code tidied to the Rust linter's advice: no notes left. Four rules are set aside where following them would be
  wrong, each with a comment saying why. Nothing the program does has changed.

### v0.1.4 (2026-12-18)

- A hostile click-through of every screen ([rust/docs/UI_AUDIT.md](rust/docs/UI_AUDIT.md)) found no crash and 12
  faults, all fixed. The most important: a test confirmed twice, or while another test ran, could start by itself
  when the first ended. Run buttons are now offered only while every check passes.
- `--snapshot <folder> <sim> audit` runs the click-through again.
- A second reading of every change since v0.1.0 ([rust/docs/AUDIT_2026-12.md](rust/docs/AUDIT_2026-12.md), "Second
  look"). Fixed: one stray byte could switch the line to echo for good and fail every read after it; a lead pulled
  out during a test now says to switch the ignition off; a recording that cannot be written gives the real reason.
- Tests on faulty lines: a lead pulled out mid-read, the wrong COM port, slow and echoing adapters.
- The 8v ROM's rev limits (6996 and 7296 rpm) are shown on the EPROM screen, as for the 16v.
- Cancel at "ECU not identified"; Connect waits for the lead check; clearer messages for a busy COM port and a
  pulled lead.
- The user and tester guides checked line by line against the screens and corrected.
- **VIN decoder:** the car profile's VIN is decoded on the Identification screen (maker, model, check digit, model
  year, serial), from published rules only (ISO 3779, 49 CFR 565.15, the Wikibooks maker and Ferrari tables). A VIN
  in a KWP2000 ECU's identification text is decoded too. Nothing is sent to an ECU for it.

### v0.1.3 (2026-12-17)

- **Raw capture:** a tick box on the Connect and KWP2000 screens writes every byte sent and received on a real
  lead, with its time, to a text file in the recordings folder. For ECUs OpenIAW cannot read yet (the F40's) and
  for test reports. Simulators are never captured.
- README: a quick look at the screens, with screenshots taken on the simulators.

### v0.1.2 (2026-12-17)

- **Actuator tests are experimental and off at first.** Both test screens explain why and offer "I understand:
  switch tests on"; the choice is kept, can be switched off again, and a test is refused in code without it.
- **Ground truth:** every formula and constant traced to its source (`rust/docs/GROUND_TRUTH.md`). The 3-bar
  switch point, the CO trimmer's centre, TRIMRAM and the P8 injector help were corrected; the Evo 2 ID burst is
  confirmed; the F40 limits are marked as rules of thumb; 23 reference rows with no source were removed, among
  them the IAW 06/08/16/18 pin table.
- Licence: GPL-3.0-or-later. New: `rust/docs/TESTING.md` for beta testers and a test-report form on GitHub.

### v0.1.1 (2026-12-17)

An adversarial audit by twelve reviewers (KWP2000, the early-IAW link, actuator safety, threads, crashes, files,
formulas and data, the 6801 emulator, the screens, the installer, the tests, and dead code). What changed:

- **Safety:** the injector-then-coil rule holds across reconnects, for any injector byte sent, and now on KWP2000
  too (a coil test needs the cylinders-cleared tick). Abort before anything is sent sends nothing. Disconnect and
  closing the program stop a running test on both protocols; an unconfirmed stop always shows "switch the
  ignition off". A KWP2000 test stops if the engine speed cannot be read. The header says "Test running" while one
  runs. Ctrl+C stops the whole bench gate, and a gate with no written report fails.
- **Links:** KWP2000 purges after the fast-init break, waits 5 s after a busy reply, paces its bytes, checks frame
  lengths and reconnects a lost session. The early IAW checks the lead's echo three times (and again on Skip
  ISO), drops late replies, uses each family's timing (the P8's 1 s replies), needs three good replies to leave
  Lost, reads one value a cycle while lost, and lets go of the port at once on Disconnect.
- **Faults:** three agreeing reads of the fault bits only (live status bits in the same register no longer stop a
  fault being confirmed); never shown as current while the link is lost.
- **Data:** an rpm period of 0xFFFF reads as stopped; the P8's idle-valve self-cleaning is not flagged; the 3 bar
  tile is "Manifold pressure".
- **Files:** settings and the car profile are written through a temporary file and never over a damaged file; a
  recording is never written over; one cut short by a power loss replays to its last whole row; damaged logs,
  captures and huge images are refused instead of crashing or hanging. Simulator recordings say so on replay.
- **Emulator:** DAA, timer flag clearing, the TE / RE pin directions, the SCI preamble, the overflow and capture
  timing and the framing-error block now follow the MC6803 data sheet.
- **Screens:** nothing from the last ECU stays on screen as current after a disconnect; the dashboard's test,
  replay and logging lamps work; the second ECU's lead starts on a real port, never a simulator; a socket://
  bridge counts as simulated; the test confirmation says whether it is being recorded.
- **Installer:** Windows programs by full path, a marker file before any uninstall, files before the registry, and
  safe quoting.
- **Old code removed:** the Python version, its tests and tools (the family files, simulator tables and golden
  vectors moved into `rust/`), the Python comparison code, and seven unused Rust items.

What the audit left for later, and why, is in `rust/docs/AUDIT_2026-12.md`.

### v0.1.0 (2026-12-17, Rust, the first release)

The program is rewritten in Rust (`rust/`) with the shared design kit, and that version is now the main one.
It covers every screen of v5 and every development and bench tool, and adds:

- the EPROM tools (the image inspector, the read table compared with the stock 90K-9B, the maps with the
  engine's cells outlined while connected);
- the Ferrari F40 and 288 GTO: a second ECU on a second lead, and the bank checks between them;
- a KWP2000 screen for the later Marelli ECUs (59M, 5AM, 5SM, MIU1, MIU G3): identity, values, faults,
  Clear faults and the actuator tests (as IAWDiag drives them, behind an engine-stopped interlock and an
  ECU-confirmed stop). Reprogramming is left out: its security key algorithm is not known;
- the scope on the Live values screen;
- the ROM simulator on the Connect screen (a real EPROM image on the MC6801U4 emulator) and `iaw-bench`: the bench
  gate, the ROM bridge and the pin 8 burst decoder;
- a one-file installer for the current Windows user, and a user guide (rust/docs/USER_GUIDE.md).

The Python version below was removed in v0.1.1.

### v5.0.0 (2026-10-26, Python, now the legacy version)

A rebuild of the diagnostic path on facts from the factory testers and the ECU ROMs:

- **Name:** the program is now **OpenIAW** (it was the Marelli IAW Diagnostic Suite). The Python package
  (`marelli_iaw`), the settings folder (`~/.marelli_iaw`) and the log-file header (`# marelli_iaw v5 log`) keep
  their names, so saved settings and existing logs carry over.
- **Identification:** from the ECU's own key-on ID frame, through a guided connect (ignition off, connect,
  ignition on). There is no wildcard fallback. Skip ISO (engine already running) is read-only.
- **Data:** every read and scaling comes from the family files. Values with no fresh reply are shown as `--`,
  never repeated, and the session goes Lost and recovers.
- **Tests:** they run only through the test runner and its interlock (see `docs/USER_GUIDE.md`), and every path out
  of a test that could leave it running sends 0xFF.
- **Faults:** the two factory layouts, confirmed by two equal reads. On P8 there are active, confirmed and stored
  views with counters, and the fault clear reports what it removed.
- **Logs and replay:** CSV logs with gap markers and the ECU's identity, which replay through the app with nothing
  sent.
- **Simulators:** the ROM-based simulated ECU runs real EPROM images on the 6801 emulator behind a local TCP link,
  as a launcher choice; there is also the bench simulator on the factory tables.
- **EPROM inspector:** the variant is named from its read table, and the maps are shown with the ROM's own axes and
  cell order.
- **Interface:** a new start window with three modes (car, simulated ECU, bench simulator); a car needs only the
  lead's port, since the ECU is identified from its frame. The main window is the same for a car and the
  simulators: a header with the ECU and session state, six tabs (Live data cards, Faults, Tests with the interlock
  checklist and a card per test, Log and replay, EPROM, ECU and car), and a status bar. Simulator controls are in
  their own window. The v4 tools moved to a Legacy (v4) tab shown only in bench simulator sessions. sv-ttk light and
  dark themes, following Windows by default.
- **First car session (Evo 1, 2026-10-26):** identified from its own frame (`55 B3 80 02 91 9B`). Engine speed
  dropped out with the engine running: the ECU changes the rpm word while its two bytes are read, and the old
  check gave up after two tries. 16-bit reads now read their bytes with no pause between them, in up to six
  sliding windows, and a value that will not settle is a missed reading rather than link trouble. The status
  bar warns about a slow lead (an FTDI latency timer left at 16 ms). Not yet re-checked on the car.
- **Scope:** one lane per trace with its own scale, a drawn colour swatch and the current value; a trace picker
  (**Traces...**, remembered); gaps where a value had no fresh reply; a hover readout; a 10-120 s window. Each
  picked trace takes a free colour from the eight-colour palette and keeps it; past eight they are grey.
- **Dashboard:** a pop-out window (header button) laid out as the Delta's instrument cluster, with the same dial
  markings and lamp symbols in the Lancia style. The dials show throttle in the speedometer's place, boost (from
  the key-on, engine-off MAP reading), volt, injection time, coolant and rpm. There are twelve lamps plus the
  check engine light, each fed by a read, a status bit or the session; a lamp whose input this ECU does not send
  stays dark and says so. It has peak markers, a night mode, keep on top and full screen. A value with no fresh
  reply drops its needle to the stop in grey. Needles travel at a steady speed to each reading over the time
  readings take to arrive, and the dials are one image (with Pillow), so a frame repaints in about 3-4 ms instead
  of 15.
- **Scope and replay:** one set of transport controls under the scope for a live session and a replay alike
  (10 s back, 1 s back, **Pause** / **Play**, 1 s and 10 s forward, and the state: live, how far behind live, or
  where the replay is). **Pause** holds the scope to inspect it (live: the data keeps coming in behind it, and the
  step buttons and the mouse wheel move the view back and forth; replay: the replay pauses). During a replay a timeline of the whole
  log (engine speed and throttle) sends the replay anywhere, refilling the scope with the log before that point, and
  **Speed** plays it at 0.25x to 16x. The replay stays open at the end of the log. Keys on that tab: Space pauses and plays,
  Left and Right step 1 s (Shift: 10 s) and scrub while held.
- **Polling:** **Polling...** on the Live data tab picks the values read from the ECU, laid out as the scope's
  trace picker, with each value's update interval for the boxes as ticked. The schedule re-balances for the chosen
  set: the every-cycle class may cost what the default fast reads do, and the values left move up into the room
  (with everything chosen it is the default schedule). Engine speed, battery and the status registers are always
  read; raw registers keep their class. Remembered per ECU family.
- **AFR tuning polling:** a preset in **Polling...** for fuel tuning with a wideband: engine speed, MAP (and the
  3-bar MAP), throttle and injection time every cycle, the ECU's lambda values every 4th, temperatures, battery
  and CO trim every 16th, faults every 5 s. About 23 % faster on the simulated 16v (8.7 rather than 7.1 updates a
  second). Logs record the polling mode in their header.
- **v4 wizards and actuator grid removed** from the Legacy tab, with the v4 command queue behind them
  (`enqueue_active_command`): Wizard B's adaptation resets and TRIMRAM / ALFAFTR writes, and the invented 0x80-0x8C
  actuator list. They only ever produced a "not sent" message; the only bit-7 bytes the program can send are now
  the test runner's.
- **Wiring and sensor check (Tests tab):** the Weber-Marelli workshop manual's circuit-by-circuit check of the
  IAW with a distributor (pp. 2-12), 16 steps from the ECU grounds to the canister valve: what to measure, with
  which meter setting, when and the manual's figure; what a wrong reading points to; the ECU's own reading of the
  circuit; and the actuator test for it, run through the Tests tab's interlock. Each step is marked as expected,
  out of range or not checked, and the summary copies to the clipboard. The v4 "Wizard B" (adaptation resets and
  TRIMRAM / ALFAFTR writes) is not brought back: its bytes run other tests on the Evo 2 (0x89 rev counter, 0x90
  canister purge) or undecoded factory routines (0x91, 0x92), and nothing on the early IAW.
- **UI pass (2026-11-10):**
  - labels on tiles, chips and the status bar paint their own colour: sv-ttk's label paints none, so every one
    showed the window's colour behind its text (dark boxes on the tiles in the dark theme, and state chips such as
    "Identified" with no colour at all);
  - the Pinout page shows the selected pin's whole row under the table (its columns cut long text off), and names
    its connector by the ECUs it covers rather than an internal table name;
  - the Identity page puts the car profile beside the ECU's details: under them it ran off the bottom of the window,
    Save button and all;
  - an empty Live data page says what it is waiting for and where to look (the Connect window);
  - one name for recording, **Record** / **Stop recording**, in the header and on the Log tab;
  - the scope's lane names and their "?" no longer run into the lane's scale;
  - the test checklist's note sits under the checklist, not at the foot of the column;
  - table headings line up with their columns; the header's state no longer sits off to the right before an ECU
    is identified;
  - the help windows: a test's warning once (not again in the note under it), family notes end as sentences, and
    numbers without a thousands separator, as everywhere else (1051.9 mbar);
  - the Identity page says the immobiliser is "not read by this program" (not "not read (v5.0)");
  - the test cards and the run confirmation no longer show the test's byte (0x80...): the "?" help still gives
    it, under how the test is sent.
- **Audit fixes (2026-11-10):**
  - the serial port opens with DTR and RTS already off; before, pyserial raised both for a moment on every
    connect and the lead check;
  - an unexpected error while a test byte is out (a bug in a screen callback, say) now sends the 0xFF stop
    before it goes on, as a port or link error always did;
  - a replay jump and Left / Right no longer stall: each reading added to a card's trace used to redraw it
    (seconds on a full 16v log); traces now draw once a screen update, and only while Live data shows;
  - every snapshot goes into the scope and the traces, not only the newest of each screen update, so a replay
    at 2x and over no longer skips rows;
  - **Play again** at the end of a replay restarts it in one press (it used to pause first);
  - the low-battery banner no longer pops up while cranking or with the engine running;
  - closing the Dashboard while it settles from a resize no longer leaves a redraw for a closed window.
- **Live data trends:** each card has a small trend trace of its last 10 s (values read every cycle) or 20 s
  (the others), with no scale, a gap where there was no fresh reply. During a replay the cards no longer come and
  go when a row leaves a value out (every value seen keeps its card), and a jump refills the traces. The trace
  is a smooth curve through the readings that never overshoots them, anti-aliased with Pillow.
- **Live data layout:** each group of cards is an even block that fills the width (9 values at 4 a row are 3 rows
  of 3, not 4 + 4 + 1); a short last row is centred.
- **Main window resizing:** dragging the window took 0.2-1.9 s a step, by tab. Now about 80 ms, with one
  0.1-0.3 s layout when the size settles:
  - while the size is changing the tabs leave the window, and they are laid out and painted once the size has
    not changed for 150 ms;
  - sv-ttk's notebook border, table field and column headings, small images stretched over large areas, are
    drawn as flat elements;
  - where the Windows 11 font sv-ttk asks for is missing (Windows 10), its fonts use Segoe UI instead of falling
    back to Arial;
  - the Live data cards are drawn on one canvas, each the same fixed size, flowing into as many columns as fit
    (a scrollbar shows when they do not fit); the test cards no longer stretch.
- **Tests tab:**
  - A ? on each test card gives what the test does, what to expect (sourced), and how it is sent.
  - A low battery (below 11 V) pops up a red banner under the header on every tab, with the reading and what to
    do; the checklist says why the tests need 11 V. 11-11.8 V warns, against the workshop manual's key-on figure.
  - **Idle set-up (workshop manual)** guides the manual's procedure with live values and sends nothing, with a
    target bar for the speeds to set: a dot at the live speed that turns green inside the band (this program's
    ±25 rpm around the manual's single figures, the manual's own 650-700 rpm for the anti-stall screw). It replaces
    v4's Wizard A, whose 35-45 % idle-valve target and 90 °C gate had no source.
- **Simulated ECU, engine speed:** a Speed slider in the Simulator controls (ignition on; key off stops the
  engine), with what the ECU reports beside it. The emulator drives the crank-pulley sensor (four notches a
  revolution, from the workshop manual) on input capture 1 and the distributor's sync sensor (two pulses 180
  degrees apart every 720) on input capture 2, placed where the ROM's own firing-order table expects them: the
  16v, 8v Kat and Evo ROMs measure the driven speed, keep answering the tester and set no fault. The emulator's
  input-capture flags were the wrong way round, and its $08 timer register now aliases capture 1 as on a 6801.
- **Bench:** `python -m marelli_iaw.bench.gate` (see `docs/bench/BENCH_KIT.md`), on a bench ECU or, with
  `--car`, on an ECU left in the car (car-safe tests only: never the injectors or ignition).
- **Release:** `python tools/release_check.py`.

Not yet proven on a real ECU: the gate has only been rehearsed on the ROM simulator. The tests run the ROMs' own
code there, but the release check stays NOT READY until a gate run on real hardware passes (a bench ECU, or the
car with `--car`).
