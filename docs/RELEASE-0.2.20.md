# PicSim 0.2.20

PIC16/PIC18 and dsPIC33 firmware simulation with a graphical debugger, command-line
runner, programmable stimulus and editor debugging through the Debug Adapter Protocol.

## Changes

* **Idle mode on the PIC18 K22 and PIC16 parts.** With `IDLEN` set (in `OSCCON` on
  the K22, in `CPUDOZE` on the PIC16 parts that have it) `SLEEP` halts the CPU and
  the peripheral clocks run on; an interrupt or a watchdog time-out ends it. Before,
  it was a full Sleep, so peripherals that should have kept running stopped.
* **Selecting Idle is no longer reported as an unmodelled register.** `CPUDOZE` with
  only `IDLEN` set gives no note, so `--strict` no longer stops on it. Doze is still
  not simulated: setting `DOZEN` or `DOE` gives a note and `--strict` still stops.
* **A breakpoint just after `SLEEP`** no longer stops again on every idle cycle, in
  the window, `basil-sim` and VS Code.
* The VS Code extension is unchanged (0.1.2). Manual rebuilt.

Still open (`docs/APP-PROBLEMS.md`):

* U4: in Idle with no interrupt enabled and no watchdog the run stops with `Sleep`,
  even with a transfer still going out; a program that mostly idles simulates slowly.
* U5: a K22 peripheral interrupt wakes the part only with `PEIE` set, which the data
  sheet's wake-up section does not mention.

## Downloads and installation

`picsim-0.2.20-linux-x86_64.tar.gz` contains `pic-sim`, `basil-sim`,
`basil-sim-dap`, device descriptions, documentation and a blink example.
Extract it and run the binaries in place; keep `devices/` beside them.
This binary bundle targets x86-64 Linux and was built on Kali Linux with its
system libraries; the GUI needs a working graphical desktop.

`PicSim_Manual.pdf` is also available separately. Install
`basil-picsim-debug-0.1.2.vsix` with VS Code's **Extensions: Install from VSIX**,
then set `basilSim.adapterPath` to `basil-sim-dap`. See `docs/DAP.md`.
`SHA256SUMS` covers these downloads.

## Validation and limits

* `cargo test --workspace --release` passes: 81 test binaries, 756 tests, none failed.
* The Idle behaviour follows the data sheets (DS40001412H, DS40002343F, DS40001839E);
  it was not compared with MDB or silicon.
