# PicSim 0.2.22

PIC16/PIC18 and dsPIC33 firmware simulation with a graphical debugger, command-line
runner, programmable stimulus and editor debugging through the Debug Adapter Protocol.

## Changes

* **PIC16F153xx family:** 26 parts (PIC16F and PIC16LF 15313 to 15386). Their `RxyPPS`
  output codes, receive pins (`RXxDTPPS`), oscillator (`RSTOSC`, `OSCFRQ`, clock
  switching), windowed watchdog, simple ADC, FVR and Timer2/PWM/CCP are modelled from
  the data sheets. Comparators, CLC, NCO, CWG, DAC and ZCD are plain storage.
* **Doze** on PIC16 and PIC18 parts with `CPUDOZE`: with `DOZEN` set the CPU runs one
  cycle in N (1:2 to 1:256) while the peripherals run at full speed; `ROI` clears
  `DOZEN` on an interrupt or on a wake-up from Idle, `DOE` sets it again at `RETFIE`.
  MDB does not model Doze, so this follows the data sheets only.
* **PIC16F153xx flash write protection:** boot block (`BBEN`, `BBSIZE`, `WRTB`), storage
  area flash (`SAFEN`, `WRTSAF`) and application block (`WRTAPP`). An erase or row write
  to a protected address changes nothing, clears `WR` and sets `WRERR`; a latch load is
  not affected. The other families' write protection is still not modelled.
* The VS Code extension is unchanged (0.1.2). Manual updated and rebuilt.

## Limits

* Oscillator trim (the data sheets give no step size), the fail-safe clock monitor,
  brown-out and analog behaviour beyond the `[[analog]]` comparators are not modelled.
  Code protection only restricts external programmers and has no simulated effect.
* The Doze and write-protection behaviour follows the data sheets
  (DS40001897C and the 153xx family data sheets, DS40001412H, DS40002343F);
  it was not compared with MDB or silicon.
* `cargo test --workspace --release` passes: 84 test binaries, 777 tests, none failed.

## Downloads and installation

`picsim-0.2.22-linux-x86_64.tar.gz` contains `pic-sim`, `basil-sim`,
`basil-sim-dap`, device descriptions, documentation and a blink example.
Extract it and run the binaries in place; keep `devices/` beside them.
This binary bundle targets x86-64 Linux and was built on Kali Linux with its
system libraries; the GUI needs a working graphical desktop.

`PicSim_Manual.pdf` is also available separately. Install
`basil-picsim-debug-0.1.2.vsix` with VS Code's **Extensions: Install from VSIX**,
then set `basilSim.adapterPath` to `basil-sim-dap`. See `docs/DAP.md`.
`SHA256SUMS` covers these downloads.
