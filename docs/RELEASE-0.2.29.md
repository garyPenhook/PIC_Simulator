# PicSim 0.2.29

PIC16/PIC18 and dsPIC33 firmware simulation with a graphical debugger, command-line
runner, programmable stimulus and editor debugging through the Debug Adapter Protocol.

## Changes

* **A program whose main loop never ends no longer stops with a false `Halt`** on PIC16 and PIC18
  parts. The compiler's label `__halt` then lies on the first instruction of the next function, and
  the simulator stopped when that function looped back to its own start, for example in
  `while (!flag) { }`. Now only a jump to itself at `__halt`, outside any other function, is the end
  of a program. This holds for `basil-sim`, the window and debugging in VS Code; dsPIC33 programs
  were not affected.
* The VS Code extension is unchanged (0.1.3).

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
* All 994 tests in 93 test binaries pass (optimised build with overflow checks and
  debug assertions on).

## Downloads and installation

`picsim-0.2.29-linux-x86_64.tar.gz` contains `pic-sim`, `basil-sim`,
`basil-sim-dap`, device descriptions, documentation and a blink example.
Extract it and run the binaries in place; keep `devices/` beside them.
This binary bundle targets x86-64 Linux and was built on Kali Linux with its
system libraries; the GUI needs a working graphical desktop.

`PicSim_Manual.pdf` is also available separately. Install
`basil-picsim-debug-0.1.3.vsix` with VS Code's **Extensions: Install from VSIX**,
then set `basilSim.adapterPath` to `basil-sim-dap`. See `docs/DAP.md`.
`SHA256SUMS` covers these downloads.
