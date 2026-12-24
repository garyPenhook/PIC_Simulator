# PicSim 0.2.28

PIC16/PIC18 and dsPIC33 firmware simulation with a graphical debugger, command-line
runner, programmable stimulus and editor debugging through the Debug Adapter Protocol.

## Changes

* **Restart in VS Code runs the new program.** Restart ends the session, builds the program
  when there is a `preLaunchTask`, and launches it again. Before, it only reset the program
  that was loaded.
* **The simulator's notes in the Debug Console**: `note: …` when the program uses something
  that is not modelled or that does not work on the part, and at each stop the registers
  without a model that it has used. Each is printed once in a session.
* **Breakpoints in `.bas` files** can be clicked without another extension or setting.
  This needs the new version 0.1.3 of the VS Code extension.
* **Clear messages for a launch that cannot work**: a misspelled part, a missing `devices/`
  folder and a missing or wrong stimulus file are named. `device` may be written in small letters.
* **Data breakpoints last**: one on a global variable or a register stays for the next
  session and finds the variable again after another build.
* **Stop** in VS Code no longer waits two seconds.
* For other editors: the debug adapter no longer supports the `restart` request. An editor
  restarts by launching again, as the protocol describes.
* **I2C of the PIC18-Q41: clearing `RSEN` at the pause for a Restart sends a Stop**, as measured
  on a PIC18F16Q41. A driver that cleared `RSEN` first and wrote the address for the read after it
  worked in the simulator and failed on the board; now it fails in both, with a note that says
  why. Write the address first. An address written while a Stop goes out starts the next transfer
  or is lost, depending on the moment, as measured. `STAT0bits.D` follows the bytes of the host.
* **I2C of the PIC18-Q41: the pins count.** `I2C1SCLPPS`, `I2C1SDAPPS`, `RxyPPS`, `ANSELx` and the pad
  registers (`RB4I2C`, `RB6I2C`, `RC0I2C`, `RC1I2C`) are modelled. With a wrong pin no device answers or no Start goes
  out, and a note names the register. **Programs that never selected the pins worked before and do
  not any more.** The bus free time follows `BFRET`.
* The manual has a chapter on debugging in VS Code, and its example programs are in C.

## Limits

* `[[spi_host]]` and, on the Q41 and PIC16 parts, `[[i2c_host]]` work with whole bytes: the
  clock and data inputs are not taken from the pins. The SPI and I2C client modes and
  the I2C host of the Q41 follow the data sheets and were not compared with MDB; the pause
  for a Restart of the Q41 host was measured on a real part. Try an I2C driver on the board:
  rise times, thresholds and slew rates are not simulated.
* Not modelled: the CCPs of the PIC16F18056 and 18076, half- and full-bridge PWM of the K22,
  and on the Q41 the SPI client mode, the I2C host with 10-bit addresses, the multi-host
  modes and the bus time-out.
* `--config` is not supported on PIC16 and dsPIC33 parts, and `--bp` lines have no timer
  values on a PIC16.
* Expressions in the debug adapter do not follow pointers (`*p`), assign or call.
  A memory view and disassembly requests are not supported.
* Oscillator trim, the fail-safe clock monitor, brown-out and analog behaviour beyond
  the comparators' `[[analog]]` pin voltages are not modelled. Code protection only
  restricts external programmers and has no simulated effect.
* All 988 tests in 92 test binaries pass (optimised build with overflow checks and
  debug assertions on).

## Downloads and installation

`picsim-0.2.28-linux-x86_64.tar.gz` contains `pic-sim`, `basil-sim`,
`basil-sim-dap`, device descriptions, documentation and a blink example.
Extract it and run the binaries in place; keep `devices/` beside them.
This binary bundle targets x86-64 Linux and was built on Kali Linux with its
system libraries; the GUI needs a working graphical desktop.

`PicSim_Manual.pdf` is also available separately. Install
`basil-picsim-debug-0.1.3.vsix` with VS Code's **Extensions: Install from VSIX**,
then set `basilSim.adapterPath` to `basil-sim-dap`. See `docs/DAP.md`.
`SHA256SUMS` covers these downloads.
