# Editor debugging with basil-sim-dap

Build with `cargo build --release --workspace`. `target/release/basil-sim-dap`
speaks the [Debug Adapter Protocol](https://microsoft.github.io/debug-adapter-protocol/specification)
over standard input/output using Content-Length framed UTF-8 JSON. Diagnostics go
to stderr. No TCP listener or external debugger is required.

How to set up and use **VS Code** is in the manual, [section 11](MANUAL.md#11-debugging-in-vs-code): installation, a first
session, `launch.json`, breakpoints, registers, expressions and what to do when something does not work. This file is for
other editors and for work on the adapter.

## Launch

`launch` takes these arguments; relative paths start from `cwd`, or from the folder the adapter runs in.

| Argument | Meaning |
|---|---|
| `program` (required) | HEX, ELF or COFF file. An ELF loads the HEX beside it or `dist/<stem>.hex`; a HEX takes its debug information from the ELF, or else the COFF file, beside it or one folder up |
| `device` | The part. Without it the ELF has to name it, or for a COFF build `prog.pbe` or the `LIST P =` line of `prog.asm` |
| `stimulus` | TOML stimulus file |
| `stopOnEntry` | Default `true`: stop at the reset vector after `configurationDone` |
| `asm` | Assembly listing for more symbols; default `<hex-stem>.S` when present |
| `devices` | Folder of device descriptions |
| `cwd` | Folder for relative paths |

A launch that cannot work says which part, folder or file is wrong.

Continue runs to a breakpoint, `__halt`, or a Sleep with no wake source. At `__halt` the session stays stopped so that variables can
be inspected. A firmware `Terminate`
loop remains a running loop if the compiler emits it separately from `__halt`; Pause stops it. Run control yields every 256
instructions so that Pause and Disconnect remain responsive even for endless firmware loops.

The adapter does not support the `restart` request: the editor restarts a program by ending the session and launching again. That reads
every file anew, so a program built meanwhile is the one that runs. After `terminate` the adapter sends `terminated` and goes on
answering until `disconnect`.

The simulator's notes, which `basil-sim` prints at the end, are `output` events of category `console`, each sent once in a session: a
note as soon as the program causes it, and the registers without a model that the program used before each `stopped` event. The adapter
sends no output of the firmware (UART, SPI, I2C); `basil-sim` prints that.

## Supported requests

* Initialization, launch, configurationDone, threads, disconnect and terminate.
* Source breakpoints (exact executable lines; replacement per source file),
  instruction breakpoints (replacement as a set), loadedSources. Both take a
  condition, a hit count and a log message, as the manual describes them.
* Continue, pause, stepIn, next, stepOut; instruction granularity for
  stepIn and next. With no source table these two fall back to instruction stepping.
* Stack traces and scopes for live hardware-stack frames; globals, locals and
  parameters use the simulator's typed DWARF formatting and software-frame bases.
* The registers by peripheral, in a scope of their own (`Registers`); setVariable on a register or a bit field.
* A structure, union or array opens into its members or elements, in the Variables
  view and in Watch, as deep as it goes. A long array is sent in the pieces the editor
  asks for (`indexedVariables`, `start`, `count`).
* Evaluate an expression (manual, section 11, *Expressions*), `pc` or `cycles`: Watch, hover and the Debug Console.
  Evaluation has no side effects.
* setVariable on a scalar, also one inside a structure or array, enumeration, pointer or `Bit` variable while stopped: a number (decimal, or `0x` hex that may
  use the whole width, so `0xFB` is an `SByte` -5), `true`/`false` for a Boolean or Bit, a `'c'` character, an enumerator
  name, or a decimal for a `Float`. A value that does not fit is refused. A `Bit` changes only its bit of the byte.
  Arrays, strings and structures cannot be set as a whole, and bit-fields not at all; a `const` in program memory cannot
  either. A `Bit` is written as its whole
  byte with the one bit changed, so on a port register it writes back what the byte reads, not what the latch holds.
* Data breakpoints (dataBreakpointInfo, setDataBreakpoints; write access, replaced as a set): the program stops after the
  instruction that changes the variable, whoever changes it (the CPU or a peripheral). A member or an element can be
  watched too. A `Bit` variable or a bit-field inside one byte watches only its own bits, so another bit of the byte
  changing does not stop. A condition and a hit count work as for a line; the locals in a condition are those of the call you
  set it in, at the addresses they have then. The `dataId` of a global or a register is its name (`=pt.x`) and may be kept for
  another session (`canPersist`), also after another build; that of a local is the address it has now. A watch is not offered for
  a variable that has no live frame or that crosses a PIC16 memory bank. The adapter owns the watch set: each setDataBreakpoints
  replaces it.

Addresses use native PC units: bytes on PIC18, words on PIC16. Lines and columns
are one-based and source paths are native filesystem paths. Optimized code can
merge lines or inline calls; build with `-O0` to retain routine boundaries.

A memory view, disassembly requests and reverse execution are not advertised.
Unsupported requests return failed responses; unsupported source breakpoints are
unverified. The core still supports the GUI's editing/watchpoint/VCD features.

## Validation

`cargo test -p picsim-cli --bin basil-sim-dap` checks framing and malformed input.
`python3 tests/dap/run.py` compiles real `-g -O0` firmware and exercises complete
PIC18 and PIC16 sessions, including breakpoints, stack frames, variables,
step into/out, halt inspection, a rebuilt program, the notes, wrong launch settings,
pausing endless firmware, conditions, hit counts, log messages, arrays and registers. It needs
the sibling compiler's release binary; `--basil` and `--adapter` override paths.

`tests/vscode/smoke.js` also exercises the launcher in the actual VS Code
extension host on both cores. See `tests/vscode/README.md` for the isolated
editor invocation. This covers extension activation and editor-managed launch,
breakpoints set as a click sets them, stack/variables, registers, stepping, Restart after a build, a condition, a log message and
how fast Stop is.
