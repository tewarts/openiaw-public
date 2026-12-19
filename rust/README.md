# OpenIAW in Rust

OpenIAW, the diagnostic tool for Weber-Marelli IAW ECUs. It replaced the earlier Python version, which was
removed from the repository in 0.1.1. Every ECU fact is in the family definition
files, `crates/iaw-core/families/`, built into the program, so each fact has one copy.

The look comes from the workshop design kit in `design/` at the repository root. The window uses Slint, with the
kit's marks, buttons and notices.

> **Not yet tested on a real car or a real ECU.** So far OpenIAW has only been checked against simulators: the
> ECUs' own ROM images running in an emulator, and the factory tester's own conversion code. Treat every reading
> as unconfirmed until you have compared it with a tool you trust. Each formula and constant is traced to its
> source in [docs/GROUND_TRUTH.md](docs/GROUND_TRUTH.md), and anything not yet confirmed is marked there
> and on screen.
>
> **The actuator tests are experimental.** They run real parts of the engine: the fuel pump, injectors, ignition
> and valves. Run them only on a bench ECU, or on a car with the engine stopped, nothing near the engine bay, and
> a way to stop the test. You use them at your own risk. The KWP2000 screen and the F40 support are the least
> tested parts. OpenIAW does not write or flash ECUs.

## What it does

- **Connect:** listens for the key-on ID burst. The Evo 2 is asked for its identity by query instead. Skip ISO
  (a pick by hand, readings only) is offered when the ECU cannot be identified.
- **Identification:** the frame, family, variant and its features, the lead (single K-line or two-wire), and link
  statistics. The car profile (VIN, engine, chip, injectors, MAP sensor, notes) is kept in `car_profile.json`
  (in `~/.marelli_iaw`, where it always was) and written into every recording; Copy identity puts the page on the clipboard.
- **Live values:** tiles grouped as Engine, Mixture, and Temperatures and electrical, or the scope: the picked values in lanes, each with its own scale, over the last 10 to 120 s, with Freeze and
  stepping, and every value under the pointer.
  Each tile shows the value in display units (mbar, °C), a confirmed or unconfirmed mark, the sensor signal
  voltage where it is known, and a trend trace over the last 10 s (values read every cycle) or 20 s. A stale value
  shows `--` and leaves a gap in the trace; an implausible one gets a tinted tile with a firm border. Polling…
  picks which values are read (fewer come round more often) or the AFR tuning preset, remembered per family.
- **Dashboard:** the Delta's instrument cluster (throttle, boost, rev counter, volt, injection time, coolant), with
  needles that travel smoothly between readings, the lamp grids, red peak markers (the trip knob resets them), a
  night mode, and the readings that have no dial in a line underneath.
- **Fault memory:** faults show only after three matching reads of the fault bits (the factory tester's rule), with
  their cause and help text; a lost link leaves them on screen as not current. Current and stored
  faults are counted (stored for the Evo 2 only), and the ECU status bits are listed apart from faults.
- **KWP2000:** the later Marelli ECUs (IAW 59M, 5AM, 5SM, MIU1, MIU G3) on their own screen: fast or 5-baud
  wake-up, identity, values, the fault list, Clear faults and the output tests IAWDiag documents (30 LID 07 / 00,
  engine stopped, and a coil only after the cylinders are confirmed cleared following an injector test).
- **Simulator:** an Integrale 16v, 8v Kat or Evo 2, with sliders for the engine and two faults to switch on.
- **Actions that change the car:** the actuator tests, from the red lock button in the header. The runner
  (`iaw-core/src/actuator.rs`) is the only code that can send a byte
  with bit 7 set. A test needs the ECU identified from its own frame, 5 reads of 0 rpm, the P8 not synchronised,
  the battery at 11 V or more and the link quiet for 3 s, and the cylinders confirmed cleared after an injector
  test before any ignition test (kept across reconnects for the whole run). The test byte is sent once; abort, a
  timeout, a bad echo, Disconnect and closing the program all send 0xFF, and a stop the ECU does not confirm
  always ends in "switch the ignition off". Each test asks first, in the design kit's confirmation dialog, with the exact bytes.
- **Recording and replay:** Record in the status bar writes the session to `Documents\OpenIAW recordings`, one
  CSV per recording in the v5 log format the Python version also wrote, so its recordings still replay. A
  recording of a simulator says so, and one cut short by a power loss replays up to its last whole row. Test requests and results, and gaps in the engine data, are written as events. The Connect
  screen lists the recordings; a replay drives every screen as if it were live, with pause, speeds from 0.25x to
  16x, and a timeline to click or drag, marked where each event happened. Nothing is sent during a replay.
- **EPROM:** opens an EPROM image (.bin) read from the chip (`iaw-core/src/eprom.rs`): it names the ECU from where its read table sits, lists the table (and compares it
  with the stock 90K-9B), and shows the injection and ignition maps of the 16v and 8v layouts with the axes read
  from the ROM. While a session runs, the 2 x 2 block of cells the engine is in is outlined, located as the ECU
  interpolates. It reports what is in the file and judges nothing; no checksum is known for these ROMs.
- **Two ECUs (Ferrari F40, 288 GTO):** a second lead on the Connect screen opens a second session, read only,
  and the Both ECUs screen shows the two side by side with the difference. Which bank each ECU runs is set in the
  loom, so the columns are named by lead; for an F40 the throttle sync, plenum and thermal checks run between them. No F40 family file exists yet: the second ECU is identified like the
  first, from its own burst, and one the family files do not know is not identified.
- **The "?" help:** on every live value and test: what it is and what to expect, each figure with its source,
  and how the number comes from the ECU's reply, worked through on the latest reading.
- **Workshop:** the workshop manual's idle set-up and wiring and sensor check, step by step with the live values
  for each step (they send nothing), and the 35-pin reference for the Delta, the F40 and the IAW 06/08/16/18.
  The help, guide and pinout texts are in `crates/openiaw/data/reference.json`.
- **Check the lead:** sends 8 x 0x00 (ignored by every IAW) and reports the
  echo (a single-wire K-line lead) and the adapter's round trip.
- **Simulated ECU (your EPROM):** a real EPROM image running on an MC6801U4 emulator, on the Connect screen, with
  the ignition, engine speed, sensor inputs and a pull-the-lead switch.

## Left out on purpose

- KWP2000 flashing and seed-key: IAWDiag's flash tools log in with SecurityAccess 27 and a 4-byte key computed
  from the seed, and the algorithm is not published or in our research.
- F40 actuator tests: no F40 ID frame has been seen from a car, so an F40 is never fully identified. The v4.1
  blueprint allows 0x80-0x83 once it is.
- The v4 register probe, the F40 drift slider and the Pectel trim sliders: none of them reached an ECU.

## Layout

```
rust/
  crates/iaw-core   protocol and facts, no UI: idframe, formulas, families, faults, sanity, link, session,
                    scheduler, poller, actuator (the test runner), kwp (KWP2000), logfile (recordings),
                    eprom (the image inspector), burst, leadcheck, f40
    families/       the family definition files and tables.json (SCHEMA.md describes them)
    tests/golden/   the factory tester's golden vectors
  crates/iaw-sim    the simulated ECU and bench model, the KWP2000 simulator and, in rom/, the ROM simulator:
                    a real EPROM on an MC6801U4 emulator (data/: the factory reference tables)
  crates/openiaw-setup  the installer
  crates/iaw-bench  the bench tools: `iaw-bench gate`, `iaw-bench rom-bridge`, `iaw-bench burst`
  crates/openiaw    the Slint window (ui/*.slint), the worker thread, the recorder and the replay, the tiles,
                    the cluster, the KWP2000 screen, the ROM simulator panel, the guides and the scope
  tools/dlltool-shim  see "Building on this laptop"
  scripts/env.ps1   sets up a PowerShell window to build
```

## Making a release

```
cargo build --release -p openiaw -p iaw-bench
cargo build --release -p openiaw-setup        # carries the two programs and docs/USER_GUIDE.md
```

For a public release, build from the public copy (`scripts/export_public.sh`) with symbols stripped and this PC's
folders remapped, so no local path ends up in the programs: set `CARGO_ENCODED_RUSTFLAGS` to `-Cstrip=symbols` and
one `--remap-path-prefix=<folder>=/...` each for the cargo and rustup folders, the checkout and the target folder
(separated by the 0x1F character), then check with `grep -a -c <user name>` on each .exe that none is left.

`target/release/openiaw-setup.exe` is the installer (per user, no administrator rights: Start menu, Settings >
Apps, uninstall.exe). `openiaw-setup --quiet --dir <folder> --no-shortcuts` installs without asking or
registering, for checks. The user guide is [docs/USER_GUIDE.md](docs/USER_GUIDE.md); the bench kit is
[docs/BENCH_KIT.md](docs/BENCH_KIT.md).

## Building on this laptop

The Rust toolchain lives in `%USERPROFILE%\dev-tools` and is not on PATH, and it is the windows-gnu one. Its
`dlltool` needs a GNU assembler that is not installed, and Slint's Windows crates need `dlltool`. The shim in
`tools/dlltool-shim` makes up for that: it runs the toolchain's GNU dlltool and assembles with Zig, which is also
in `dev-tools`. Using Zig's own dlltool instead builds, but the font library's build step then crashes, so don't.
`scripts/env.ps1` builds the shim the first time and puts it on PATH:

```powershell
cd "$env:USERPROFILE\Desktop\marelli IAW diagnos\rust"
. .\scripts\env.ps1
cargo run -p openiaw            # the program
cargo test --workspace          # golden vectors, family-file checks, the simulated ECU end to end
# the EPROM inspector and the ROM simulator against the decoded stock ROMs (skipped without the folder; with it
# set, a missing image fails):
$env:MARELLI_ROM_DIR = "<folder of decoded EPROM images, e.g. i16VMK1.bin>"
cargo test --workspace
```

Where `design/` is a git submodule, a fresh clone needs `git submodule update --init` first.

## Checking the screens without a keyboard

`openiaw --snapshot <folder> [simulator]` connects to a simulator (0 the 16v, 1 the 8v Kat, 2 the Evo 2), changes
the engine speed part way, and saves the Live values and Dashboard screens as PNG files, then quits.

`openiaw --snapshot <folder> <simulator> <test id>` (for example `0 vae` or `2 clear_faults`) runs one actuator
test on the simulator and saves the tests screen, the confirmation dialog, the test running and its result.

`openiaw --snapshot <folder> <simulator> record` records the simulator for a few seconds into `<folder>`, then
replays the recording, pausing, jumping back and playing at 4x, and saves the screens on the way.

`openiaw --snapshot <folder> <simulator> eprom <image.bin>` opens the image on the EPROM screen, connects to the
simulator and saves both maps with the engine's cells outlined.
`openiaw --snapshot <folder> <simulator> both` connects the simulator on both leads and saves the Both ECUs screen.
`openiaw --snapshot <folder> <simulator> help` and `... workshop` save the help dialogs and the Workshop screen.
`openiaw --snapshot <folder> <simulator> kwp` connects the KWP2000 screen to its simulator and clears its faults.
`openiaw --snapshot <folder> <simulator> scope` runs the drive cycle and checks the scope, Freeze and stepping.
`openiaw --snapshot <folder> <simulator> polling` picks a few values, then AFR tuning, and saves the dialog.
`openiaw --snapshot <folder> 0 rom <image.bin>` runs the image on the ROM simulator and saves the screens.
`openiaw --snapshot <folder> <simulator> simwin` picks the simulator, drives it from the Simulator controls window,
connects, and checks the window follows a preset and closes when a lead is picked.
`openiaw --snapshot <folder> <simulator> dashwin` pops the dashboard out into its own window and saves it, by day
and by night.
`openiaw --snapshot <folder> <simulator> wideband` runs the simulated wideband beside the simulator, records, saves
the Connect, Live values, dashboard and measured AFR screens, then adds the recording to the AFR table and exports
it as .dif.
`openiaw --snapshot <folder> 0 tools <capture.txt>` saves the VIN decoder with a VIN typed in, and the capture
window reading the capture.
`openiaw --snapshot <folder> 0 audit` clicks through every screen in 77 hostile steps (rust/docs/UI_AUDIT.md) and
writes `audit.log` with the state after each.
A snapshot run never changes the saved settings.

In a replay, Space pauses and plays, and Left and Right step 1 s (with Shift, 10 s).
