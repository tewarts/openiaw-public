# Testing OpenIAW: what helps most, and how to report it

OpenIAW has not yet been run on a real car. Everything in it has been checked against the ECUs' own ROM code
and the factory tester's own conversion code (see [GROUND_TRUTH.md](GROUND_TRUTH.md)), but only on simulators.
Reports from real cars and bench ECUs are what will move it out of beta.

## Before you start

- **Read-only first.** Connecting, identification, live values and the fault memory send only read commands. They
  cannot change anything in the ECU. Start there.
- **The actuator tests are switched off** until you switch them on (Actions that change the car > *I understand:
  switch tests on*). A test runs a real part: the fuel pump, injectors, coil or a valve. Use them on a bench ECU, or
  on a car with the engine stopped, the fuel system closed, nothing near the engine bay and a way to stop the test.
  The injector test sprays fuel into the cylinders: clear them before any ignition test.
- **Clear faults** (on the Evo 2 and the KWP2000 ECUs) erases the ECU's fault memory. Write the faults down, or
  record them, first.
- OpenIAW never writes or flashes the EPROM.
- The lead and the connection are as in the [user guide](USER_GUIDE.md#what-you-need-for-a-car): an FTDI KKL lead
  with its latency timer at 1 ms, and 12 V on its pin 16.

## What is most useful

In order of value:

1. **A recording of a connection** on any car: key on, Connect, a minute of live values at idle, a few blips of
   the throttle, then the fault memory. Press **Record** before you start.
2. **Any Evo 2 (P8, IAW 04K)**. Its ID burst speed, several of its reads and its test sequence are the least
   confirmed facts. Say whether it identified, and at which speed (the Identification screen shows it).
3. **A comparison** of one or two values against something you trust: coolant temperature against the dash
   gauge, battery against a multimeter, throttle against the workshop manual's figures, MAP against atmospheric
   pressure with the engine off.
4. **The Ferrari F40.** Its ID frame is not known at all. Switch on **Raw capture** on the Connect screen, connect
   as usual (ignition off, Connect, ignition on), and attach the capture file even if it fails.
5. **The later Marelli ECUs** on the KWP2000 screen (Ducati, Aprilia, Moto Guzzi): identification and live values.
6. **A bench gate run** (`iaw-bench gate`, see [BENCH_KIT.md](BENCH_KIT.md)) on a bench ECU, if you have one.

Only after those: the actuator tests, one at a time, watching and listening to the part.

## Raw capture

**Raw capture** (a tick box on the Connect screen and on the KWP2000 screen) saves every byte sent and received on
the lead, with its time, to a text file in `Documents\OpenIAW recordings` named `... capture ....txt`. It is the most
useful thing to attach when an ECU does not identify, or when something looks wrong on the wire. It holds only the
bytes, the time and the port name: nothing about you or the car. The setting is kept until you untick it, and a
simulator is never captured. To see what is in one before you send it, press **Read** next to it in the recordings list.

## How to report

Open an issue with the **Test report** form on the repository's Issues page. It asks for:

- the OpenIAW version, the car, the ECU label and chip code (say if the chip is modified), the ID frame and the lead;
- what you tried and what happened, including anything that looked wrong and what you compared it with;
- the recording, and a raw capture if you made one, from `Documents\OpenIAW recordings`.

**Remove your VIN before you attach a recording.** A recording is a CSV file whose header lines near the top
carry the car profile you entered (`car.vin`, `car.engine`, the notes and so on). Open it in a text editor and blank
the `car.vin` line, and anything in the notes you would rather not share.

If anything went wrong in a way that could harm a car or a person (a part that kept running, a test that did not
stop), say so first, in detail. That is the most important report there is.
