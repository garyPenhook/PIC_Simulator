# PicSim 0.2.26

PIC16/PIC18 and dsPIC33 firmware simulation with a graphical debugger, command-line
runner, programmable stimulus and editor debugging through the Debug Adapter Protocol.

## Changes

* **Fixed: pins of the K22 parts that ignored `LATx`.** RC1, RC2, RB5, RB0 and RA4 of the
  28-pin parts, and RD1 and RE2 of the 40/44-pin parts, belonged to the CCP modules all
  the time. They now follow the port unless a CCP drives them.
* **CCP1 to CCP5 of the PIC18(L)F2x/4xK22**: capture and compare, with the special event
  trigger, which on CCP5 also starts the ADC. Before, only PWM worked.
* **ADC of the PIC16 parts**: the computation unit (accumulate, average, burst average,
  low-pass filter, error calculation and threshold test) on every part that has one, and
  the ADC of the PIC16F18056 and 18076. Compared with MDB on the PIC16F13145 and 18056.
* **SPI client mode of the MSSP** (PIC18 Q10 and K22, PIC16) against an external host
  scripted with the new `[[spi_host]]` stimulus section, in Sleep too.
* **I2C client modes of the PIC18-Q41** against `[[i2c_host]]`: 7-bit and 10-bit addresses,
  masks, address buffers, byte count and clock stretching. In host mode the `R` bit no
  longer follows the address that is sent.
* A stimulus file with two `[[i2c_host]]` sections for one port is now an error. Before,
  the first one was dropped without a word.
* The VS Code extension is unchanged (0.1.2). Manual updated and rebuilt.

## Limits

* `[[spi_host]]` and, on the Q41 and PIC16 parts, `[[i2c_host]]` work with whole bytes: the
  clock and data inputs are not taken from the pins. The SPI and I2C client modes follow
  the data sheets and were not compared with MDB or a real part.
* Not modelled: the CCPs of the PIC16F18056 and 18076, half- and full-bridge PWM of the K22,
  and on the Q41 the SPI client mode, the I2C host with 10-bit addresses, the multi-host
  modes and the bus time-out.
* `--config` is not supported on PIC16 and dsPIC33 parts, and `--bp` lines have no timer
  values on a PIC16.
* Expressions in the debug adapter do not follow pointers (`*p`), assign or call.
  Memory editing and disassembly requests are not supported.
* Oscillator trim, the fail-safe clock monitor, brown-out and analog behaviour beyond
  the comparators' `[[analog]]` pin voltages are not modelled. Code protection only
  restricts external programmers and has no simulated effect.
* All 935 tests in 92 test binaries pass (optimised build with overflow checks and
  debug assertions on).

## Downloads and installation

`picsim-0.2.26-linux-x86_64.tar.gz` contains `pic-sim`, `basil-sim`,
`basil-sim-dap`, device descriptions, documentation and a blink example.
Extract it and run the binaries in place; keep `devices/` beside them.
This binary bundle targets x86-64 Linux and was built on Kali Linux with its
system libraries; the GUI needs a working graphical desktop.

`PicSim_Manual.pdf` is also available separately. Install
`basil-picsim-debug-0.1.2.vsix` with VS Code's **Extensions: Install from VSIX**,
then set `basilSim.adapterPath` to `basil-sim-dap`. See `docs/DAP.md`.
`SHA256SUMS` covers these downloads.
