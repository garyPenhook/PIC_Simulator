# PicSim 0.2.19

PIC16/PIC18 and dsPIC33 firmware simulation with a graphical debugger, command-line
runner, programmable stimulus and editor debugging through the Debug Adapter Protocol.

## Changes

* **The manual describes the dsPIC33** in a chapter of its own (section 10). It covers
  building a program, the command line, the window, VS Code, the core, the
  peripherals, the stimulus, the configuration words and the differences from MDB.
* **C programs from MPLAB XC-DSC can be debugged.** The simulator now reads their
  debug information. XC-DSC puts a zero byte after every byte of it, which the
  simulator could not read before. In the window, `basil-sim` and VS Code you get:
  * the source lines, breakpoints on a C line and line stepping;
  * the routines and global variables, structures included;
  * `const` data kept in program memory;
  * the parameters and locals of every live call, one set per level of a recursion;
  * data breakpoints on a global.
* **The part is taken from a dsPIC ELF** (XC-DSC or basil) by `basil-sim`, `pic-sim`
  and the debug adapter. The window's device box lists `DSPIC33CK64MC105`.
* **`basil-sim` takes the part from the program's ELF** when `--device` is not given,
  for every family, as the window and the debug adapter already did. An ELF that
  names a part with no device file gives a note and runs on the PIC18F27Q10, as
  before.
* **`--fosc`** goes up to the part's own maximum: 200 MHz on the dsPIC33.
* **dsPIC33 behaviour now follows the data sheet:**
  * An illegal opcode resets the part with `IOPUWR` set. Before, it took the
    address error trap.
  * In Sleep, Timer1 stops unless it is an asynchronous FRC counter, and the
    UARTs stop unless `SLPEN` is set. In Idle, each stops if its stop-in-Idle bit
    is set. Before, they all ran in both modes.
  * Entering Sleep or Idle clears the watchdog.
  * A pin set as an analog input reads 0.
  * With Config `FCKSM` = 1x (its erased value) the clock cannot be switched.
  * A note says when the clock is a primary oscillator, whose frequency is taken
    as 8 MHz.
* The VS Code extension is unchanged (0.1.2). Manual rebuilt.

`docs/APP-PROBLEMS.md` lists these fixes as W1 to W9. The open ones are:

* W10: the uninitialized W register Reset is not modelled.
* W11: the UART wake-up on an RX edge is not modelled, and the ADC and clock
  switches keep running in Sleep.
* W12: a PIC18 asleep can run past `--max-cycles` in one step.
* W13: the cycle of the `PWRSAV` instruction itself is counted as asleep.

## Downloads and installation

`picsim-0.2.19-linux-x86_64.tar.gz` contains `pic-sim`, `basil-sim`,
`basil-sim-dap`, device descriptions, documentation and a blink example.
Extract it and run the binaries in place; keep `devices/` beside them.
This binary bundle targets x86-64 Linux and was built on Kali Linux with its
system libraries; the GUI needs a working graphical desktop.

`PicSim_Manual.pdf` is also available separately. Install
`basil-picsim-debug-0.1.2.vsix` with VS Code's **Extensions: Install from VSIX**,
then set `basilSim.adapterPath` to `basil-sim-dap`. See `docs/DAP.md`.
`SHA256SUMS` covers these downloads.

## Validation and limits

* `cargo test --workspace --release` passes: 81 test binaries, 746 tests, none
  failed. A new test runs an XC-DSC program (`tests/data/xcdsc_frames.c`) and checks
  its lines, routines, globals, `const` data and the locals of each recursive call.
* `scripts/dspic_exec_check.py` passes all 31 of the Basil compiler's dsPIC programs.
* A 400-program random run of `scripts/dspic_diff.py` gives the same 25 differences
  from MDB as in 0.2.18.
* XC-DSC debugging in VS Code was checked by hand: a line breakpoint, the call stack,
  the locals, a data breakpoint. The window's dsPIC paths were built and covered by
  the library tests, but not used by hand.
* XC16 ELFs are read the same way as XC-DSC ones, but this was not tested.
