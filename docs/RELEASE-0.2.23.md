# PicSim 0.2.23

PIC16/PIC18 and dsPIC33 firmware simulation with a graphical debugger, command-line
runner, programmable stimulus and editor debugging through the Debug Adapter Protocol.

## Changes

* **PIC16F153xx comparators C1 and C2** on all 26 parts: `CMxCON0/1`, `CMxNCH`,
  `CMxPCH`, `CMOUT`, POL, INTP/INTN edge flags, FVR_Buffer2 input, output on a pin
  through `RxyPPS` (C1OUT 13h, C2OUT 14h), wake from Sleep and the `CMPxMD` power-disable
  bit. Both pin layouts of the family are mapped (15313 to 15345 and 15354 and larger),
  and `[[analog]]` stimulus entries are accepted on these parts.
* The comparator model has no offset, hysteresis or response time, SYNC adds a note
  and the DAC input reads 0 V with a note, as on the PIC16F131xx/132xx/171xx.
* The VS Code extension is unchanged (0.1.2). Manual updated and rebuilt.

## Limits

* Oscillator trim, the fail-safe clock monitor, brown-out and analog behaviour beyond
  the comparators' `[[analog]]` pin voltages are not modelled. Code protection only
  restricts external programmers and has no simulated effect.
* The comparator behaviour follows the data sheets (DS40001897C, DS40001889E,
  DS40001865F, DS40001853E, DS40001866E); it was not compared with MDB or silicon.
* `cargo test --workspace --release` passes: 85 test binaries, 785 tests, none failed.

## Downloads and installation

`picsim-0.2.23-linux-x86_64.tar.gz` contains `pic-sim`, `basil-sim`,
`basil-sim-dap`, device descriptions, documentation and a blink example.
Extract it and run the binaries in place; keep `devices/` beside them.
This binary bundle targets x86-64 Linux and was built on Kali Linux with its
system libraries; the GUI needs a working graphical desktop.

`PicSim_Manual.pdf` is also available separately. Install
`basil-picsim-debug-0.1.2.vsix` with VS Code's **Extensions: Install from VSIX**,
then set `basilSim.adapterPath` to `basil-sim-dap`. See `docs/DAP.md`.
`SHA256SUMS` covers these downloads.
