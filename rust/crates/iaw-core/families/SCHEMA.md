# Family definition files

One JSON file per ECU family holds every fact the tool uses about that family. `iaw-core/src/families.rs` builds them into the program and validates them at start-up and refuses a file that could make the tool send a wrong byte.

## Rules

- **Every entry has `source` and `confidence`.** Confidence is one of `rom` (ECU ROM disassembly), `factory` (Fiat/Lancia Tester code, usually via the golden vectors), `independent` (IAWDiag, Prograle, RP Lab), `derived` (the Startrek → LanciaTrek → IAW Scan 2 lineage, counted as one source) or `unverified`.
- **Formulas are named types**, never expressions: `linear`, `reciprocal`, `piecewise`, `table`, `raw`, `bit` (see `iaw-core/src/formulas.rs`).
- **Read commands are 0x01–0x7F.** A variant may not reach a read past its `max_read_cmd`: the ROMs answer such commands with code bytes. Reads that only some ECUs have carry `requires` (features), and variants list their `features`.
- **Test bytes have bit 7 set**, are unique within the family, and are listed explicitly. `unlock` is `null` or `0xAA`. Nothing is computed or shared between families.
- **Every variant's `frame` passes the ID-frame check** and carries the family's `family_code`. No frame may appear in two families. An unknown code inside a known family gets reads only; an unknown family gets nothing.
- `golden` names a fixture channel in `iaw-core/tests/golden/` that the formula must reproduce; `iaw-core/tests/families.rs` enforces it.
- Bump `version` whenever a fact changes, so old logs can be re-read with the right definitions.

## Top-level keys

| Key | Holds |
| --- | --- |
| `schema`, `family`, `label`, `protocol`, `version` | Identity of the file |
| `family_code`, `max_read_cmd` | ID bytes 2–3 and the default read-table end |
| `id` | ID-burst baud and framing, or the query registers where the family has them |
| `link` | Runtime baud, fallback, reply timeout, retries, gap, wake-up |
| `reads` | name → `cmd`, `bits`, `unit`, `formula`, optional `requires`, `role` (`fault`, `status`), `plausible_raw`, `golden`, `note` |
| `faults` | `confirm_reads`, `views` (active / confirmed / stored registers), `counters`, `clear`, `reason_polarity`, named `layouts` with `bits` and `status_bits`. A bit's `reason` is `reg` and `bit`, with optional `words` (`"1"` / `"0"`) when its cause is not the sensor stuck-low / stuck-high polarity (P8 mixture: lean / rich) |
| `tests` | `unlock`, `ack`, `done`, `abort`, and `items` (`id`, `byte`, `label`, `duration_s`, `help`, `warning`, `kind`, `enabled`) |
| `variants` | `frame`, `label`, `max_read_cmd`, `features`, and for ROM-checked ones `rom` and `rom_read_table` |

`tables.json` holds lookup tables shared by several families (256 values each, with a source).
