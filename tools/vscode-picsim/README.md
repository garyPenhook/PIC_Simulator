# Basil PIC Simulator Debugger

Debug PIC16, PIC18 and dsPIC33 firmware in VS Code without hardware. C and BASIC programs run in the PicSim simulator, with
breakpoints, conditions and log messages, stepping, the call stack, typed variables, Watch, and every register of the part by
peripheral and bit.

## Setup

1. Install PicSim (a release, or build it from source). This extension uses its program `basil-sim-dap`.
2. Set `basilSim.adapterPath` in Settings to the full path of `basil-sim-dap`.

## Start

Build with debug information and add `.vscode/launch.json`:

| Compiler | Command | `program` |
|---|---|---|
| MPLAB XC8 | `xc8-cc -mcpu=18F27Q10 -mdfp=<pack>/xc8 -gdwarf-3 -O0 main.c -o main.elf` | `main.elf` |
| cpic | `cpic main.c --device 18F27Q10 -O0` | `main.hex` |
| basil | `basil -g -O0 --keep-vars main.bas` | `main.hex` |

```json
{
  "version": "0.2.0",
  "configurations": [{
    "name": "Debug in the simulator",
    "type": "basil-sim",
    "request": "launch",
    "program": "${workspaceFolder}/main.elf"
  }]
}
```

Press **F5**. The program stops at the reset vector; press **F5** again to run to your breakpoint.

| Option | Meaning |
|---|---|
| `program` | HEX, ELF or COFF file (required) |
| `device` | The part, such as `18F27Q10`; needed only when the program does not name it |
| `stimulus` | TOML file with what happens on the pins, serial receivers and ADC |
| `stopOnEntry` | `false` runs straight to the first breakpoint |
| `preLaunchTask` | A task of `tasks.json` that builds the program first |

After a change press **Ctrl+Shift+F5** (Restart): it runs the `preLaunchTask` and starts the new program. What the simulator has to
say about the program, such as registers it does not model, is in the *Debug Console*.

The full guide, with a first session, building before each start, expressions, registers and troubleshooting, is section 11 of the
[manual](https://github.com/garyPenhook/PIC_Simulator/blob/main/docs/MANUAL.md#11-debugging-in-vs-code).
