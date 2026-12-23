# PicSim 0.2.25

PIC16/PIC18 and dsPIC33 firmware simulation with a graphical debugger, command-line
runner, programmable stimulus and editor debugging through the Debug Adapter Protocol.

## Changes

* **Breakpoints with conditions in VS Code** (PIC18, PIC16 and dsPIC33): source,
  instruction and data breakpoints take a condition and a hit count, and source and
  instruction breakpoints can print a log message instead of stopping. Expressions
  take the operators of C and the words of BASIC; a name that does not exist is
  reported when the breakpoint is set. See `docs/DAP.md`.
* **Structures, unions and arrays open** in Variables and Watch, and their members and
  elements can be set and watched. Watch and hover evaluate expressions.
* **`[[i2c]]` and `[[spi]]` devices on PIC16**: a stimulus file can attach them to the
  MSSP, as on the PIC18.
* **The full `basil-sim` report on PIC16**: the `spi`, `i2c`, `pins`, `led` and `oled`
  lines, as on the PIC18.
* **Debug information**: arrays of several dimensions, members of unnamed structures and
  unions, negative enumerators, `signed char` as a number, plain `char` signed where the
  compiler says so, and locals declared in several blocks.
* A breakpoint works in a program whose source is not at the path it was built from.
  A breakpoint after `SLEEP` counts once for each Sleep on a PIC18 too.
* The VS Code extension is unchanged (0.1.2); the new functions are in `basil-sim-dap`.
  Manual updated and rebuilt.

## Limits

* On a PIC16 the MSSP works with whole bytes: its clock and data lines are not in the
  `pins` line, and an SPI host receives only what a `[[spi]]` section gives it.
* `--config` is not supported on PIC16 and dsPIC33 parts, and `--bp` lines have no timer
  values on a PIC16.
* Expressions in the debug adapter do not follow pointers (`*p`), assign or call.
  Memory editing and disassembly requests are not supported.
* Oscillator trim, the fail-safe clock monitor, brown-out and analog behaviour beyond
  the comparators' `[[analog]]` pin voltages are not modelled. Code protection only
  restricts external programmers and has no simulated effect.
* All 872 tests in 88 test binaries pass (optimised build with overflow checks and
  debug assertions on).

## Downloads and installation

`picsim-0.2.25-linux-x86_64.tar.gz` contains `pic-sim`, `basil-sim`,
`basil-sim-dap`, device descriptions, documentation and a blink example.
Extract it and run the binaries in place; keep `devices/` beside them.
This binary bundle targets x86-64 Linux and was built on Kali Linux with its
system libraries; the GUI needs a working graphical desktop.

`PicSim_Manual.pdf` is also available separately. Install
`basil-picsim-debug-0.1.2.vsix` with VS Code's **Extensions: Install from VSIX**,
then set `basilSim.adapterPath` to `basil-sim-dap`. See `docs/DAP.md`.
`SHA256SUMS` covers these downloads.
