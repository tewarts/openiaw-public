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
