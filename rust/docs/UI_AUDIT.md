# Second pass (2026-12-19, the unreleased version after 0.1.4)

The click-through now has 94 steps. The 17 new ones cover what came after 0.1.4: F-keys pressed with a dialog open,
the wideband started twice, stopped with nothing running, started with no controller or port picked, stopped and
started again quickly, and left running through a Connect and a Disconnect; the measured AFR table cleared twice;
the dashboard window opened twice and closed. New tests (`iaw-core/tests/garbage_input.rs`) feed random and hostile
input to every reader of outside data: the four wideband decoders (thousands of random chunks, all-0xFF, all-0x00,
headers with no end, a line with no end), wideband CSV logs, raw captures, recordings, VINs and the registry text
the lead check reads. Each must answer or refuse, never crash.

What it found, all fixed:

| # | What happened | Fix |
|---|---|---|
| 1 | A letter outside English (an e-acute) typed into the VIN decoder crashed the program | The decoder says the letter never appears in a VIN and stops there |
| 2 | A simulated wideband left running kept going when a real car was connected: made-up AFR would show and be recorded beside the car's readings | Connecting a real car stops the simulated wideband and says so; the simulated controller cannot be started while a real car is connected |
| 3 | Connect on the port the wideband was reading failed with "Access denied" and no reason | "COMn is the wideband's lead: stop the wideband, or pick the ECU's own lead" |
| 4 | F1-F9 changed screens behind an open dialog (help, polling, a test's confirmation) | The keys do nothing while a dialog is open |
| 5 | A wideband log with a "Target AFR" column before the measured one was read from the target; a "Fuel pressure" column could be taken as the manifold pressure | Targets, corrections and trims are never the measured mixture; a plain "pressure" column is used only when there is no MAP or boost column, and never fuel or oil pressure |
| 6 | Stopping the wideband and starting it again at once could fail with "port in use" while the old reader let go | The new reader tries for a second |
| 7 | Start with a controller but no port picked opened the first port in the list | "Pick the wideband's serial port first" |
| 8 | A controller choice out of range was taken as the simulated controller | "Pick the wideband controller first" |
| 9 | During a replay, a wideband tile with no reading showed the live wideband's state (warming up, no bytes), which says nothing about the recording | "no fresh reading from the wideband" |

Noted, not changed:

- A wideband started in the middle of a recording is not added to that recording: a recording's columns are fixed
  when it starts. Start the wideband first, then Record.

# UI audit: a hostile click-through (2026-12-18, after 0.1.3)

`openiaw --snapshot <folder> <sim> audit` drives the real program through 77 steps on the simulators and saves a
screenshot and the program's state after each one (`audit.log`). It presses buttons in the wrong order, twice, with
out-of-range values, and in the middle of other actions: tests with the engine running or during a replay,
Disconnect in the middle of a test or a recording, a second ECU and a KWP2000 ECU at the same time as the first,
every screen before connecting, and a small window. Run it with `MARELLI_CONFIG_DIR` and `OPENIAW_RECORDINGS` set to
a scratch folder, so your own settings and recordings are left alone.

The program never crashed. What it found, all fixed:

| # | What happened | Fix |
|---|---|---|
| 1 | A test confirmed twice, or while another ran, was queued and started by itself when the first ended | The worker drops any test confirmed while one is queued or running; the screen refuses one while a test runs |
| 2 | Disconnect during a test left "Running: 6 of 30 s" on screen for good | A closed connection's last test result is still shown |
| 3 | The same, after a queued test: "Switch the ignition off now" next to "stopped before anything was sent" | The ignition warning needs something to have been sent (new `sent` flag on the result) |
| 4 | KWP2000: a test number out of range started test 0, or showed a test running that did not exist; a second test could start over the first | Only a test the screen offers, and one at a time |
| 5 | Run buttons stayed clickable while the checks beside them refused the test (engine turning) | Run is offered only while every check passes; the checks are still repeated at the start |
| 6 | Replay: the tests said "not positively identified (Identified)" and "this family's test sequence is not built yet" | "A replay: nothing is sent to any ECU, so the tests stay off" |
| 7 | Disconnect while recording left "Recording ..." in the status bar | "Saved ..., N rows" |
| 8 | The recordings list showed a just-saved file as 0 kB | The list is refreshed once the file is closed |
| 9 | "1 rows" | "1 row" |
| 10 | Test results read "not sent. engine turning ..." | The detail starts with a capital |
| 11 | Both ECUs: "First lead: OpenIAW" with nothing connected, and an empty second name | "not connected" |
| 12 | A pin search with no match showed an empty table | "No pin matches ..." |

Noted, not changed:

- An actuator test keeps running if the engine starts during it. During a test the line carries only the test
  bytes, so OpenIAW cannot read the engine speed without disturbing the test. The ECU's own behaviour on a real car
  is not known; the checks before the test, Abort, and Disconnect are the protections.
- A second ECU can be connected without a first one. That is harmless (read only) and is left as it is.
- The program's screens follow the window down to about 900 x 620 without anything cut off.
