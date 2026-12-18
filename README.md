# OpenIAW

OpenIAW is a diagnostic tool for the Weber-Marelli IAW ECUs of the Lancia Delta Integrale (early IAW: 8v, 8v Kat, 16v,
Evo 1; P8: Evo 2), the Ferrari F40's two IAW 04F ECUs, and on its KWP2000 screen the later Marelli ECUs (IAW 59M,
5AM, 5SM, MIU1, MIU G3). It identifies the ECU from its own ID frame, scales values with the factory tester's
formulas from per-family definition files, and runs actuator tests only through an interlocked test runner.

> **Not yet tested on a real car or a real ECU.** So far OpenIAW has only been checked against simulators: the
> ECUs' own ROM images running in an emulator, and the factory tester's own conversion code. Treat every reading
> as unconfirmed until you have compared it with a tool you trust. Each formula and constant is traced to its
> source in [rust/docs/GROUND_TRUTH.md](rust/docs/GROUND_TRUTH.md), and anything not yet confirmed is marked there
> and on screen.
>
> **The actuator tests are experimental.** They run real parts of the engine: the fuel pump, injectors, ignition
> and valves. Run them only on a bench ECU, or on a car with the engine stopped, nothing near the engine bay, and
> a way to stop the test. You use them at your own risk. The KWP2000 screen and the F40 support are the least
> tested parts. OpenIAW does not write or flash ECUs.

The program is written in Rust, in [rust/](rust/). Build and run it as [rust/README.md](rust/README.md) says, or
install a release from the repository's Releases page.

- **Using it:** [rust/docs/USER_GUIDE.md](rust/docs/USER_GUIDE.md) (connecting, the simulators, tests and how they
  are kept safe, recordings, the EPROM tools)
- **Testing it on a car, and reporting what you find:** [rust/docs/TESTING.md](rust/docs/TESTING.md)
- **Bench testing:** [rust/docs/BENCH_KIT.md](rust/docs/BENCH_KIT.md)
- **What changed:** [CHANGELOG.md](CHANGELOG.md), including the family definition file versions
- **The ECU facts:** [rust/crates/iaw-core/families/](rust/crates/iaw-core/families/), described in its SCHEMA.md

The earlier Python version (v5) was removed in 0.1.1. Its
settings folder (`~/.marelli_iaw`) and v5 log format are still used, so its car profile and recordings carry over.

The look comes from the workshop design kit in `design/`: colours, sizes, the IBM Plex fonts (SIL Open Font
License) and a few symbols. Where `design/` is a git submodule, run `git submodule update --init` after cloning.

OpenIAW is free software under the GNU General Public License, version 3 or (at your option) any later version;
see [LICENSE](LICENSE). It comes with no warranty.
