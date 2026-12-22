# PicSim 0.2.24

PIC16/PIC18 and dsPIC33 firmware simulation with a graphical debugger, command-line
runner, programmable stimulus and editor debugging through the Debug Adapter Protocol.

## Changes

* **CWG on PIC16**: CWG1 on the PIC16F153xx, 171xx, 180x6 and 183xx, and CWG2 on the
  183xx from the 18324 up. All six modes, dead band, polarity, steering, auto-shutdown
  and restart, `CWGxIF`, outputs on pins through `RxyPPS`, operation in Sleep.
* **CLC on PIC16**: CLC1 to CLC4 (CLC1 and CLC2 on the 18313 and 18323) on the
  PIC16F131xx, 132xx, 153xx, 171xx, 180x6 and 183xx, with all eight logic modes. The CWG
  takes CLC outputs, and the CLC takes CWG1A and CWG1B, except on the 183xx.
* **PORTC corrected** on the PIC16F180x6 and the PIC16F153xx (all but the 8-pin 15313):
  it always read 0 on the 14-pin parts, and only RC6 and RC7 worked on the larger ones.
  Some pins of the 15344, 15345 and 16LF15323 were outputs after Reset; all are inputs now.
* **CWG fixes, also on PIC18**: a register write no longer turns a full bridge before the
  next rising edge of the input; the first turn-on after a shutdown keeps its dead band;
  a switch to synchronous steering keeps the steered outputs; push-pull starts on CWGxA
  after EN and after a shutdown.
* The PIC16 core runs about 1.5 to 1.9 times as fast as in 0.2.23, measured on six
  programs that use neither the CLC nor the CWG.
* A run that sleeps now stops at its cycle limit. `pic-sim` lists the LF parts and keeps
  the loaded program after a failed Load.
* The VS Code extension is unchanged (0.1.2). Manual updated and rebuilt.

## Limits

* The PIC16 CWG reads the NCO input as low and ignores the Timer2/4/6 shutdown sources,
  and counts the HFINTOSC clock as Fosc; each adds a note. Clock, timer, MSSP, NCO and
  ZCD inputs of the PIC16 CLC read low with a note.
* Oscillator trim, the fail-safe clock monitor, brown-out and analog behaviour beyond
  the comparators' `[[analog]]` pin voltages are not modelled. Code protection only
  restricts external programmers and has no simulated effect.
* The CWG and CLC follow the data sheets (sources in `docs/FACTS-SIM.md`, `[A174]` to
  `[A179]`); they were not compared with MDB or silicon.
* All 833 tests in 85 test binaries pass (optimised build with overflow checks and
  debug assertions on).

## Downloads and installation

`picsim-0.2.24-linux-x86_64.tar.gz` contains `pic-sim`, `basil-sim`,
`basil-sim-dap`, device descriptions, documentation and a blink example.
Extract it and run the binaries in place; keep `devices/` beside them.
This binary bundle targets x86-64 Linux and was built on Kali Linux with its
system libraries; the GUI needs a working graphical desktop.

`PicSim_Manual.pdf` is also available separately. Install
`basil-picsim-debug-0.1.2.vsix` with VS Code's **Extensions: Install from VSIX**,
then set `basilSim.adapterPath` to `basil-sim-dap`. See `docs/DAP.md`.
`SHA256SUMS` covers these downloads.
