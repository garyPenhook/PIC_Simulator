# PicSim 0.2.21

PIC16/PIC18 and dsPIC33 firmware simulation with a graphical debugger, command-line
runner, programmable stimulus and editor debugging through the Debug Adapter Protocol.

## Changes

* **Idle no longer ends a run mid-transfer.** In Idle with no interrupt enabled, the
  run used to stop with `Sleep` while a serial transfer, conversion or EEPROM/flash
  write was still going out; it now runs until that is finished.
* **Idle is simulated faster.** With an interrupt enabled, Idle jumps to the next
  cycle at which a peripheral can change something instead of stepping every cycle
  (K22 and PIC16; on the PIC16 in a run, not single steps).
* **K22 wake-up from Sleep or Idle:** a peripheral interrupt wakes the part with its
  enable bit alone when `IPEN` is set; `PEIE` is needed only with `IPEN` clear
  (DS40001412H 9.6).
* The VS Code extension is unchanged (0.1.2). Manual rebuilt.

## Downloads and installation

`picsim-0.2.21-linux-x86_64.tar.gz` contains `pic-sim`, `basil-sim`,
`basil-sim-dap`, device descriptions, documentation and a blink example.
Extract it and run the binaries in place; keep `devices/` beside them.
This binary bundle targets x86-64 Linux and was built on Kali Linux with its
system libraries; the GUI needs a working graphical desktop.

`PicSim_Manual.pdf` is also available separately. Install
`basil-picsim-debug-0.1.2.vsix` with VS Code's **Extensions: Install from VSIX**,
then set `basilSim.adapterPath` to `basil-sim-dap`. See `docs/DAP.md`.
`SHA256SUMS` covers these downloads.

## Validation and limits

* `cargo test --workspace --release` passes: 81 test binaries, 759 tests, none failed.
* The Idle behaviour follows the data sheets (DS40001412H, DS40002343F, DS40001839E);
  it was not compared with MDB or silicon.
