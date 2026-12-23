# Editor debugging with basil-sim-dap

Build with `cargo build --release --workspace`. `target/release/basil-sim-dap`
speaks the [Debug Adapter Protocol](https://microsoft.github.io/debug-adapter-protocol/specification)
over standard input/output using Content-Length framed UTF-8 JSON. Diagnostics go
to stderr. No TCP listener or external debugger is required.

## VS Code

Run `python3 scripts/package-vscode.py` to create
`target/basil-picsim-debug-0.1.2.vsix`, then use **Extensions: Install from VSIX**.
Set `basilSim.adapterPath` to the absolute path of `basil-sim-dap` in Settings.
The extension source is `tools/vscode-picsim`; it has no npm dependencies.

Compile firmware with debug information (`basil -g -O0 main.bas`). In the firmware
workspace, add `.vscode/launch.json`:

```json
{
  "version": "0.2.0",
  "configurations": [{
    "name": "Debug PIC firmware",
    "type": "basil-sim",
    "request": "launch",
    "program": "${workspaceFolder}/dist/main.hex",
    "device": "18F27Q10",
    "stopOnEntry": true
  }]
}
```

Use the actual HEX/ELF path produced by your build. An ELF loads its adjacent HEX,
or `dist/<stem>.hex`. Debug information loads from the ELF beside the HEX or one
folder above it. An optional `asm` names an assembly listing for additional
symbols; otherwise `<hex-stem>.S` is read when present. `stimulus` names a TOML
stimulus file. `devices` overrides the device-description directory, and `cwd`
resolves relative launch paths. Without `device`, a device-tagged ELF is required:
basil and XC8 ELFs for the PIC16/PIC18, and XC-DSC or basil ELFs for the dsPIC33CK64MC105
(`device` `DSPIC33CK64MC105` otherwise). An XC-DSC program built with `-g` gets C line
breakpoints, line stepping, variables (with the locals of each call) and data
breakpoints; see the manual, section 10. A C program built with cpic (PIC16, PIC18
or dsPIC33) gets C line breakpoints, stepping and typed variables with no extra options.

A program from a compiler that writes a COFF file (`prog.cof` beside the HEX) launches the same way: `program` names the HEX, `device`
may be left out when `prog.pbe` or the `LIST P =` line of `prog.asm` names the part, and the BASIC source is found where the COFF file
records it or by name beside it. See the manual, "Programs from another PIC BASIC compiler".

Launch stops at reset after configuration by default. Continue runs to a source
or instruction breakpoint, `__halt`, or a Sleep with no wake source. At `__halt`
the session stays stopped so you can inspect variables or restart. A firmware
`Terminate` loop remains a running loop if the compiler emits it separately from
`__halt`; Pause stops it. Run control yields every 256 instructions so Pause and
Disconnect remain responsive even for endless firmware loops.

## Registers

While the program is stopped, the Variables view has a **Registers** list under Locals and Globals. It holds the special function
registers of the part by peripheral (`ADC`, `I2C 1`, `Interrupts`, `Port B`, `Timer 1` ...), in alphabetical order:

```text
Registers
  I2C 1
    I2C1CON0 = 0xCC EN RSEN MDR MODE=4
      EN = 1
      ...
      MODE = 4 (0b100)
  Timer 1
    TMR1 = 0x130C (4876)
```

* A register shows its value in hex and the bit fields that are not 0. It opens into all of its fields. Registers in Watch open too.
* Registers that belong together are one line that opens into its bytes: `TMR1` holds `TMR1L` and `TMR1H`. For a 16-bit timer
  it shows the count the timer is at, also where `TMR1H` is only a buffer (`RD16` = 1). The name works in expressions as well: `TMR1 > 1000`.
* Reading has no side effects: a receive buffer keeps its byte.
* **Set Value** on a register or a field takes a decimal, `0x` or `0b` number (`true` and `false` too for a single bit). It writes as an
  instruction of the program would: only the bits that can be written change, and the peripheral reacts, so a write to a transmit
  buffer sends the byte. A field is written with the rest of its register as it reads, as `BSF` does; on `PORTB` that is what the pins
  read. Set latch bits in `LATB`. The two bytes of a register such as `TMR1` are written high byte first. The program counter cannot
  be set.
* **Break on Value Change** works on a register or a field, as on a variable.
* When the program has a variable of the same name (in any letter case), an expression means the variable. The register is then not
  offered for Watch, and is read here.
* The addresses that stand for indirect access (`INDF0`, `POSTINC0` ...) are not listed.

The groups come from the register names. On a Q41 the `CLC` and `DMA` lists show the unit that `CLCSELECT` or `DMASELECT` selects.

## Conditions, hit counts and log messages

Right-click a breakpoint and choose **Edit Breakpoint**, or right-click the margin and choose **Add Conditional
Breakpoint** or **Add Logpoint**.

* **Expression**: the program stops only when it is true, for example `count > 10 && mode == IDLE`, `pt.x = 5 And ready`
  or `PORTB.3 == 1`.
* **Hit Count**: which times count. `5` or `>=5` stops the fifth time and every later one, as the `hit` box of `pic-sim`
  does; `==5` only the fifth, `<=5` the first five, `<5` and `>5` likewise, `%5` every fifth. With a condition as well,
  only the times it is true are counted. The count starts again at Restart, and when you change the breakpoint; setting
  another breakpoint leaves it.
* **Log Message**: prints in the Debug Console and does not stop. An expression in braces is replaced by its value, and
  `,x` after it gives hex: `n is {n}, port {PORTB,x}`. Write `{{` and `}}` for the braces themselves. A condition or a
  hit count limits which times print.

A mistake, such as a name that does not exist, leaves the breakpoint unverified, and hovering over it shows the reason.
A condition that cannot be computed when it is reached (a division by zero, an index past the end) stops the program and
says why. A line step always ends on its line, whether or not the condition of a breakpoint there holds.

An expression can use:

* variables, members, elements and bits: `count`, `pt.x`, `sh.tag[i + 1]`, `flags.3`; the locals are those of the call
  that was reached. `name@file.c` picks a variable by its source file;
* registers and their fields: `PORTB`, `T1CON.ON`, `TMR1` for its two bytes (an enumerator of that name comes first); `pc` and `cycles`, unless the program has a variable of that name,
  which then goes first;
* numbers `10`, `0x1F`, `$1F`, `0b101`, `1.5`, `'c'`, `true`, `false`, and the names of an enumeration;
* the operators of C with their precedence (`+ - * / % << >> & | ^ ~ ! < <= > >= == != && ||` and parentheses), and the
  BASIC words `And`, `Or`, `Not`, `Xor`, `Mod`, with `=` and `<>` to compare.

Integers are computed exactly, without the wrap-around of the program's own types. A 4-byte `float` is compared in its own
precision, so `f == 0.1` holds after `f = 0.1`. `Not` turns a comparison or a single bit (`Not PORTB.3`) into its opposite
and inverts every bit of a larger number, as it does in the program: for a byte that is 0 or 1, write `ready = 0`. A pointer
is its address; `*p` is not supported. Nothing is assigned or called.

When a routine declares a name in several blocks (`for (int i ...)` twice), the block the breakpoint is in decides. XC8 does
not record where a block ends, so for a name declared again inside its own block the breakpoint says that it cannot tell.

## Supported requests

* Initialization, launch, configurationDone, threads, disconnect and terminate.
* Source breakpoints (exact executable lines; replacement per source file),
  instruction breakpoints (replacement as a set), loadedSources. Both take a
  condition, a hit count and a log message; see the next section.
* Continue, pause, stepIn, next, stepOut, restart; instruction granularity for
  stepIn and next. With no source table these two fall back to instruction stepping.
* Stack traces and scopes for live hardware-stack frames; globals, locals and
  parameters use the simulator's typed DWARF formatting and software-frame bases.
* The registers by peripheral, in a scope of their own (above); setVariable on a register or a bit field.
* A structure, union or array opens into its members or elements, in the Variables
  view and in Watch, as deep as it goes. A long array is sent in the pieces the editor
  asks for (`indexedVariables`, `start`, `count`).
* Evaluate an expression (below), `pc` or `cycles`: Watch, hover and the Debug Console.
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
  changing does not stop. A condition and a hit count work as below; the locals in a condition are those of the call you
  set it in, at the addresses they have then. The watch is on the address the variable has now, so it is
  not offered for a variable that has no live frame or that crosses a PIC16 memory bank. The adapter owns the watch set:
  each setDataBreakpoints replaces it.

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
step into/out, halt inspection, restart, pausing endless firmware, conditions, hit
counts, log messages, arrays and registers. It needs
the sibling compiler's release binary; `--basil` and `--adapter` override paths.

`tests/vscode/smoke.js` also exercises the launcher in the actual VS Code
extension host on both cores. See `tests/vscode/README.md` for the isolated
editor invocation. This covers extension activation and editor-managed launch,
breakpoints, stack/variables, registers, stepping, restart, a condition, a log message and disconnect.
