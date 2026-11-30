# App problems found (2026-11-29)

Review of picsim at commit `ed2833b` (the dsPIC33CK64MC105 addition and what came after `REVIEW-2026-11-11.md`). The main
target is the new dsPIC33 code: `dspic*.rs`, `machine_ds.rs`, the dsPIC paths of `basil-sim`, `pic-sim`, the debug
adapter and `stimulus.rs`. The PIC18/PIC16 cores were checked only where they share code with the dsPIC.

Nothing in the source was changed. Each finding says how it was established:

* **T** = reproduced: with a throw-away test against the library (since removed), or with `scripts/dspic_try.py`, which
  runs the same snippet in MDB and in picsim.
* **R** = found by reading the code; not run.

Priority: **H** wrong results in ordinary use; **M** wrong or misleading in a narrower case; **L** minor, dead code or
cleanup.

The data-sheet PDFs are deleted in the working tree (`docs/pdf/` is gone, so the `pic-docs` server finds no documents). No
finding below relies on a data-sheet fact. Each one is either a disagreement with MDB (the oracle the dsPIC work already
uses) or a contradiction inside the code. Items that need a data sheet to settle are listed separately under "To check".

## State of the tree

| Check | Result |
|---|---|
| `cargo test --workspace --release` | passes: 81 test binaries, 0 failed |
| `cargo clippy --workspace --all-targets` | **fails**: 1 error (`erasing_op`, see Q1), 72 warnings in the library |

## Summary

| Area | Count | Worst |
|---|---|---|
| dsPIC core and DSP engine | 6 | S1: `ED`/`EDAC` square the wrong value; S2: a negative accumulator written through `ACCxU` turns positive |
| dsPIC peripherals, reset and sleep | 7 | P1: the watchdog can never wake the part from Sleep; P2: Timer1 keeps counting after a warm reset |
| Timing and stimulus (dsPIC) | 4 | K1: the CLI runs a dsPIC at a quarter of real time and the window at half |
| Window (`pic-sim`), dsPIC paths | 4 | G1: the "only changed" SFR filter flags every CPU register as changed |
| Debug adapter | 1 | A1: variables are read from raw memory |
| Tests, tooling, docs | 5 | Q1: clippy fails; Q2: the dsPIC scripts leave their temp folders behind |

## dsPIC core and DSP engine

| ID | Pri | How | Where | Finding |
|---|---|---|---|---|
| S1 | H | T | `dspic_dsp.rs:201-216` | `ED`/`EDAC` put the square of the **difference of the two prefetched words** into the accumulator. They ignore the decoded `Wm*Wm` operand (`m`, which `decode_mac_sq` fills in and the disassembler prints). MDB squares `Wm`. Snippet `mov #3,w4; [w8]=10; [w10]=4; clr a; ed w4*w4,a,[w8]+=2,[w10]+=2,w5`: MDB ACCAL = 0x12 (3·3·2), picsim 0x48 (6·6·2). W5 = 6 in both. MDB also leaves SR = 0x0101 (C and DC, as if from the subtraction); picsim leaves SR = 0. |
| S2 | H | T | `dspic.rs:528`, `:531` (`core_write` of `ACCAU`/`ACCBU`) | The accumulators are kept as sign-extended `i64`, but a write to `ACCxU` clears bits 63:40, so a negative value becomes a large positive one. Everything that reads `acc` directly (`sac_value`, `MAX`/`MIN`, `NORM`, `ADD`/`SUB` acc) then gets the wrong sign. `mov #0xFF,w0; mov w0,ACCAU; sac a,w1`: MDB W1 = 0x8000, picsim 0x7FFF. Fix: `sext40` the result as `acc_store` does. |
| S3 | M | R | `dspic_exc.rs:117`, `dspic_exec.rs:879` | `context_enter` and `context_return` are empty. The alternate W register sets (`alt`, `CTXTSWP`) exist, but interrupt entry and `RETFIE` never switch context. The `CTXTSTAT` field is written only by `CTXTSWP`. Nothing raises a note, so a program that relies on automatic context switching corrupts its registers without warning. Either model it (settle the rule against the data sheet, see "To check") or add an `unmodelled`/`notes` entry when the configuration enables it. |
| S4 | M | R | `dspic.rs:894-902`, `:876` | Stack-underflow detection is switched off by `if sp < 0x0800 && false`, and `stack_check` (called from every `store`) is an empty function. A runaway `POP`/`RETURN` reads below the stack without a trap. The disabled check also uses 0x0800, while `apply_por` takes W15's reset value from the device file and RAM starts at `ram.0`. At minimum, remove the dead code or add a note. |
| S5 | L | R | `dspic_exc.rs:106-115` | Exception entry pushes with `push_raw`, which bypasses the `SPLIM` check that `push16` makes. An interrupt or trap taken with W15 at the limit overruns it silently. |
| S6 | L | R | various | Dead or no-op code that clippy also reports: `dspic.rs:431` (a line overwritten by the next one), `dspic_exec.rs:808-814` (both `DIV2` branches identical), `dspic_exc.rs:71` (`t.number() + 0`), `dspic_exec.rs:833` (`r >> 0`), `dspic_exec.rs:876` (`& 0xF8 \| 0`), `dspic_dsp.rs:331` (`let _ = diff`), `dspic_dsp.rs:398-401` and `:60-62` (empty helpers), `dspic.rs:368` (`settle` empty), `dspic_isa.rs:1242` (an `if` with identical blocks). |

## dsPIC peripherals, reset and sleep

| ID | Pri | How | Where | Finding |
|---|---|---|---|---|
| P1 | H | T | `dspic_periph.rs:112-114`, `dspic_exc.rs:136-138`, `machine_ds.rs:163`, `:230` | `Periph::can_wake` always returns `false`, so `sleep_dead` is true whenever no interrupt is enabled, even with the watchdog on. `MachineDs::run`, `line_step`, the CLI, the window and the debug adapter all stop with `Stop::Sleep` on the first cycle of `PWRSAV #0`. The watchdog wake-up that `wdt_advance` implements (`wdt_woke`) is therefore unreachable. Reproduced: FWDTEN on with a 1 ms period, `pwrsav #0` at 0 → `run` returns `Sleep` at cycle 1. `can_wake` should return `wdt_enabled()`. |
| P2 | H | T | `dspic_clock.rs:129-135`, `dspic.rs:281-328` | A warm reset (`RESET`, watchdog time-out, `reset_with`) resets the SFR bytes through `apply_por` but not the peripheral state in `Dspic::p`. `t1_on` stays true, so Timer1 keeps counting with T1CON = 0. Reproduced: TON set, `reset_with(0x40)`, 50 instructions → T1CON reads 0000 and TMR1 = 200. The same applies to the UART FIFOs and shifter (a queued character goes out after the program enables the UART again), a pending ADC conversion (it lands in `ADCBUFn` after the reset), the NVM unlock state and `pin_events`/`wdt_count`. Rebuild or clear `Periph` the way the PIC18 `reset_cond`/`carry_over` does, keeping what must survive (stimulus queues, logs). |
| P3 | M | T | `dspic.rs:719-730`, `dspic_periph.rs:152-181`, `dspic_uart.rs:78-106`, `dspic_adc.rs:53-75` | `Dspic::peek` (used by the debugger, `--dump`, the window's views, watchpoints and conditions) returns the stored byte for SFRs. `sfr_read` *computes* `PORTx` (from LAT/TRIS/pins), `UxSTA`/`UxSTAH` (FIFO flags) and `ADCON5L`. Reproduced: TRISB = 0, LATB = 5 → `rd16(PORTB)` = 0005, `peek(PORTB)` = 00. A watch or a condition on a port or a UART flag never fires, and `--dump PORTB` prints 0. |
| P4 | M | R | `dspic_periph.rs:296-309` | Timer1 catches up with a loop that runs once per period: `ticks / (PR1 + 1)` iterations. With PR1 = 0 or 1 and a large `dc` (an `advance_periph` after a long gap, such as a run of SFR-free instructions or a debugger `write`), that is millions of iterations per call. Replace it with a division: `fired = tmr + ticks > pr`, `tmr = (tmr + ticks) % (pr + 1)`. |
| P5 | L | R | `dspic_exec.rs:12-17` | Asleep, `step` advances one cycle per call, with a full `advance_periph` and `irq_wake` scan (12 IFS/IEC pairs). A 1 s watchdog sleep at 100 MHz is 50 M steps. It could jump to the next event (watchdog period end, pin event, UART character). This is the same issue as P6 of the 2026-11-11 review, now on the dsPIC. |
| P6 | L | R | `dspic_uart.rs:200-241` | While a receiver is off (`URXEN = 0` or the UART off), the stimulus queue keeps its times. When the receiver is turned on, every character whose time has passed arrives at once (back to back, `start = front.at` in the past), which overflows the 8-deep FIFO and sets OERR. Characters sent while the receiver was off should be dropped, or their times moved. |
| P7 | L | R | `dspic_exc.rs:121-123`, `dspic_clock.rs:130-134`, `:160`, `dspic_periph.rs:238` | Addresses are hard-coded (`RCON` 0xF80, `OSCCON` 0xF84, `INTCON1` 0x8C0, the ADC 0xB00/0xC00, the UART bases) next to `Addrs`, which looks the same registers up by name. That is harmless for the one part, but a second dsPIC33 device file with a different map would be wrong without an error. `dspic_periph.rs:403` also lists `0x248..0x24A`, which is already inside `0x238..0x24C`. |

## Timing and stimulus (dsPIC)

| ID | Pri | How | Where | Finding |
|---|---|---|---|---|
| K1 | H | R | `tools/picsim/src/main.rs:505`, `pace.rs:52`, `tools/picsim-gui/src/main.rs:652-662`, `:862` | `Pace` assumes one instruction cycle per 4 Fosc clocks. `Dspic::time_ns` (and its doc comment) uses 2 Fosc clocks per cycle. The CLI passes `fosc_mhz() / 2.0` to `paced_run`, which divides by 4 again: `--speed 1` runs a dsPIC at Fosc/8 cycles per second, a quarter of real time. The window passes the plain Fosc: half of real time, and the status line's "% of real time" is twice too high. The CLI should pass `fosc * 2.0`, or `Pace` should take the clocks per cycle. |
| K2 | H | R | `stimulus.rs:707-710`, `:259-260` | Stimulus times in ns/us/ms/s are converted with `fosc_mhz * 1e6 / 4` cycles per second, so on a dsPIC every physical time comes out at **half** the intended length (`at = "1ms"` happens after 0.5 ms). `fosc_mhz` is also limited to 0..64, so a dsPIC stimulus file cannot give its real clock (up to 200 MHz, `fosc_max` of the device file), and physical units then refuse to work. Parsing happens before the family is known, so the factor (4 or 2) and the limit (the part's `fosc_max`) have to be applied in `apply_dspic`, or the times kept unresolved until then. |
| K3 | M | R | `stimulus.rs:507-530` | `apply_dspic` refuses `[[spi]]`, `[[i2c]]`, `[[i2c_host]]`, `[[analog]]`, `[[mclr]]`, `[[clock]]` and `[[bounce]]`, but silently ignores `[[led]]`, `[[oled]]`, `[[uart_device]]` and `[clb]`. A board in the file does nothing, with no message. `apply16` refuses what it cannot do; `apply_dspic` should too. |
| K4 | L | R | `stimulus.rs:225`, `dspic_periph.rs:419-424` | `[[port]]` without `mask` defaults to 0xFF, so on the 16-bit dsPIC ports `value = 0x1234` drives only the low byte. `[[pin]]`/`[[port]]` bits outside `Port::mask` are accepted. |

## Window (`pic-sim`), dsPIC paths

| ID | Pri | How | Where | Finding |
|---|---|---|---|---|
| G1 | M | R | `tools/picsim-gui/src/main.rs:521`, `:1386-1390` | For a dsPIC, `snapshot` stores `m.cpu.mem.clone()` as `view_snap`, while the SFR and Memory tabs compare it with `m.cpu.peek` (the PIC18/PIC16 branches snapshot with `peek`). W0-W15, SR, CORCON, the accumulators and the other CPU registers live in `Dspic` fields, not in `mem`, so their snapshot is 0. With "only changed" on, every non-zero CPU register is listed as changed after every step, and change highlighting is wrong for them. (The `PORTx` and UART status values from P3 are also stale there.) |
| G2 | M | R | `tools/picsim-gui/src/main.rs:1318-1320`, `:442-499` | The Fosc box is applied to a dsPIC on every frame when it is above 0, and `set_fosc_override` cannot be undone. Setting the box back to 0 ("0 = firmware") leaves the last override in force until the next Load. `load_ds` does not copy a stimulus file's `fosc_mhz` into the box, as `load`/`load16` do (the earlier G1 fix), so a non-zero box overrides the file. A value left in the box from a PIC18 session (often 64) silently replaces the program's own PLL set-up. |
| G3 | L | R | `tools/picsim-gui/src/main.rs:767-781` | *Step over* on a dsPIC runs `Job::Until(pc + n)`, and `MachineDs::run` ignores `until` when the PC arrives there by a call (`called && !until_routine`). In a recursive routine it stops at the return address of the deeper call: the earlier G6 issue, carried over to the dsPIC. |
| G4 | L | R | `tools/picsim-gui/src/main.rs:713-737` | *Browse* and *Load* stay enabled while a program runs or a step job is under way. `load()` stops the run and drops the job first, so this is safe today. Note it as an invariant: anything later added to `load()` before `self.running = false` runs mid-run. (A dropped file is already guarded by `!self.running`.) |

## Debug adapter

| ID | Pri | How | Where | Finding |
|---|---|---|---|---|
| A1 | L | R | `tools/picsim/src/dap.rs:48-54`, `:506`, `:522`, `:604` | Variables, `setVariable` replies and `evaluate` format values from `t.mem()` (the raw data array) through `data_view`, while data breakpoints and conditions use `peek`. On a dsPIC (and on any part where a variable is placed on an SFR whose value is computed), the Variables pane can disagree with what the CPU reads. Same root cause as P3. |

## Tests, tooling and docs

| ID | Pri | How | Where | Finding |
|---|---|---|---|---|
| Q1 | M | T | `dspic_periph.rs:342-343` | `cargo clippy --workspace --all-targets` fails again: `v \| (old & 0x0000)` is `erasing_op`, which is deny by default. Both lines of `nvmcon_write` are no-ops (`v &= !0x1000 \| 0`). Say what NVMCON bits should keep their old value, or delete the lines. Other clippy warnings worth reading: `periph.rs:2797`, `:2815` (`(pr + 1) * 4 << sh` precedence), `periph/quart.rs:488` (a wildcard pattern that hides the arms after it), `periph/quart.rs:162`. |
| Q2 | M | T | `scripts/dspic_try.py:13`, `dspic_roundtrip.py:36`, `dspic_exec_check.py:21`, `dspic_diff.py:68`, `:155` | Every run makes a `tempfile.mkdtemp` folder under `/tmp` (`dstry-*`, `dsrt-*`, `dsx-*`, `dsdf-*`) and never removes it. `dspic_diff.py` makes one per batch. This is the pattern that filled the `/tmp` tmpfs in T1 of `REVIEW-FINDINGS.md`. Seen: each `dspic_try.py` call in this review left a `/tmp/dstry-*` folder (removed afterwards). Use `TemporaryDirectory` or `atexit` + `rmtree`, as `gpr_snapshot.py` does. `dspic_try.py` also runs `cargo build` without checking its status, so a build error shows up later as a regex `AttributeError`. |
| Q3 | M | R | `crates/picsim/tests/dspic_programs.rs` | No test covers the paths above: `ED`/`EDAC` results, an `ACCxU` write, Sleep with the watchdog on, peripheral state after `RESET` or a watchdog reset, `peek` of `PORTx`, or pacing at `--speed 1` on a dsPIC. `the_watchdog_resets_a_program_that_never_clears_it` drives `Dspic::step` directly and so misses P1. |
| Q4 | L | R | `docs/REVIEW-2026-11-11.md` | The status column is out of date. B1/B2 (hook 244: Timer4-6 now use codes 64-73), B9 (`carry_over` keeps the EEPROM), C4 (all UARTs are printed), C5 (`INTCON0` is in the trace), Q1 (`crc.rs`) and D2 (README and LICENSE exist) were fixed in the code but not marked, so a reader could not tell which items were still open. **Done:** those seven rows now carry a dated **Fixed** note. |
| Q5 | L | R | `dspic_periph.rs:116-117`, `dspic_clock.rs:20-21` | Stale doc comments: "The oscillator frequency in MHz (the FRC at 8 MHz until the clock models are in)" is attached to `set_fosc_override`; `Clock::wdt_run` is documented as "the oscillator's own frequency in MHz…" but is a `bool`. |

## To check (needs the data sheet / FRM; not stated as errors)

These are places where the code makes a hardware choice that this review could not confirm, because the PDFs are not in
the working tree. Each is a question for DS70005399 (data sheet), DS70000157 (programmer's reference manual) or the dsPIC33
family reference manuals, or for MDB.

1. `dspic_periph.rs:296-309`: with TMR1 written above PR1, the model matches on the next tick (`to_match = 0`) instead of
   counting up to 0xFFFF and wrapping. Which does the part do?
2. `dspic_periph.rs:152-157`: `port_read` ignores `ANSELx`. Does a pin configured as analog read as 0 in `PORTx`?
3. `dspic_exc.rs:71`: every trap is entered at IPL 15. Do the traps have distinct priority levels that decide which of two
   pending traps is taken, and whether a trap can interrupt another trap's handler?
4. `dspic_exc.rs:83-104` / S3: which configuration bits assign the alternate W register sets to interrupt priority
   levels, and what do entry and `RETFIE` switch?
5. `dspic.rs:886`: the stack overflow test is `sp > SPLIM` before the write. Is that the condition the part uses, and is
   there an underflow trap (S4)?
6. `dspic_periph.rs:283-285`: with `TCS = 1` and `TECS != 0`, Timer1 counts at the instruction clock. Which sources does
   `TECS` select?

## Method

1. `cargo test --workspace --release` and `cargo clippy --workspace --all-targets --release`.
2. Read in full: `dspic.rs`, `dspic_dsp.rs`, `dspic_exc.rs`, `dspic_periph.rs`, `dspic_uart.rs`, `dspic_adc.rs`,
   `machine_ds.rs`, `cofinfo.rs`, `oscillator.rs`; the step loop and the divide, `FLIM` and `CTXTSWP` parts of
   `dspic_exec.rs`; the clock and watchdog part of `dspic_clock.rs`; the dsPIC paths of `tools/picsim/src/main.rs`; the
   load, run, step and dsPIC view code of `tools/picsim-gui/src/main.rs`; the target, `launch`, variables, data-breakpoint
   and run code of `tools/picsim/src/dap.rs`; time parsing and `apply_dspic` in `stimulus.rs`; the scripts under `scripts/`.
3. Concurrency: the window runs the simulator on the UI thread in 30 ms slices (no worker threads, no shared state), and
   the debug adapter is a single loop. The checks were therefore which controls stay enabled while a run or step job is
   active (G4), and every reader of cached state: `view_snap` (G1), `fosc_override` (G2, K1), `Periph` across resets
   (P2) and `mem` against computed SFRs (P3, A1).
4. S1, S2 and the ED flags were run in MDB and picsim with `scripts/dspic_try.py`. P1, P2 and P3 were reproduced with a
   throw-away test file, deleted afterwards. The working tree is unchanged apart from this file.
