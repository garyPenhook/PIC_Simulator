# Basil PIC Simulator Debugger

Debug PIC16, PIC18 and dsPIC33 firmware in VS Code without hardware. BASIC and C programs run in the PicSim simulator, with
breakpoints, conditions and log messages, stepping, the call stack, typed variables, Watch, and every register of the part by
peripheral and bit.

## Setup

1. Install PicSim (a release, or build it from source). This extension uses its program `basil-sim-dap`.
2. Set `basilSim.adapterPath` in Settings to the full path of `basil-sim-dap`.
3. For `.bas` files install the *PIC BASIC* extension, or turn on `debug.allowBreakpointsEverywhere`. Otherwise VS Code does not
   let you click breakpoints into them.

## Start

Build with debug information (`basil -g -O0 --keep-vars main.bas`, `xc8-cc ... -g -O0 main.c -o main.elf` or
`cpic main.c --device 18F27Q10 -O0`) and add `.vscode/launch.json`:

```json
{
  "version": "0.2.0",
  "configurations": [{
    "name": "Debug in the simulator",
    "type": "basil-sim",
    "request": "launch",
    "program": "${workspaceFolder}/main.hex"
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

After a change, stop (**Shift+F5**) and start again (**F5**): Restart runs the program that is already loaded.

The full guide, with a first session, building before each start, expressions, registers and troubleshooting, is section 11 of the
[manual](https://github.com/garyPenhook/PIC_Simulator/blob/main/docs/MANUAL.md#11-debugging-in-vs-code).
