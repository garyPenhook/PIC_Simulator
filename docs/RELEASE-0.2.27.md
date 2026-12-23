# PicSim 0.2.27

PIC16/PIC18 and dsPIC33 firmware simulation with a graphical debugger, command-line
runner, programmable stimulus and editor debugging through the Debug Adapter Protocol.

## Changes

* **Registers in VS Code.** The Variables view has a new **Registers** list: the special
  function registers by peripheral, each with its value and bit fields. Registers and
  fields can be changed while the program is stopped, added to Watch and used in data
  breakpoints. It works for PIC16, PIC18 and dsPIC33 programs, also without source.
* **16-bit registers by one name**: `TMR1`, `ADRES` and the like work in Watch, breakpoint
  conditions and log messages of the debug adapter. A timer shows the count it is at.
* **I2C host of the PIC18-Q41**: the address buffers (`ABD` = 0, the address in `I2CxADB1`
  and `S` to start) and the automatic byte count (`ACNT`) are modelled. A transfer with a
  count of 0 ends after its address, for reads too.
* **Changed for Q41 programs with `ABD` = 0**, the value after a Reset: a write of the
  address to `I2CxTXB` no longer starts a transfer. The data sheet has it do so only with
  `ABD` = 1. A note says what to change.
* New notes for a Q41 host program that sets `S` where it is ignored, writes the next
  address too early or selects the bus time-out.
* The VS Code extension is unchanged (0.1.2). Manual updated and rebuilt.

## Limits

* `[[spi_host]]` and, on the Q41 and PIC16 parts, `[[i2c_host]]` work with whole bytes: the
  clock and data inputs are not taken from the pins. The SPI and I2C client modes and
  the I2C host of the Q41 follow the data sheets and were not compared with MDB or a real part.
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
* All 963 tests in 92 test binaries pass (optimised build with overflow checks and
  debug assertions on).

## Downloads and installation

`picsim-0.2.27-linux-x86_64.tar.gz` contains `pic-sim`, `basil-sim`,
`basil-sim-dap`, device descriptions, documentation and a blink example.
Extract it and run the binaries in place; keep `devices/` beside them.
This binary bundle targets x86-64 Linux and was built on Kali Linux with its
system libraries; the GUI needs a working graphical desktop.

`PicSim_Manual.pdf` is also available separately. Install
`basil-picsim-debug-0.1.2.vsix` with VS Code's **Extensions: Install from VSIX**,
then set `basilSim.adapterPath` to `basil-sim-dap`. See `docs/DAP.md`.
`SHA256SUMS` covers these downloads.
