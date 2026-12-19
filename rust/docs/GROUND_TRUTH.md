# Ground truth: every formula and constant, and where it comes from

Checked 2026-12-17 against family files version 2026-12-17.3. Every fact OpenIAW uses is listed here with its
source, how it was checked, and its status. A fact counts as confirmed only when it was checked against primary
evidence outside this program: the ECU's own ROM code, the factory tester's (FLT) own code or text, or the workshop
manual. Agreement with OpenIAW's own tests or simulators does not count.

**Status words.** These match the `confidence` field in the family files.

| Status | Meaning | Shown on screen |
|---|---|---|
| `rom` | Read from the ECU's ROM code: the disassembly, or the ROM run in the emulator. | confirmed mark |
| `factory` | Read from the factory tester's cartridge code or text, or its conversion routines run in an emulator. | confirmed mark |
| `independent` | From one hobby tool that was built independently (IAWDiag, RP Lab, Prograle), not checked against ROM or factory code. | unconfirmed mark |
| `derived` | Worked out from the evidence but not shown directly by it. | unconfirmed mark |
| `unverified` | No direct evidence yet. | unconfirmed mark |
| design choice | A safety margin or display choice of this program. It is not a fact about the ECU. | n/a |

None of the facts below has been seen on a real car or a real ECU. That is the next step, and the bench gate
(`iaw-bench gate`, see BENCH_KIT.md) exists for it.

## How the checks were done

- **Factory conversions.** The FLT cartridges' own conversion routines were run in a 6303 emulator over every raw
  value: M6-B turbo (13 channels), M23-A turbo and NA (8 channels each). The results are the golden vectors in
  `crates/iaw-core/tests/golden/`, and every read that names one is tested against it. Each channel matched only
  through the item that is labelled correctly in the cartridge's live-data table (M6-B $8D78; M23-A $83A1 NA and
  $8642 turbo). The conversion pointer is at bytes 13-14 of each 26-byte item.
- **ECU ROM code.** The 16v disassembly (`16v_ROM_disassembly_ecu16.asm`) and the decoded ROM images, cross-checked
  byte for byte. The ROMs were also run in the emulator to capture the ID frames they send.
- **Factory text and tables.** The FLT cartridge disassemblies (M6-A, M1-C, M23-A, M6-B) and their screen scripts.
- **Workshop manual.** Weber-Marelli workshop manual (Italian), as text. Each figure in `reference.json` that cites
  it was found in the text.
- **KWP2000.** The IAWDiag V0.52 decompile, compared with the IAWDiag report's tables.

## Corrections made by this check

| What | Was | Now | Evidence |
|---|---|---|---|
| 16v 3-bar MAP switch point | above raw 211 | raw 211 and up | M6-A $8216: `CMPA #$D3; BCC` |
| CO trimmer, by default | raw − 170 on every early ECU | raw, as M6-B shows it | M6-B conversion (golden) |
| CO trimmer centre, HF 4WD | 170 | 128 | M1-C per-ECU table $C198, entry 6, used at $82F7 |
| CO trimmer centre, 90K-9B, 8JD-SJ, 0A0-F6 | 170 (two of them) | 170 (all three), each by its own entry | M6-A $C9B4 entries 7, 8; M1-C $C198 entry 17 |
| TRIMRAM (P8 0x19) | derived | factory: raw − 128 | M23-A conversion $8F5C, constant −128 at $8082 |
| P8 injector test help | "each injector clicks 5 times" | the factory's text: you should hear the injectors click | M23-A screen script |
| F40 bank pin 13 | stated as fact | unconfirmed | Only in the v4 pin table, with no source |
| F40 cross-bank limits | "RP Lab" / "v4.0" | rules of thumb; throttle check only warns | Not in RP Lab's published work or any factory source |

The CO trimmer is now shown from the ECU's own centre only on the four ECUs whose centre the factory tester holds.
On the others it shows the raw value, and with an unknown ECU it is not shown.

## Link and identification

| Fact | Value | Status | Evidence |
|---|---|---|---|
| Early IAW ID burst speed and framing | 5000 baud, 1 start, 8 data, 3 stop | rom | 16v $C1A3 bit-bangs it at 200 µs a bit; same routine in i8V $C119, i16VEVO $C1B7 |
| Early IAW link speed | 7812.5 baud | rom | TRCSR $0A after the burst; FLT uses the same speed |
| Early ID frames (5) | e.g. 55 B3 80 AD 08 3D | rom + factory | Sent by each ROM in the emulator; each is in an FLT cartridge's ECU table (M6-B, M19-A, M6-A $C982, M1-C $C12A) |
| ID frame check | odd parity on each byte, 7-bit sum of bytes 1-5 | rom | Frames the ROMs send pass it |
| Read commands are not echoed; tests are | `80`-`84` echoed, then `FF` when done; `FF` ends test mode | rom | 16v dispatcher $C30C-$C3F6, test table $C3F9, abort in $E36B |
| Read tables, per ROM | 16v Mk1/Mk2/Evo 24 entries; 8v Kat, Evo 8v Kat 20; 8v, HF 4WD 17 | rom | Each ROM's table, entry = command − 1 |
| Evo 2 read table | 0x40 entries at $FD90; 0x30-0x35 point at the ID frame, 0x36-0x3F at the part number | rom | Evo 2 ROM |
| Evo 2 link speed | 7812.5 baud | rom | ROM $90B9 writes BAUD $22 (8 MHz crystal); FLT M23-A uses the same speed |
| Evo 2 ID burst speed and framing | 5000 baud, 1 start, 8 data, 3 stop, not inverted | rom | Evo 2 ROMs Mk1 and Mk2, routine $95CD: 12 bits a byte at 400 E-cycles each (200 µs), bytes from $87F2, about 2 ms gaps; the same 2 MHz E clock gives the 7812.5 link |
| Evo 2 reply timeout, gap and retries | 1000 ms, 15 ms, 3 | independent | IAWDiag's P8 driver |
| ID burst length | about 18.4 ms | rom | Bit timing of the 16v routine |

## Live data

Every read, test and per-ECU override, with its formula, status and source, is in the appendix at the end. In short:

- **Early IAW:** 13 scalings are factory and golden-tested. They include rpm 30000000 / raw, MAP 6.4161 × raw + 45
  (the hobby tools' 45.63 is wrong), the 3-bar MAP 9.273 × raw + 31, and the throttle, temperature and battery
  scalings. The fault registers 0x0F, 0x10, 0x11 and 0x15 are confirmed in the ROM. The lambda page is factory:
  M6-A $80D1 reads 0x14 and treats bit 7 as closed loop, and $80FD reads 0x12 centred on 128.
- **P8 (Evo 2):** the M23-A pool at $8076-$8131 confirms advance raw × 10 / 4, turbo MAP 74890 / 10000 and 54, NA
  MAP 28758 / 10000 and 91, the throttle's two slopes split at 1700, and rpm 30000000. Still not confirmed:
  - lambda_factor and its closed-loop bit 6 (derived);
  - the self-adaptation reads 0x1B and 0x1C, and the fault counters (derived);
  - status bits 3, 6 and 7, and fault bits 10.4 and 10.5 (derived);
  - individual injector tests 0x8C-0x8F (derived: RP Lab's P8 test list and M23-A both show single-injector
    tests exist, but the bytes come from the IAW Scan 2 lineage only);
  - injection time ÷ 250 (the report only; the factory item is a special display that was not run).
- **The 8v and HF 4WD** use the M6 family's scalings, which were not checked against the M1-C cartridge. Their
  variant notes say so.

## Faults and tests

- **Early IAW fault bits and range checks.** These come from the 16v ROM at $EB5C:
  - throttle ≤ 2 or ≥ 253;
  - water and air temperature < 30 or > 215;
  - MAP ≤ 1 or ≥ 253;
  - 3-bar MAP 0 or ≥ 253.

  The plausibility flags in `sanity.rs` use exactly these.
- **P8 fault layout.** Matches the M23-A fault table ($89B). The M6-B turbo fault table ($CB8) confirms the early
  turbo bits, including cam and TDC.
- **Test bytes and durations.**
  - Early IAW: `80`-`84` from the ROM test table.
  - P8: the M23-A turbo test table ($DC3) gives `AA`, then 80/81/82/85/83/88/89/90/86/92/84/91/87. Its durations
    are pump 30 s, ignition 5 s each, VAE 5, consumption 10, rev counter 2, canister 7, clear 5 and overboost 5.
    The injector test uses a special routine.
- **P8 test sequence and the `AA` echo.** These have not been seen on a running ECU (not traced in the 68HC11 ROM).

## KWP2000 (59M, 5AM, 5SM, MIU)

- **Requests.** Every service 0x30 identifier OpenIAW sends is in the IAWDiag V0.52 decompile with the same stop
  byte: 02-0B, 0C, 0F, 11 and 79 use 00; 7E uses 04; 15, 20 and 28 use 07. The 0x21 read identifiers 0x30-0xB0
  are also in it.
- **Values and fault texts.** These match the IAWDiag report's tables.
- **Status: independent.** One tool, and no factory or ECU source. Which identifiers each family supports also
  rests on that report. A search for a second source found none: Beard's other readers are the same author, IAW
  Scan covers the older 8F/16F/18F, and the open KWP2000 libraries (for example aster94/Keyword-Protocol-2000)
  cover Japanese bikes only. Only a capture from a bike can confirm it.

## EPROM maps

| Map | Addresses | Status | Evidence |
|---|---|---|---|
| 16v injection | cells $3640, rpm $3600, MAP $3620 | rom | Code loads $F620/$F600 |
| 16v ignition | cells $3860, rpm **$3820**, MAP $3840 | rom | Code at $CF23 loads $F820 (the Prograle XDF's $382C is wrong) |
| 8v injection | cells $3A40, rpm **$3A00**, MAP $3A20 | rom | i8V code at $CD70-$CDA5 loads $FA20/$FA00 (XDF says $3A06) |
| 8v ignition | cells $3C20, rpm **$3BF0**, MAP $3C10 | rom | i8V code at $CDF8-$CE1B loads $FC10/$FBF0 (XDF says $3C00) |
| HF 4WD, Evo 8v Kat, 8v Kat Mk1, Evo 2 | not shown | rom | Their code loads other addresses (HF 4WD $FB00/$FB20), so no layout is claimed |
| Axis scalings | rpm = 1875000 / period; MAP ÷ 893 (16v), ÷ 1441 (8v); ignition ÷ 4 | independent | Prograle XDFs |
| 16v rev limits | $3A6A | independent | Prograle XDF |

## Wideband controllers

Read on their own lead (`iaw-core/src/wideband.rs`); not ECU facts. AFR on screen is 14.7 x lambda (petrol).

| Controller | Format | Status | Source |
|---|---|---|---|
| Innovate (LC-1, LC-2, LM-2, MTX-L) | 19200 8N1; 16-bit words high byte first. Header: bits 15, 13, 9, 7 set, bit 12 data, length in words in bits 8 and 6..0. Lambda channel: function word (bits 14, 9 set; function bits 12..10; AFR multiplier bits 8, 6..0), lambda word (bits 13..8, 6..0). Normal: lambda = (L + 500) / 1000; free air and warm-up: L / 10 % | independent | ohhorob/pyMTS (MTS/Header.py, word/HeaderWord.py, Packet.py), which cites Innovate's Seriallog-2 document; AFR = (L + 500) x AF / 10000 in its code |
| AEM UEGO gauge, X-Series | 9600 8N1; one ASCII reading per line, CR LF, in the gauge's display mode (AFR or lambda), e.g. `14.7` | maker | AEM 30-0300 instructions (serial output) |
| PLX SM-AFR (iMFD) | 19200 8N1, 3.3 V. Frame 0x80, then per sensor address high/low, instance, data high/low (6 bits each), then 0x40, every 100 ms. Wideband is address 0; lambda = (raw / 3.75 + 68) / 100 | maker | PLX application note PLXApp018 (2008), with its own byte examples as tests |
| Zeitronix Zt-2, Zt-3 | 9600 8N1; packets start 0, 1, 2; AFR in the next byte, AFR = byte / 10 | **scale not confirmed** | Arduino forum (2014) and a hobby logger for the header and the byte; the scale is not published by Zeitronix and is marked on screen |
| 14Point7 Spartan 3 | live reading on CAN only (lambda x 1000, 2 bytes); the serial lead takes commands | maker | Spartan 3 v2 user manual (2025): not read |

## Reference figures (pins, resistances, voltages)

- **From the workshop manual.** All of these were found in the manual's text: resistances, voltages, pins, and the
  throttle's 0.15 V ("0,150 volt"). The "3750 rpm" step is in M23-A.
- **From nothing traceable: removed.** 23 rows of `reference.json` came from the v4 program's table with no
  source: the whole IAW 06/08/16/18 pin table (a family OpenIAW does not read), five F40 rows and the Delta's pin
  13 row. No source in the research could confirm them (RP Lab's pin sheets are for its own converted ECUs), so
  they were taken out rather than shown.
- **Sensor signal volts** (`tiles.rs`, early IAW). Shown as converter reading × 5 / 256, and inverted for the 16v
  CO trimmer.
  - The inversion is from the ROM.
  - The 5 V reference and the ÷ 256 are an assumption (unverified). The figure is for guidance only.

## F40 (IAW 04F)

- **Read commands.** The F40 is assumed to answer the early IAW's read commands (v4.1 blueprint). No 04F ROM and
  no F40 ID frame have been examined, so this is unverified.
- **Bank pin.** Which loom pin sets the bank is unverified.
- **Cross-bank limits.** Throttle 0.15 V, plenum 45 mbar and thermal 10 °C are rules of thumb from the v4 program,
  and they only warn.
- **Tests.** RP Lab lists the F40's tests as injectors 1-4 per bank, ignition 1 and 2, the boost valve and an "aux
  device on pin 12". That differs from the early IAW's five tests, which is one more reason OpenIAW offers no F40
  tests.

## Design choices (not ECU facts)

| Choice | Value | Where |
|---|---|---|
| Test interlocks | engine stopped (5 reads at 0 rpm), battery ≥ 11 V, 3 s quiet before a test | test runner |
| Test stop | `FF` on abort, timeout, bad echo, disconnect and exit | test runner |
| KWP test run times | per test, as IAWDiag | kwp.rs |
| Plausibility, physical | battery 8-16 V; idle valve 20-90 % while running (≥ 400 rpm) | sanity.rs |
| Plausibility, P8 temperatures | raw 31-221: the factory temperature table's span, not an ECU check | sanity.rs |
| Cluster dial ranges and warnings | 11.8 V, 75 °C and similar | cluster |
| Trend spans | e.g. rpm 0-7000 | tiles.rs |
| Idle guide tolerance | 25 | guides |
| Simulator values | fixed raw values and noise | iaw-sim |
| Physics | 1 mmHg = 1.33322 mbar; 1013.25 mbar atmosphere | conversions |

## Readiness for a public beta

**Feature complete for reading, not proven on a car.** Every planned feature is built and passes its tests. These
features cover:

- identification;
- live data, tiles, the dashboard and the trend;
- faults and clearing;
- actuator tests with interlocks;
- recordings and replay;
- the EPROM viewer;
- the KWP2000 screen;
- F40 two-bank reading;
- the installer.

The gaps are in evidence, not in features:

1. **Never run against a real ECU.** Every check so far is against emulated ROMs, the factory tester's code and
   simulators. The serial timing, adapters and real sensor noise are untested.
2. **The actuator tests** are confirmed in the ROM for the early IAW, but have never driven a real injector or pump.
3. **P8 (Evo 2).** The test sequence and several reads are not yet confirmed (the ID burst speed now is).
4. **KWP2000** rests on one hobby tool.
5. **F40.** The frame and commands are unknown, so it is read-only and best treated as a preview.
6. **Actuator tests** are switched off until the user switches them on, with a warning, on both test screens.

**Recommendation.** Open a limited beta for reading data and for the simulators, with the README warning and the
actuator tests marked experimental. Before a wider release:

- run `iaw-bench gate` on one real early-IAW ECU on the bench;
- ask testers for recordings from each family, the Evo 2 first;
- confirm or correct the unconfirmed items above from those recordings.

---

## Appendix: every read and test in the family files

Generated from the family files; the files are the authority if this goes out of date.

### Early IAW (8v, 8v Kat, 16v, Evo 1; F40 assumed): `iaw_early_b380.json` version 2026-12-17.2

| Read | Cmd | Formula | Status | Source |
|---|---|---|---|---|
| rpm | 0x01+0x02 | 30000000 / raw | factory | FLT M6-B conversion routine (golden vectors) |
| injection_time | 0x03+0x04 | 0.004·raw + 0 | factory | FLT M6-B conversion routine (golden vectors) |
| advance | 0x05 | 0.25·raw + 0 | factory | FLT M6-B conversion routine (golden vectors) |
| map | 0x06 | 6.4161·raw + 45 | factory | FLT M6-B conversion routine (golden vectors); offset 45, not the hobby tools' 45.63 |
| air_temp | 0x07 | table temp_flt_m6b | factory | FLT M6-B conversion routine (golden vectors); fault thresholds from 16v ROM $EB5C |
| coolant_temp | 0x08 | table temp_flt_m6b | factory | FLT M6-B conversion routine (golden vectors); fault thresholds from 16v ROM $EB5C |
| throttle | 0x09 | piecewise | factory | FLT M6-B conversion routine (golden vectors); upper slope also in Prograle's ROM work |
| battery | 0x0A | 0.0625·raw + 0 | factory | FLT M6-B conversion routine (golden vectors) |
| co_trim | 0x0B | raw | factory | FLT M6-B conversion routine (golden vectors); centres: FLT M6-A per-ECU table $C9B4 + index (code $8AA0), FLT M1-C table $C198 + index (code $898D) |
| injection_phase | 0x0C | -22.5·raw + 720 | factory | FLT M6-B conversion routine (golden vectors); FLT M6-A page $83D7 run over every raw value agrees at each 90-degree step (golden m6a_display) |
| vae | 0x0D+0x0E | 0.008·raw + 0 | factory | FLT M6-B conversion routine (golden vectors) |
| fault_0f | 0x0F | raw | rom | 16v ROM table $ED65 (RAM $CE); FLT M6-A fault monitor |
| fault_10 | 0x10 | raw | rom | 16v ROM table $ED65 (RAM $CF); FLT M6-A fault monitor |
| fault_11 | 0x11 | raw | rom | 16v ROM table $ED65 (RAM $D8); FLT M6-A fault monitor |
| lambda_correction | 0x12 | 1·raw − 128 | factory | FLT M6-A lambda page |
| lambda_closed_loop | 0x14 | bit bit 7 | factory | FLT M6-A lambda page (0x14 bit 7) |
| raw_12 | 0x12 | raw | rom | 16v ROM table $ED65 |
| raw_13 | 0x13 | raw | rom | 16v ROM table $ED65 |
| raw_14 | 0x14 | raw | rom | 16v ROM table $ED65 |
| fault_15 | 0x15 | raw | rom | 16v ROM table $ED65 (RAM $1821); FLT M6-A config bit 0 |
| map_3bar | 0x16 | 9.273·raw + 31 | factory | FLT M6-B conversion routine (golden vectors) |
| overboost_command | 0x17+0x18 | 0.00300003·raw + 0 | factory | FLT M6-B conversion routine (golden vectors); the 16v ROM confirms 33,333 ticks = 100 % ($FC30) and holds 95 % (0x7BB3) at power-on and closed throttle ($C0B8, $CA27), seen on a real 16v at idle |

| Test | Byte | Status | Source |
|---|---|---|---|
| fuel_pump | 0x80 | rom | 16v ROM routine $EEA7; FLT M6-A and M6-B |
| injectors | 0x81 | rom | 16v ROM routine $EF0E; FLT M6-A and M6-B |
| ignition | 0x82 | rom | 16v ROM routine $EF61; FLT M6-A and M6-B |
| vae | 0x83 | rom | 16v ROM routine $EFC2; FLT M6-A and M6-B |
| overboost | 0x84 | rom | 16v ROM routine $F029; FLT M6-A and M6-B |

Override on 55 B3 80 AD 08 3D (Delta Integrale 16v, IAW 04W, WH4W.08 90K-9B): co_trim = 1·raw − 170, factory, FLT M6-A per-ECU table $C9B4 + index 7 (code $8AA0, shown as raw - centre)

Override on 55 B3 80 AE 08 3E (Delta Integrale 8v Kat, IAW 047, WH47.08 8JD-SJ): co_trim = 1·raw − 170, factory, FLT M6-A per-ECU table $C9B4 + index 8 (code $8AA0, shown as raw - centre)

Override on 55 B3 80 08 07 97 (Delta Integrale 8v, IAW 04E, WH4E.03 0A0-F6): co_trim = 1·raw − 170, factory, FLT M1-C per-ECU table $C198 + index 17 (code $898D, shown as raw - centre at $82F7)

Override on 55 B3 80 85 86 13 (Delta HF 4WD, IAW 04E/02, WH4E.03 085-F6): co_trim = 1·raw − 128, factory, FLT M1-C per-ECU table $C198 + index 6 (code $898D, shown as raw - centre at $82F7)

### P8 (Evo 2): `iaw_p8_cd85.json` version 2026-12-17.2

| Read | Cmd | Formula | Status | Source |
|---|---|---|---|---|
| rpm | 0x01+0x02 | 30000000 / raw | factory | FLT M23-A conversion routine (golden vectors) |
| injection_time | 0x03+0x04 | 0.004·raw + 0 | factory | FLT M23-A (report section 7); its routine uses a special display path, so it is not in the golden vectors |
| advance | 0x05 | 0.25·raw + 0 | factory | FLT M23-A (report section 7) |
| map | 0x06 | 7.489·raw + 54 | factory | FLT M23-A turbo table conversion routine (golden vectors) |
| air_temp | 0x07 | table temp_flt_m6b | factory | FLT M23-A conversion routine (golden vectors) |
| coolant_temp | 0x08 | table temp_flt_m6b | factory | FLT M23-A conversion routine (golden vectors) |
| throttle | 0x09 | piecewise | factory | FLT M23-A conversion routine (golden vectors) |
| battery | 0x0A | 0.0625·raw + 0 | factory | FLT M23-A conversion routine (golden vectors) |
| co_trim | 0x0B | raw | factory | FLT M19-A (P8 4T/4U/4S/4J, Dedra 471-474): command list 0B -> slot 14, item 'TRIMMER', raw shown unconverted; Evo 2 ROM read table $FD90 (RAM $00F0) |
| injection_phase | 0x0C | -22.5·raw + 720 | factory | FLT M23-A conversion routine (golden vectors); same scale as M6-B and M6-A on the early IAW |
| vae | 0x0D | 0.392156862745·raw + 0 | factory | FLT M23-A conversion routine (golden vectors); Evo 2 ROM read table |
| fault_0f | 0x0F | raw | rom | Evo 2 ROM read table (RAM $0080); FLT M23-A |
| fault_10 | 0x10 | raw | rom | Evo 2 ROM read table (RAM $0081); FLT M23-A |
| fault_11 | 0x11 | raw | rom | Evo 2 ROM read table (RAM $0082); FLT M23-A |
| lambda_factor | 0x12+0x13 | 0.000125·raw + 0 | derived | IAW Scan 2 and LanciaTrek (one lineage) |
| lambda_closed_loop | 0x14 | bit bit 6 | derived | IAW Scan 2 (FLGSMA bit 6) |
| status_15 | 0x15 | raw | factory | FLT M23-A (bits 1, 2, 4, 5); IAW Scan 2 (bits 3, 6, 7) |
| fault_16 | 0x16 | raw | rom | Evo 2 ROM read table (RAM $0087); FLT M23-A command list |
| fault_17 | 0x17 | raw | rom | Evo 2 ROM read table (RAM $0088); FLT M23-A command list |
| fault_18 | 0x18 | raw | rom | Evo 2 ROM read table (RAM $0089); FLT M23-A command list |
| trimram | 0x19 | 1·raw − 128 | factory | FLT M23-A item 'TRIMRAM' (slot 19), conversion $8F5C: raw + (-128) from the constant pool at $8082; IAW Scan 2 agrees |
| self_adaptation_1b | 0x1B | raw | derived | IAW Scan 2 (FABEPAT); Evo 2 ROM table |
| self_adaptation_1c | 0x1C | raw | derived | IAW Scan 2 (FABEEAT); Evo 2 ROM table |
| fault_1d | 0x1D | raw | rom | Evo 2 ROM read table (EEPROM $B620); FLT M23-A command list |
| fault_1e | 0x1E | raw | rom | Evo 2 ROM read table (EEPROM $B621); FLT M23-A command list |
| fault_1f | 0x1F | raw | rom | Evo 2 ROM read table (EEPROM $B622); FLT M23-A command list |
| fault_counters | 0x20 | raw | derived | Evo 2 ROM read table; LanciaTrek and Startrek label lists |

| Test | Byte | Status | Source |
|---|---|---|---|
| fuel_pump | 0x80 | factory | FLT M23-A |
| injectors | 0x81 | factory | FLT M23-A |
| injector_1 | 0x8C | derived | IAW Scan 2 and Startrek (one lineage); M23-A offers individual injectors |
| injector_2 | 0x8D | derived | IAW Scan 2 and Startrek (one lineage) |
| injector_3 | 0x8E | derived | IAW Scan 2 and Startrek (one lineage) |
| injector_4 | 0x8F | derived | IAW Scan 2 and Startrek (one lineage) |
| ignition_1 | 0x82 | factory | FLT M23-A |
| ignition_2 | 0x85 | factory | FLT M23-A (turbo table only) |
| vae | 0x83 | factory | FLT M23-A |
| overboost | 0x84 | factory | FLT M23-A (turbo table only) |
| consumption_meter | 0x88 | factory | FLT M23-A |
| rev_counter | 0x89 | factory | FLT M23-A |
| canister | 0x90 | factory | FLT M23-A |
| clear_faults | 0x86 | factory | FLT M23-A ('ERRORS CANCELLATION') |
| self_adaptation_state | 0x91 | factory | FLT M23-A |
| rapid_self_adaptation | 0x92 | factory | FLT M23-A |
| co_adjustment | 0x87 | factory | FLT M23-A |
