# OpenIAW user guide

OpenIAW reads and tests the Weber-Marelli IAW engine ECUs of the Lancia Delta Integrale (8v, 8v Kat, 16v, Evo 1 on
the early IAW; Evo 2 on the P8), the Ferrari F40's two IAW 04F ECUs, and on its KWP2000 screen the later Marelli
ECUs (IAW 59M, 5AM, 5SM, MIU1, MIU G3). This guide is for version 0.1.

The rule behind everything it does: **the ECU is identified only from what the ECU itself sends**, values are
scaled with the factory tester's own formulas, and anything that changes the car goes through one interlocked
path and asks first.

## Installing

Run the installer from the release page (`OpenIAW-<version>-setup.exe`). It installs for your Windows user only (no administrator rights), in
`%LOCALAPPDATA%\Programs\OpenIAW`, with a Start menu entry, and appears in Settings > Apps, where it can be removed.
Or unpack the zip anywhere and run `openiaw.exe`: it needs nothing else.

Settings and recordings live outside the program folder, so an update or a removal keeps them:

| What | Where |
| --- | --- |
| Recordings | `Documents\OpenIAW recordings` |
| Car profile, preferences (the last lead, the polling choice, the scope) | `%USERPROFILE%\.marelli_iaw` |
| Bench gate reports | `bench_reports` in the folder it was run from |

## What you need for a car

- An FTDI FT232R "KKL" lead (VAG-COM 409.1 type). FTDI chips give the exact 7812.5 and 5000 baud the ECU uses.
  **Set the lead's latency timer to 1 ms** once: Device Manager > Ports (COM & LPT) > the lead's USB Serial Port >
  Properties > Port Settings > Advanced > Latency Timer. At the 16 ms default every read takes about 30 ms and
  more engine-speed readings are missed with the engine running.
- A Fiat 3-pin diagnostic socket to OBD adaptor. ECU pins 8 and 27 are the tester line, pin 11 is ground.
- 12 V for the lead. **The 3-pin socket has no +12 V**, so feed the lead's OBD pin 16 (a cigarette-lighter lead is
  usual). Without it the lead's K-line side is dead.

Plug the lead in before starting OpenIAW, or at any time while nothing is connected: the lead list names the chip
behind each port ("COM4 (FTDI USB lead)"), lists FTDI leads first, and picks a lead that is plugged in when the
last one used is not. A lead plugged in or pulled out is noticed within two seconds.

Before the first connection press **Check the lead** on the Connect screen. It says whether the port is there at
all, what chip is behind it (FTDI is the one to have), and for an FTDI lead whether its latency timer is set to
1 ms (read from Windows, never changed). It then sends only `0x00`, which every IAW ignores, and says whether the
lead echoes (a single-wire K-line lead does; both kinds work) and how fast the adapter answers.

## Connecting

1. On the **Connect** screen pick the lead's COM port in **Lead or simulator**.
2. **Ignition OFF, press Connect, ignition ON** within 10 seconds.
3. At key-on the ECU sends its six-byte ID frame once, for example `55 B3 80 AD 08 3D`: Delta Integrale 16v,
   WH4W.08 90K-9B. The Evo 2 (P8) sends none and is asked for its identity instead.

| Result | What you can do |
| --- | --- |
| **Identified** from its own frame | Everything that ECU has: values, faults, tests |
| **Family only** (a known family, an unknown code) | Read only |
| **No valid frame** | The screen lists what to check. **Try again** (a fresh key cycle), **Cancel**, or pick the ECU by hand |
| **Use this ECU, read only** (the factory tester's Skip ISO, for when the engine is already running and no frame can come) | Pick the family and variant by hand; read only |

A frame that fails the parity and checksum rule is shown as rejected and never used.

## The screens

- **Identification:** the frame, family, variant and its features, the lead type and link statistics, and the
  car profile (VIN, engine, chip, injectors, MAP sensor, notes), which is written into every recording.
  The VIN is decoded as you type it: the maker, the model where the published codes give it (the Delta's type 831;
  the F40's engine, model and market), the check digit and the model year. Cars built for Europe usually carry 0
  for both, so those say "not coded". No ECU here sends a VIN: it comes from the car's plate. A KWP2000 ECU whose
  identification text holds a VIN shows it decoded too. **Copy identity** puts the page on the clipboard.
- **Live values:** tiles in three groups (Engine, Mixture, Temperatures and electrical). Each shows the value, the
  sensor's signal voltage where it is known, and a trend over the last 10 or 20 s. `--` means no fresh reply; a
  tinted tile with a firm border looks implausible for its sensor (the ECU decides faults; this is only a hint).
  **Scope** shows picked values in lanes with their own scales over 10-120 s, with **Freeze**, stepping and the
  values under the pointer. **Polling…** chooses which values are read: fewer values come round more often; the
  AFR preset is made for mixture tuning.
- **Dashboard:** the Delta's cluster (throttle, boost, rev counter, volts, injection time, coolant), the warning
  lamps, red peak markers (the trip knob resets them) and a night mode. **Own window** moves it to a window of its
  own, for a second screen: **Keep on top**, and **Full screen** (F11; Escape leaves it). The window opens where it
  was left.
- **F1 to F9** open the screens in the tabs' order: F1 Connect, F2 Identification, F3 Live values, F4 Dashboard,
  F5 Fault memory, F6 Workshop, F7 EPROM, F8 Both ECUs, F9 KWP2000 (the last two when shown). The main window
  opens where it was left, if that is still on a screen.
- **Fault memory:** a fault shows only after three matching reads (the factory tester's rule), with its cause and help. The ECU's status bits
  are listed apart from the faults.
- **Workshop:** the workshop manual's idle set-up and wiring and sensor checks, step by step with the live values
  for each step, and the 35-pin reference for the Delta, the F40 and the IAW 06/08/16/18.
- **EPROM:** open a chip image (.bin). It names the ECU from its read table, compares the table with the stock
  90K-9B, and shows the injection and ignition maps with their axes; while connected, the cells the engine is in
  are outlined. It reports what is in the file and judges nothing. Below it, the **measured AFR** table (see
  Wideband lambda).
- **KWP2000:** the later Marelli ECUs (below).
- The **?** on every value and test says what it is, what to expect, where each figure comes from, and works the
  latest reading through from the ECU's reply.

## Actuator tests (early IAW and P8)

**The tests are experimental and switched off at first.** OpenIAW has not yet been tested on a real car. To use
them, press **I understand: switch tests on** on the Actions screen (or on the KWP2000 screen). The choice is kept
between runs, and **Switch tests off** turns them off again. Run them only on a bench ECU, or with the engine
stopped, nothing near the engine bay and a way to stop the test.

The red **Actions that change the car** button in the header opens the tests. A test starts only when:

- the ECU was identified from its own frame (never on a hand pick or Family only);
- the engine is stopped: five fresh readings of 0 rpm;
- the battery reads 11 V or more;
- the link has been clean (no timeout, no bad echo) for 3 s;
- after an injector test, you have confirmed the cylinders were cleared before any ignition test.

Each test shows the exact bytes and asks first. The ECU runs the output on its own timer and reports the end.
**Abort**, a timeout, a bad echo, Disconnect and closing the program all send `0xFF`. If the lead is pulled
mid-test, the stop cannot be sent: the screen says so and tells you to switch the ignition off. One test runs at a
time; a second press while one runs is ignored.

On the Evo 2 (P8), **Clear stored faults** is one of these tests (`0x86`). The earlier IAW has no clear command: it
forgets its faults at the next key-off.

## Two ECUs (Ferrari F40, 288 GTO)

Plug a second lead into the other ECU's socket and connect it under **A second ECU** on the Connect screen,
before the ignition goes on, as with the first. The second ECU is read only. The **Both ECUs** screen shows the
two side by side; say which bank the first lead is on and it runs the throttle sync, plenum and thermal checks
between the banks.

## KWP2000 ECUs (59M, 5AM, 5SM, MIU1, MIU G3)

On the **KWP2000** screen pick the family and the lead and press **Connect** with the ignition on (fast init; tick
the 5-baud wake-up if the ECU does not answer). It reads the identification, the values of that family's map and
the fault list. If the ECU stops answering (an ignition cycle, a loose plug) it wakes it again by itself. **Clear faults** asks first and sends `14 FF 00`; switch the ignition off and on afterwards.

**Actuator tests** (as IAWDiag drives them, `30 identifier 07` to start, `30 identifier 00` to stop): each needs
three fresh 0 rpm readings, runs for the time shown (1 s for an injector, 3-5 s for the rest), stops at once if
the engine turns or you press **Stop**, and needs the ECU to confirm the stop. If it does not, the screen tells you
to switch the ignition off. An injector test puts fuel in the cylinder: crank with the ignition off (fuel pump fuse
out) before starting the engine. After one, a coil test asks you to tick that the cylinders are cleared, until you
do, even after reconnecting. A test also stops if the engine speed cannot be read.

Reprogramming is not offered: the security key it needs is not known.

## Recording and replay

**Record** in the status bar writes the session to `Documents\OpenIAW recordings` as CSV (format v5; recordings from
earlier versions replay too). Tests and gaps are written as events. The Connect screen lists
the recordings; a replay drives every screen as if live, with pause, 0.25x-16x, and a timeline to click or drag,
marked at each event. Space pauses, Left and Right step (Shift for 10 s). Nothing is sent during a replay.

**Export .dif** beside a recording writes it as a DIF table: the time and every value, one row per reading. DIF
is the table format Innovate's LogWorks exports, and Excel and LibreOffice open it.

## Wideband lambda

A wideband controller on its own serial lead can be read beside the ECU (or alone). On the Connect screen, under
**Wideband lambda**, pick the controller and its lead and press **Start the wideband**:

| Controller | Speed | What OpenIAW reads |
| --- | --- | --- |
| Innovate LC-1, LC-2, LM-2, MTX-L (MTS serial out) | 19200 | lambda, and warm-up, free-air, calibration and error states |
| AEM UEGO gauge, X-Series | 9600 | the number the gauge shows: set it to AFR (petrol) or lambda |
| PLX SM-AFR (iMFD) | 19200 | the first wideband on the chain; PLX sends 3.3 V logic |
| Zeitronix Zt-2, Zt-3 | 9600 | the AFR byte; its scale (byte / 10) is not published by Zeitronix, so check it against the gauge |
| Simulated controller | | a mixture that wanders, to try it out |

The 14Point7 Spartan 3 sends its live reading on CAN, not on its serial lead, so it cannot be read this way.

The reading shows by the button, as **Wideband AFR** and **Wideband lambda** tiles on the Live values (with the
sensor's state while it warms up) and under the dashboard. AFR is shown for petrol, 14.7 x lambda, whatever the
controller's own display is set to. A recording started while the wideband runs has `wideband_afr` and
`wideband_lambda` columns, and its header names the controller. The wideband needs its own lead: it cannot share
the ECU's.

**Measured AFR by map cell** (EPROM screen) gathers wideband readings by engine speed and manifold pressure: while
the wideband and the ECU are both connected every reading goes into the cell the engine is in (outlined), and
**Add a recording or wideband log** adds an OpenIAW recording made with the wideband, or a CSV log from another
program with engine speed, pressure or boost, and AFR or lambda columns (Zeitronix's and Innovate's software, or a
spreadsheet). The pressure's unit is taken from its column name (mbar, kPa, bar, psi, mmHg, inHg); boost is taken
as above 1013 mbar. With an EPROM image open the cells are its injection map's own; with none, a plain grid. Each
cell shows the mean AFR, darker the richer; a cell with fewer than 5 readings is in brackets.

## Raw capture

Tick **Raw capture** on the Connect screen (or on the KWP2000 screen) and every byte sent and received on a real
lead is written, with its time, to a text file in `Documents\OpenIAW recordings` (`<date> <time> capture <IAW or
KWP2000> <port>.txt`). One file is made each time you connect. It is for ECUs OpenIAW cannot read yet, such as the
F40's, and for reporting trouble on the wire; [TESTING.md](TESTING.md) says how to send one. The tick is kept until
you untick it. A simulator is never captured.

Captures are listed with the recordings. **Read** opens one in its own window, byte by byte: what was sent and
received, with the lead's echo folded away, and what each exchange means (the ID frame and the ECU it names, each
read command and its value, test bytes, and for KWP2000 each frame's service, value or refusal). **Copy as text**
puts it all on the clipboard. **Open a recording or capture kept elsewhere** opens one sent to you.

## VIN decoder

**VIN decoder** on the Connect screen opens a window that decodes any 17-character VIN, with no car connected:
maker, model, check digit, model year where it is coded, and serial. The ECU does not send a VIN; the same
decoding shows under the car profile when a VIN is typed there.

## Simulators (no car needed)

Every screen can be tried without a car. Pick one in **Lead or simulator**:

- **The bench simulators** (Integrale 16v, 8v Kat, Evo 2): the factory tables turned into raw bytes. Picking one
  opens the **Simulator controls** window, which stays beside the main window on every screen: set the engine
  speed, throttle and temperatures, use the four presets, short a sensor or force a fault, or run the drive cycle.
  Values set before Connect apply from the moment it connects. Closed by mistake, it comes back with the
  **Simulator controls** button next to Connect.
- **Simulator: your EPROM image, on the emulator (ROM):** choose a chip image (.bin) and the ECU's own program runs
  on an MC6801U4 emulator, in real time: it sends its own ID frame at key-on, decides its own faults and answers
  the tester itself. The controls turn the ignition, set the engine speed and the sensor inputs (as the 0-255
  readings the ECU measures), and pull the lead for 5 s. It runs the 16v, 16v Mk2, Evo 1, 8v Kat and Evo 8v Kat
  images.
- On the KWP2000 screen, **Simulator: IAW 5AM-style ECU**. Untick **engine running** to try the tests.

Everything simulated is marked SIMULATED.

## Bench tools (`iaw-bench.exe`)

A command-line program beside `openiaw.exe`:

```
iaw-bench gate --port COM5 [--burst-capture pin8.csv]   the bench gate on a bench ECU, with a report
iaw-bench gate --port COM5 --car                         the same in the car, engine off, car-safe tests only
iaw-bench gate --rom i16VMK1.bin                         a rehearsal of the gate on the ROM emulator
iaw-bench rom-bridge --rom i16VMK1.bin --tcp 7000        an emulated ECU for any scan tool (socket://127.0.0.1:7000)
iaw-bench burst capture.csv                              decodes a logic-analyser capture of the pin 8 ID burst
iaw-bench capture "<date> capture IAW COM4.txt"           prints what each byte of an OpenIAW raw capture means
```

The gate runs every test, an abort, a read timeout and a pulled lead, asks what you saw, and writes Markdown and
JSON reports to `bench_reports`. Ctrl+C aborts a running test with `0xFF` and stops the gate.

## If something goes wrong

| What you see | What to check |
| --- | --- |
| No valid ID frame | Ignition off before Connect and on within 10 s; the lead in the diagnostic socket; the right COM port; 12 V on the lead's OBD pin 16 |
| Could not open COM*n*: access denied | Another program has the port: a terminal, another scan tool, a second OpenIAW, or the lead check still running |
| The lead stopped working | The USB lead was pulled or the adapter reset: plug it back in and press Connect. A recording is saved up to that point |
| Tests off: not positively identified | Turn the key off and on again so the ECU sends its frame. A hand pick is always read only |
| Test refused: timeout or bad echo | Check the lead and connector, wait 3 s, try again |
| Test refused: battery below 11 V | Charge the battery or fit a charger |
| Test refused: engine turning, or no fresh engine speed | Stop the engine; if it is stopped, the link is not answering reliably |
| Values show `--` | No fresh reply: check the lead; the session recovers by itself (after three good replies in a row) |
| Engine speed drops to `--` with the engine running | Set the lead's latency timer to 1 ms |
| KWP2000: no session with the ECU | Ignition on; try the 5-baud wake-up; the lead needs 12 V |
