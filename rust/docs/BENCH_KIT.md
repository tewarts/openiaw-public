# Bench kit for the phase 2 bench gate

This is what you need to run the bench gate:

```
iaw-bench gate --port COM5 --burst-capture pin8.csv
```

The gate runs every early-IAW test on a spare ECU on the bench. It proves that abort, a read timeout and a pulled lead behave as they do on the simulator. It also checks the key-on ID burst on pin 8 from a logic-analyser capture. Rehearse it first on the ROM simulator with `iaw-bench gate --rom i16VMK1.bin`. The procedure is the same, with no hardware.

No bench ECU? Add `--car` to run the gate on an ECU left in the car, with the engine off. It needs only the KKL lead, but it runs only the car-safe tests (fuel pump, idle valve, overboost valve), never the injectors or ignition. See "Bench testing" in the [user guide](USER_GUIDE.md).

Pin numbers come from two sources:
- **IAW workshop manual:** the Weber-Marelli IAW *manuale di officina*, section "prima, seconda, terza versione con distributore", pp. 1–12.
- **Prograle pinout workbook v1.2:** this covers the tester line.

Both are also in the Workshop screen's pinout (`crates/openiaw/data/reference.json`).

## Shopping list

| Item | What for | Notes |
| --- | --- | --- |
| Bench ECU, early IAW | Everything | Best is a Delta Integrale 16v WH4W.08 90K-9B, ID `55 B3 80 AD 08 3D`, because its ROM is the one the simulator runs. A 90M-9C, Evo 1 or 8v Kat also works. Use a spare, not the car's ECU. |
| 35-pin ECU connector, or a cut harness end | Wiring the ECU | Label every wire with its pin number. |
| FTDI FT232R KKL lead (VAG-COM 409.1 type) | The K-line | FTDI gives exact 7812.5 and 5000 baud. The tool detects the lead's echo by itself. |
| Fiat 3-pin to OBD adaptor | Lead to the ECU's tester line | Wiring is below. |
| 12 V bench supply, current limited (about 2–3 A) | ECU and LED loads | Set it to 12.5–13.8 V. Tests are refused below 11 V as the ECU reads it. |
| Switch in the +12 V feed | The "ignition key" | Off, connect, on: that is the guided connect. |
| Resistance decade box (or fixed resistors) | Coolant and air NTC inputs | 2200 Ω is 20 °C, 750 Ω is 50 °C, 200 Ω is 90 °C. |
| 3 or 4 linear 5 kΩ potentiometers | MAP, throttle, second MAP (16v), CO trimmer | Wipers to the sensor pins. |
| LEDs with 1 kΩ resistors, about 6 | Seeing the outputs work | The manual's own check method. |
| Logic analyser (any PulseView / sigrok or Saleae one) with a divider, e.g. 10 kΩ / 4.7 kΩ | Pin 8 burst | Pin 8 idles at 12 V. Keep the analyser input under its limit. |
| Multimeter | Checking the wiring before power-up | |

## Wiring the bench ECU

**Power and grounds (manual pp. 2–3, 6):**

| ECU pin | Connect to |
| --- | --- |
| 20 | +12 V through the ignition switch. In the car this is the main relay feed: more than 11.8 V with the key on. |
| 1, 19 | Supply negative. These are the power grounds. |
| 24 | Supply negative. This is the ignition power module's screen ground. |
| 11 | Supply negative. This is the sensor ground, and the tester ground. |

The early IAW keeps no fault memory across key-off, so it has no permanent battery feed. Its faults clear when the switch goes off.

**Diagnostic line (Prograle):**

- The ECU's tester lines are pin 8 (signal to the tester) and pin 27. Tie them together for a single K-line, then take that line to the KKL's K (OBD pin 7).
- Take pin 11 to the KKL's ground (OBD pins 4 and 5).
- The ECU's transmit line is open collector and needs a pull-up of about 1 kΩ to 12 V. Most KKL leads have one on K. If the burst is not seen, add 1 kΩ from the K-line to +12 V.
- The 3-pin socket carries no +12 V, so feed the KKL's OBD pin 16 from the bench supply. Without that, the lead's K-line side is dead.

**Sensor inputs (manual pp. 5–9):**

| ECU pin | Input | Bench part | Set it to |
| --- | --- | --- | --- |
| 29 (to 11) | Coolant NTC | Decade box | 750 Ω, about 50 °C. 2200 Ω reads 20 °C. |
| 31 (to 11) | Air NTC | Decade box or a fixed 2.2 kΩ | About 20 °C |
| 15 | MAP sensor | Pot from pin 30 (+5 V) to 11, wiper to 15 | About 2.0–2.4 V, the turbo key-on value |
| 17 | Throttle | Pot as above, wiper to 17 | About 0.3 V, throttle closed |
| 9 | Second MAP (16v and Evo 1) | Pot as above, wiper to 9 | Mid travel |
| 2 | CO trimmer (non-cat) | Pot, wiper to 2 | 0–5 V. The manual does not give the trimmer's feed pin; check it on your ECU before wiring. |
| 3/4, 5/23 | Speed and sync sensors | Leave open | Open means the ECU sees a stopped engine, which every test needs. |

The ROM sets a sensor fault outside these raw limits: coolant and air below 30 or above 215; MAP at 1 or less, or 253 or more; throttle at 2 or less, or 253 or more. Keep the pots away from the ends, or the gate reports faults set after a test.

**Outputs as LEDs (manual pp. 3, 9; the pump and VAE feeds are from p. 3):**

Each LED goes in series with 1 kΩ, from +12 V (pin 20) to the output pin. The ECU switches the output to ground, so the LED lights while the output is on.

| ECU pin | Output | Test |
| --- | --- | --- |
| 28 | Fuel pump relay | 0x80 |
| 32, 33, 35, 18 | Injectors | 0x81 |
| 34 | VAE idle valve | 0x83 |
| 16 | Overboost valve | 0x84. The pin is from the Prograle and RP Lab sheets. That it switches to ground like the others is assumed, so check with the meter first. |

- **Ignition (0x82):** pin 25 is a low-level command to the ignition power module. Do not hang an LED on it. Either put the logic analyser on pin 25, or use a power module with the manual's LED from module pin 4 to pin 1. Never fit a coil without a spark gap.
- **Why LEDs are safe:** the early IAW has no output-circuit fault bits, so LEDs in place of the real loads set no faults.

## Before the first power-up

1. With the connector off, check each pin above against the ECU's own label or a wiring diagram for that ECU. The manual covers the IAW family, and some versions differ (the IAW 026's throttle signal is inverted, for example).
2. Set the supply current limit low (0.5 A) for the first switch-on. The ECU alone draws little.
3. Run the lead check in the launcher ("Verify K-Line Echo"). It sends only 0x00, never a test byte.

## Running the gate

Rehearse on the simulator, then run it on the bench:

```
iaw-bench gate --rom "<ROM folder>\i16VMK1.bin"
iaw-bench gate --port COM5 --burst-capture pin8.csv
```

The gate does the following:
- It asks you to switch the ignition off and then on, and identifies the ECU from its own ID frame.
- It runs every test through the test runner and asks what you saw.
- It aborts the fuel pump test after 1.5 s, and asks whether the relay dropped out at once.
- It asks you to pull the 3-pin plug twice: once between tests (the read timeout), and once mid-test, when it shows **PULL NOW**. Pull the 3-pin plug, not the USB lead.
- Ctrl+C aborts a running test with 0xFF and stops the gate: nothing after it runs, and the report says so.

**Capturing pin 8:**
1. Start the analyser at 1 MHz or more, triggered on the falling edge.
2. Switch the ignition on.
3. Export the capture as CSV (time and channel).
4. Pass it with `--burst-capture`.

You can check a capture on its own with `iaw-bench burst pin8.csv`. It should read 5000 baud (200 µs per bit) and the ECU's six-byte frame.

The report (Markdown and JSON) goes to `bench_reports/`. The gate is passed when every step passes and every output was seen working.
