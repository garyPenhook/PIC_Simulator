# PicSim 0.2.18

PIC16/PIC18 and dsPIC33 firmware simulation with a graphical debugger, command-line
runner, programmable stimulus and editor debugging through the Debug Adapter Protocol.

## Changes

* **dsPIC33CK64MC105.** A new 16-bit core: the instruction set with its DSP engine
  (accumulators, MAC-class prefetches, saturation and rounding), the interrupt
  controller and traps, alternate register contexts, the oscillator and PLL, UART1-3,
  the ADC, Timer1, NVM, the watchdog, Sleep and Idle. `basil-sim`, `pic-sim` and the
  debug adapter load it like the PIC parts. One instruction cycle is two Fosc clocks,
  for real-time pacing and for stimulus times in ns/us/ms/s. Instruction results
  and cycle counts were checked against the MDB simulator with random programs.
* **Fixes from the review of the dsPIC33 code** (`docs/APP-PROBLEMS.md`):
  * `ED`/`EDAC` square the right operand; a write to `ACCxU` keeps a negative
    accumulator negative.
  * The watchdog wakes the part from Sleep. A warm reset also resets Timer1 and the
    other peripherals.
  * Interrupt entry and `RETFIE` switch the alternate register context. A stack
    underflow is trapped. `SPLIM` is checked on interrupt and trap entry.
  * The debugger, `--dump`, watchpoints and the window show computed registers such as
    `PORTx` as the CPU reads them. The debug adapter's variables do too.
  * A sleeping dsPIC jumps to the next peripheral event instead of counting one cycle
    at a time. It doesn't jump while a watchpoint, condition or recording is set.
  * *Step over* in a recursive routine stops back in the frame it started in. The
    "only changed" SFR filter and the Fosc box behave on a dsPIC.
* **Changes in behaviour on a dsPIC:**
  * A `[[port]]` without a `mask` drives the whole 16-bit port.
  * A `[[pin]]` or `[[port]]` that names a pin the port doesn't have is refused.
  * `[[led]]`, `[[oled]]`, `[[uart_device]]` and `[clb]` entries are reported, not
    ignored.
  * UART characters that arrive while the receiver is off are lost.
  * A device file whose register map differs from the model is refused.
* The dsPIC MDB scripts remove their temporary folders.

The manual lists the dsPIC33CK in its devices table but doesn't yet describe the dsPIC
in depth. `docs/APP-PROBLEMS.md` lists the open problems: F7, F8 and F9; G6 of
`docs/REVIEW-2026-11-11.md` (*Step over* in recursion on the PIC16/PIC18); and
trap priorities, which are taken at the top level instead of each trap's own level.

## Downloads and installation

`picsim-0.2.18-linux-x86_64.tar.gz` contains `pic-sim`, `basil-sim`,
`basil-sim-dap`, device descriptions, documentation and a blink example.
Extract it and run the binaries in place; keep `devices/` beside them.
This binary bundle targets x86-64 Linux and was built on Kali Linux with its
system libraries; the GUI needs a working graphical desktop.

`PicSim_Manual.pdf` is also available separately. Install
`basil-picsim-debug-0.1.2.vsix` (unchanged since 0.2.17) with VS Code's
**Extensions: Install from VSIX**, then set `basilSim.adapterPath` to
`basil-sim-dap`. See `docs/DAP.md`. `SHA256SUMS` covers these downloads.

## Validation and limits

`cargo test --workspace --release` passes: 81 test binaries, 740 tests, none failed.
The two `wrong_part.rs` failures of 0.2.17 are fixed. `cargo clippy` reports no errors.
`scripts/dspic_exec_check.py` passes all 31 of the Basil compiler's dsPIC programs.
In a 400-program random run of `scripts/dspic_diff.py`, 25 programs still differ from
MDB in results or cycle counts. Some are MDB behaviours that picsim follows the manuals
on instead (MDB keeps bit 0 of W15, for example); the others are not yet explained.
The window's dsPIC paths were built and covered by the library tests but not exercised
by hand.
