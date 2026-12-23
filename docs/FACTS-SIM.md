# Simulator facts (`crates/picsim`)

Each rule the simulator relies on, with its source. Rules marked `[A#]` include assumptions requiring measurement against MDB or hardware. Earlier milestone sections retain historical test results; later extensions supersede their old coverage notes. `MANUAL.md` gives the current coverage table.

## PIC18 core (S1)

* Instruction encodings, flags affected and cycle counts: DS40002214G Table 45-2 (PDF pp.805-808). Cycles: 1; a
  taken skip adds the length in words of the skipped instruction (so 1-4); a taken branch, BRA, RCALL, CALL, GOTO,
  RETURN, RETFIE, RETLW, CALLW, MOVFF, LFSR, TBLRD, TBLWT take 2; MOVFFL takes 3.
* MOVFFL: source = word1<3:0>:word2<11:2>, destination = word2<1:0>:word3<11:0> (Table 45-2 field layout, read as
  most significant bits first) `[A1]`.
* LFSR literal: 14 bits (word1<3:0>:word2<9:0>) when FSRnH implements more than 4 bits (Q41), else 12 bits.
* When an instruction writes STATUS and also affects flags, the flags win (write happens first).
* A read-modify-write through `POSTINC/POSTDEC/PREINC/PLUSW` steps the FSR once (found by the `tests/exec` array
  programs, `addwf POSTINC0, f`).
* Access Bank: `f` below the length of `access_ram` maps to `access_ram.start + f`, above it to `access_sfr.start +
  (f - len)` (device file; matches the compiler's `Target`).
* The pack's `access` letters (`n r w c s -`) are **not decoded yet**: their meaning is not recorded in a data sheet
  here. Only the `implemented` mask is applied (unimplemented bits read 0 and ignore writes).
* Reset/configuration, EEPROM and program-flash writes are implemented; see their dedicated sections below. SFRs without a model act as latches and are listed at the end of a run.

## Interrupts and timers (S3)

Code: `crates/picsim/src/pic18.rs` (`irq_check`, `retfie`), `periph.rs` (Timer0/1/2). Cites are in the module comments.

* Sources are every PIRn/PIEn/IPRn triple of the part. `IPEN = 0`: GIE (and PEIE for PIR1 and up on the Q10; PIR0 is
  ungated `[A5]`; the Q41 has no PEIE) enables all, vector 0008h. `IPEN = 1`: high needs GIEH, low needs GIEH and GIEL,
  vectors 0008h/0018h. DS40002043F 15.1-15.3 p.193-194; DS40002214G 11.5-11.8.
* Q10 entry clears GIE/GIEH (GIEL for low) and saves W/STATUS/BSR in the fast stack; `RETFIE` sets GIE/GIEH, or GIEL
  when leaving a low handler (p.194). Q41 (`SHADCON` present) leaves GIE alone, tracks the level itself, saves
  W, STATUS, BSR, FSR0-2, PROD, PCLATH/U per level and `RETFIE 1` restores them (FACTS-18F-Q41.md section 4).
* Entry timing, measured against MDB: the vector is reached 3 cycles after the cycle the flag was set `[A4]`, and (Q10 and
  K22 core, `[A108]`) the instruction already fetched after the one that raised the flag runs first: the vector is at
  max(flag + 3, end of that instruction + 1) and the stacked address is the one after it. `isr_dual` (320 entries) and
  `bit_packed_isr` (200 entries) match MDB entry for entry; `isr_single` for its first 54 (see D-SIM-2, D-SIM-1).
* Timer0 8-bit compares TMR0L with the *live* TMR0H (a write right after the flag applies to the period that has just
  started; measured, MDB), period TMR0H+1 clocks; 16-bit buffers TMR0H. Timer1: FOSC/4 and FOSC, RD16 buffer.
  Timer2: free-running and software one-shot (MODE 00000 / 01000). Other clock sources, gates and hardware reset
  modes log a note and do not count/act (S4).
* Flag time agrees with MDB for software polling in all 12 probe variants (`[A1]`, `[A2]`).

### Known differences from MDB (the sim follows the data sheet)

* D-SIM-1: MDB loses part of the Timer0 prescaler count on a TMR0L *read* and on `movf T0CON0,f`. The data sheet
  clears the prescaler on writes only (DS40002043F 19.2.4 p.297), and `movf f,f` writes. Probe programs:
  `tests/hw/t0_*_sim.bas` (sim gives 402 / 401 / 500 / 401 for nowrite / readw / movf / tmr0l). `isr_single` differs by
  565 cycles because of it. Settle on silicon with the `_hw` flavours (results in EEPROM 0-1).
* D-SIM-2 (fixed in the sim): the Q10/K22 core took an interrupt right after the instruction that raised the flag and idled
  3 cycles, while MDB runs the instruction already fetched first (the PIC16 core already did, `[A108]`). Probes
  `tests/probe/gie_race1.S`, `t0_isr_entries.S` (single entries with the stacked address, and 40 consecutive entries with a
  mix of 1-cycle, taken 2-cycle, `movff` and skip instructions, prescaler 1:1 and 1:2, with and without a `TMR0H` rewrite
  in the handler): the vector cycle and the stacked address agree for every phase. Rule (pic18.rs `irq_defer`): a request
  raised while the program runs waits one instruction; vector = max(flag + 3, end of that instruction + 1). A request
  raised in the *last* cycle of `bcf INTCON,7` is not taken by it (MDB waits for the `bsf`; the earlier `[A6]` special
  case is gone), but a request raised in an earlier cycle of a multi-cycle instruction still is when the instruction
  that runs first clears GIE. Entry-by-entry against MDB: `bit_packed_isr` 200 of 200 and `isr_dual` 320 of 320 equal
  (before: `bit_packed_isr` diverged from entry 26, 14 cycles in total). Left over: 3 of 64 single-shot phases of the
  `bcf INTCON,7` race (`gie_race1.S`, e.g. PERIOD=2 NIN=1) have equal cycles and a stacked address one instruction
  later than MDB's.
* TMR0L read right after a TMR0H change in 8-bit mode differs by 1-2 counts.

## EUSART transmitter (S4, Q10 style)

Code: `periph.rs` (`Uart`), EUSART1 and EUSART2 (TXn/SPn/BAUDn names; the Q41 `Un*` UARTs are the next section).
DS40002043F ch.29 p.503-505.

* TXREG goes to the shift register at once when that is idle, else it is held until the Stop bit ends (29.1.1.2).
  TXIF = TXEN and nothing held (29.1.1.4); TRMT = shift register idle, read only (29.1.1.5). `RCIDL`/`ABDOVF` of
  BAUDnCON are read only and keep their value on writes.
* Character time in instruction cycles (Table 29-1): BRG16 = 1 and BRGH = 1: n+1 per bit; exactly one of them: 4(n+1);
  neither: 16(n+1); 10 bits, 11 with TX9. `[A6]` the held byte starts in the cycle the Stop bit ends.
  `[A7]` clearing TXEN abandons the shift register and a held byte; a TXREG write with TXEN = 0 is dropped.
  `[A8]` TXIF does not dip for a cycle after a write that goes straight to the shift register.
* `[A156]` Synchronous mode (SYNC = 1; DS40002043F 29.3 p.518-523, Table 29-1 p.511; the PIC16 and K22 EUSARTs share the model).
  Bit time is `n+1` instruction cycles for the 8-bit and 16-bit BRG, BRGH ignored; no Start or Stop bit, so a character is
  8 (9 with TX9/RX9) bit times. Master (CSRC = 1): TXREG/TSR/TXIF/TRMT as in asynchronous mode; SREN (one character) or
  CREN (continuous) starts the clocks, a character is complete at the trailing edge of its last clock, SREN clears itself
  when it ends with CREN clear, clearing both stops the clocks and drops a character in flight; OERR from SREN-only
  reception is cleared by reading RCREG (29.3.1.6). Data comes from byte stimuli (`[[uart]]`, `[[uart_device]]`). Slave
  (CSRC = 0): receives byte stimuli with CREN; a TXREG write waits for master clocks that are not modelled. Not modelled:
  the CK and DT pin waveforms and PPS routing in synchronous mode, an external clock on CK, slave operation in Sleep.
  A note is logged. Tests: `tests/pic16_uart.rs`. The Q41 UART has no synchronous mode.
* `basil-sim` prints the transmitted bytes as `tx1: ...` / `tx2: ...`; `Periph::tx` holds (EUSART, start cycle, byte).

### Receiver (DS40002043F 29.1.2 p.507-510, RCxSTA 29.6.4 p.529)

* Two-character FIFO. RCIF = SPEN and CREN and an unread character (read only, follows the FIFO). FERR and RX9D describe
  the top character, so they change when RCREG is read. A third complete character with the FIFO full sets OERR and is
  lost; while OERR is set nothing more is received. Clearing CREN clears OERR; clearing SPEN also empties the FIFO.
* RX9 + ADDEN: characters with the ninth bit 0 are dropped without RCIF. RCIDL (BAUDnCON bit 6) is 0 while a character
  is in flight. A character whose Start bit falls while the receiver is off is lost (the hardware waits for the next
  falling edge).
* `[A9]` A character enters the FIFO when the Stop bit has been sampled, half a bit time into it: Start + data bits +
  half a bit time after the falling edge (9.5 bit times for 8 data bits). Not measured on hardware.
* `[A10]` Reading RCREG with an empty FIFO returns the last character read again (data sheet silent).
* `[A11]` Clearing CREN keeps the characters already in the FIFO (29.1.2.5 says they can still be read) and abandons the
  one in flight.
* RCREG is read by the instruction against the state after the previous instruction (peripherals sync once per
  instruction), so a character that completes inside the reading instruction shows up one instruction later.
* Auto-baud (ABDEN) and break detection are not modelled. Byte stimuli drive the receiver directly;
  asynchronous pin reception and transmission are covered by `[A155]`.

## UART of the PIC18-Q41 (S4, `periph/quart.rs`)

DS40002214G ch.34 p.519-566 (module `DOS-03076_uart_protocol_0_v1`), UART1..UART3 by register name (`U1CON0`, ...);
register layouts from 34.20 p.547-565. Asynchronous modes only (MODE 0 8-bit, 1 7-bit, 2 odd and 3 even parity in the
9th bit, 4 address). LIN, DMX, DALI (MODE > 4), auto-baud, break, wake-up, flow control and checksum are not modelled; a
note is logged when a program turns one on.

* Bit time in instruction cycles (Table 34-2 p.540, Fosc/4 per cycle): BRGS = 1: `UxBRG + 1`; BRGS = 0: `4(UxBRG + 1)`.
  `UxBRG` takes a write only while ON = 0 (34.20.8 note 2). A character is Start + 7/8/9 data bits + Stop (STP: 1, 1.5,
  2, 2 bit times, Table 34-1 p.536).
* Transmitter (34.2.1 p.519-520, 34.10 p.536): a `UxTXB` write goes to the shift register at once when that is free, else
  waits in `UxTXB` and moves at the beginning of the previous character's Stop bit; the next Start bit follows the last
  Stop bit. TXBE = buffer empty, TXBF = full, TXWRE (sticky, software clears) = write into a full buffer. TXIF = ON and
  TXEN and buffer empty. TXMTIF = shift register empty and idle, read only. Data written with TXEN = 0 waits in the
  shift register. TXBE = 1 written flushes the buffer (and an inactive shift register); a character being shifted
  finishes. ON = 0 discards everything. Address mode: a write to `UxP1L` sends the byte with the 9th bit set.
* Receiver (34.2.2 p.522-524, 34.8.1, 34.9 p.536): two-character FIFO. The character is stored in the middle of the first
  Stop bit (second with STP = 10); STPMD = 1 stores it at the end of the last Stop bit. RXIF = FIFO not empty and not
  suppressed by FERIF with FERIE or PERIF with PERIE. FERIF/PERIF describe the top character (PERIF = parity error in
  MODE 2/3, the 9th bit in MODE 4). A character completing with the FIFO full is lost and sets RXFOIF, which stays until
  software clears it. RXBE = 1 written flushes the FIFO. UxEIF = any `UxERRIR` flag with its `UxERRIE` bit.
* The stimulus file feeds it like the EUSART: `[[uart]]` with `port` = the UART number; `nine = true` sends the 9th bit
  (bit 8 of each `data` value) for the parity and address modes. Transmitted bytes print as `tx1:` ... as before.
* `[A18]` UxTXIF follows a write at once. Figure 34-3 p.521 marks "1 TCY" on it, which may be a one-cycle dip (a dip
  would matter only to code polling TXIF straight after a write; `lib/serial` polls TXBF).
* `[A19]` Clearing TXEN lets the character being shifted finish and starts no further one; a held character is sent when
  TXEN is set again. A `UxTXB` write with ON = 0 is stored and ignored.
* `[A20]` ON = 0 resets TXMTIF to 1, the error flags and TXWRE to 0 and empties both buffers.
* `[A21]` A character whose Start bit falls while the receiver is off (ON, RXEN, unsupported MODE) is lost. With RXFOIF
  set: RUNOVF = 0 stops the receiver (the character is lost), RUNOVF = 1 receives it and discards it. RXIDL is low from
  the Start bit until the character is stored.
* `[A22]` An empty FIFO reads the last character again. Address mode stores every character (address matching is not
  modelled; errata DS80000901H 1.5.2 says not to use the mode).
* `[A23]` A `UxTXB` write into a full buffer is dropped. In MODE 1 the top bit is not sent.
* Hardware-owned bits: TXMTIF, FERIF and PERIF of `UxERRIR` ignore writes (they follow the state); the other flags take
  the written value (R/W/S), so software clears RXFOIF with a write of 0. A `bsf`/`bcf` on `UxFIFO` writes TXBE and RXBE
  back as read, so on an empty buffer it flushes (the data sheet's note on `UxFIFO` says the same).
* `lib_serial` (Q41) passes on `--engine sim` as before; `tests/sim/run.sh` adds the library receiving three bytes and a
  framing error (`serial_rx_q41`) and sending two bytes with `SerialFlush` (`serial_tx_q41`, sim only: MDB never
  drains the Q41 transmit buffer).

## ADC (S4, `periph/adc.rs`, shared by `Periph` and the PIC16 core)

The converter of the ADCC, PIC18F27/47Q10 (DS40002043F ch.33), then the Q41 and the PIC16 converters, then the computation unit they
share. A part without a sourced model gets a note ("the ADC of this part is not modelled").

* ADGO = 1 with ADON = 1 starts a conversion (33.2.1 p.551). It lasts ADPRE + ADACQ ADC clocks (0 = not included,
  33.7.9 p.575, 33.7.10 p.576) plus **11.5 TAD** (33.1.4 p.549; the lib comments say 12). TAD = 2(ADCLK+1) Fosc periods
  (Table 33-2 p.549), so a conversion takes ceil((ADCLK+1)(2(ADPRE+ADACQ)+23)/4) instruction cycles.
* On completion (33.2.2 p.551): ADRES = new code (10 bits; ADFM = 1 right justified, 0 left justified, zero filled, Figure
  33-3 p.551), ADGO cleared unless ADCONT = 1 (then the next conversion starts at once), ADIF set. Clearing ADGO or
  ADON terminates the conversion and ADRES keeps its value (33.2.3 p.552).
* Input: the `[[adc]]` value of the channel in ADPCH at the end of acquisition (latest entry whose `at` has passed; 0 when
  none), clamped to the resolution.
* `[A12]` the conversion starts in the cycle of the instruction that sets ADGO; `[A13]` ADGO written 1 with ADON = 0 reads 0
  and starts nothing; `[A14]` an ADCONT retrigger starts in the cycle the previous conversion ended.
* Not modelled (note or ignored): FRC clock (ADCS = 1; ADGO never clears, with a note), triggers (ADACT), ADCAP/guard/precharge
  polarity, the pin and ANSEL state.
* FVRCON: FVRRDY (read only) follows FVREN. `[A15]` at once; the data sheet gives only FVR04, a typical 25 us start-up
  (p.707), and the periph models do not know Fosc. A note is added when it is enabled.
* Tests: `crates/picsim/tests/adc.rs`, `lib_adc` and `lib_adin` on `--engine sim`.

### Q41 (PIC18F0x/1xQ41, DS40002214G ch.40)

Same ADCON0 bits (ON 7, CONT 6, CS 4, FM 2, GO 0; 40.7.1 p.735), ADCLK n -> TAD = 2(n+1) Fosc (40.7.6 p.740), ADIF set and
GO cleared on completion (40.2.2 p.720). Differences from the Q10:
* ADPRE and ADACQ are 13 bits (ADPREH/L, ADACQH/L) counted in **Fosc clocks, not ADC clocks** (40.7.9 p.744, 40.7.10 p.745);
  ADACQ = 0 with ADPRE != 0 means 8192 clocks. `[A18]` Fixed in 0.1.123: the library used to write ADACQ = 8 as "8 ADC clocks"
  (8 Fosc, 125 ns at 64 MHz, not 8 us); it now writes `ceil(FOSC * AcqUs / 1e6)` Fosc clocks on the Q41 and the PIC16F171xx
  (512 at 64 MHz for 8 us). The Q10 still counts ADC clocks.
* Conversion = 14 TAD + 2 TCY after acquisition (AD21 p.903, Fosc clock source); precharge + acquisition = (ADPRE + ADACQ)/4 cycles.
  `[A19]` AD21 is a "typ" design-guidance value; on the PIC16F132xx it reads 12 TAD + 2 TCY (DS40002686B AD21 p.611), and the model uses 12 there; the model takes the 2 TCY as extra to the 14 TAD and starts counting at GO.
* 12-bit result (FM = 1 right justified, FM = 0 shifted up four places, Figure 40-3 p.720); ADPCH is 8 bits (40.7.8 p.742).
* `[A20]` GO written 1 by the instruction that sets ON (ON was 0) is ignored (p.720 "will not be set in the same instruction").
* Same not-modelled list as the Q10 (ADCRC, ADACT, ADCP/CPRDY). Errata DS80000901H: 1.1.1 (ADC
  dead on LFINTOSC/SOSC with BOR and FVR off) is not modelled, 1.1.2 (double sample) gives a note.
* Tests: `q41_*` in `crates/picsim/tests/adc.rs`, `tests/exec_q41/lib_adc.bas` on the sim, `tests/sim/adc_q41.bas` (stimulus).

### PIC16 (`Pic16`: `sync_adc`, `adc_feed`, `tests/pic16_adc.rs`, `tests/sim/adc_p16.bas`)

Three converters, picked by `Adc::find` from the part name (the resolution is not in the device description: the 10-bit
PIC16F13145 and the 12-bit PIC16F17146 share a register layout and a module name). A write to ADCON0 syncs the ADC and starts
or stops it; a read of ADCON0, ADRESL/H or a PIRn register syncs it first; the end of every instruction does too. ADIF is raised
through `raise_flag`, so it is a request arriving while the program runs (`[A108]`). The stimulus is `[[adc]]` as on the PIC18
(`Stimulus::apply16`; checked before anything is applied).
* **ADCC, 12 bits, PIC16F17126/46** (DS40002343F ch.33 p.485-536): the Q41 model. ADPRE/ADACQ 13 bits in Fosc clocks (Table 33-8/33-9
  p.519-520, ACQ = 0 with PRE != 0 is 8192), 14 TAD + 2 TCY (AD21 p.635), TAD = 2(ADCLK+1) Fosc (33.5.6 p.515), GO not set by the
  instruction that turns ON on (33.2.1 p.494). ADCON0 resets to 02h: IC = 1, differential mode (33.5.1 p.509). **Differential mode**
  (IC = 1, ADNCH is the negative channel, 33.1.1 p.487, 33.5.9 p.518): the result is the code of the ADPCH channel minus that of
  the ADNCH channel in the format FM[1:0] selects: 00 left justified two's complement, 01 right justified two's complement (sign
  extended), 10 left sign/magnitude, 11 right sign/magnitude (33.1.7 p.491-492; the examples 0x8020 = -2 and -2046 on p.493 agree).
  `[A112]` The data sheet gives no transfer function, so the difference of the two codes is taken as it is and limited to the
  range of the format: -2047 .. 2046 in two's complement (Equation 33-4 p.493), +-2047 in sign/magnitude (Equation 33-3 p.492).
* **ADCC, 10 bits, PIC16F131xx** (DS40002519D ch.32 p.441-473): the same registers without IC, FM and ADNCH; the result is 10 bits
  (Figure 32-3 p.443: left justified it fills ADRES bits 15..6), timing as above (AD21 p.557, ADACQ Table 32-8 p.467).
* **ADCC, 10 bits, PIC16F18056/76** (DS40002325C ch.31): as the PIC16F131xx; 14 TAD + 2 TCY (AD21), ADPRE and ADACQ 13 bits in Fosc
  clocks, GO not set by the instruction that sets ON.
* **Simple 10-bit ADC, PIC16F152xx and PIC16F183xx** (DS40002195E ch.27 p.318-335, DS40001839E ch.22 p.236-250): ADCON0 = CHS<5:0>,
  GO (bit 1), ON (bit 0); ADCON1 = FM (bit 7), CS<2:0>; no ADCLK, ADPCH, ADPRE or ADACQ (the program waits the acquisition time),
  no continuous mode. TAD = 2, 4, 8, 16, 32, 64 Fosc for CS = 000, 100, 001, 101, 010, 110 (Table 27-1 p.320-321, Table 22-1 p.238);
  CS = x11 is ADCRC (not modelled: note, GO never clears). The input is the stimulus value of channel CHS at the cycle GO is set.
  GO is not set by the instruction that turns ON on (27.2.1 p.322, 22.2.1 p.240).
  `[A113]` **Conversion = 11.5 TAD.** The data sheets disagree: 22.1.4 p.237 says 12 TAD, AD22 (p.378 and p.430) 11 TAD typ. MDB on the
  PIC16F18346 clears GO at 11.5 TAD at every ADCS (`tests/probe/adc_simple_n.S`, first N with GO clear, edges at TAD = 0.5, 1, 2, 4, 8, 16
  cycles, 20 of 20 variants equal), which is also what the Q10 data sheet says of its ADC (33.1.4 p.549).
  `[A114]` **SLEEP:** the simple ADC aborts a running conversion unless the clock is ADCRC (27.2.3 p.323, 22.2.3 p.240 "turned off,
  ON remains set"): GO is cleared, ADRES and ADIF are left alone, a later GO converts again (not documented, not measured). The
  ADCC says only that the ADC runs in Sleep with ADCRC: a conversion in flight at SLEEP waits for the wake-up and continues (as on the
  Q10, `Periph::thaw`), with a note.
* **Not modelled:** ADCRC, ADACT triggers, ADCAP, guard rings, a partial result when GO is cleared mid-conversion (33.5.1 note 2 says ADRES gets "the results up to this
  point"; here ADRES keeps its value).
* FVRCON on the PIC16 core: FVRRDY (bit 6, read only) follows FVREN (bit 7) at once, `[A15]` (PIC16F17126/46 37.2 p.569: set when the
  circuits are stable; no time given); on the PIC16F152xx it is always 1 (DS40002195E 26.3.1 p.316 note 2). Both equal MDB
  (`tests/probe/fvr_rdy.S` on 16F17146, 16F13145, 16F15244, 16F18346).
* D-SIM-6: MDB does not finish an ADC conversion on the PIC16F17146 (`tests/probe/adc_conv.S`: GO is still set after 10 million cycles, with the Fosc or the ADCRC clock, single-ended or differential),
  so the ADCC timing has no MDB check; the Q41 model it is built on is the data sheet's. On the PIC16F15244 MDB's conversion takes
  5.5 cycles whatever ADCS says (`adc_simple_n.S`), the simulator follows Table 27-1. `lib_adc` itself converts nothing and gives MDB's
  variables and cycle counts on 16F17146, 16F13145, 16F15244 and 16F18346 (`--engine both`).
* D-SIM-7: the PIC16F183xx data sheet says FVRRDY is always 1 (Register 16-1 p.180 note 1) but also lists the bit as R-q/q; MDB follows
  FVREN there, the simulator does too.
* Tests: `crates/picsim/tests/pic16_adc.rs` (conversion times, formats, differential mode, continuous mode, interrupt, simple ADC on
  four parts, Sleep, FVR), `tests/sim/adc_p16.bas` (Basil `ADin` on 16F17146 with the Q41's stimulus file: 2748, 0, 291).

### Computation unit (`Comp` in `periph/adc.rs`, all ADCC parts)

DS40002043F 33.5 and 33.7 (Q10), DS40002214G 40.5 (Q41), DS40002343F 33.4 (171xx), DS40002519D 32.4 (131xx), DS40002686B 32.4 (132xx),
DS40002325C 31.4 (18056/76). The simple ADC and the K22 have none.
* At the end of a conversion: ADPREV takes the old ADRES (PSIS = 1: the old ADFLTR), ADRES the result; ADIF and MATH are set.
* MD: 0 basic (ADACC and ADCNT unchanged), 1 accumulate, 2 average, 3 burst average (ADACC += result), 4 low-pass filter
  (ADACC += result - ADACC / 2^CRS). ADFLTR = ADACC / 2^CRS; ADCNT stops at 255. ADACC and ADCNT are cleared by ACLR (reads 0), in average
  mode by a trigger that finds ADCNT >= ADRPT, in burst average mode by the trigger; a burst repeats by itself until ADCNT = ADRPT.
* ADERR by CALC: 0 ADRES - ADPREV, 1 ADRES - ADSTPT, 2 ADRES - ADFLTR, 4 ADPREV - ADFLTR, 5 ADFLTR - ADSTPT, on the Q10 also 6 ADRES and
  7 ADFLTR. With DSEN = 1 codes 1 and 2 use ADRES - ADPREV in the place of ADRES.
* The signed threshold test is made after every computation in modes 0 and 1, otherwise once ADCNT >= ADRPT: UTHR, LTHR, and ADTIF by TMD.
  With CONT = 1, SOI = 1 a threshold interrupt ends the continuous conversions.
* DSEN = 1: two conversions make one computation, on S2 - S1. Without CONT the second one needs its own trigger; STAT = 100 between them
  (the Q10 has no such code), and MATH cannot be cleared there. AOV and MATH are cleared by writing 0; the rest of ADSTAT is read only.
* `[A181]` The unit works on right justified values whatever FM selects ("writes to ADRES are always right justified", DS40002325C 31.1.6;
  the format does not affect ADACC, 31.4.3); FM only sets how ADRES and ADPREV read. A value the program writes to a register of the unit is
  taken as right justified.
* `[A182]` ADACC is signed in the text, yet AOV is defined as above 2^18 - 1 = 262143 (Q10: 16 bits, 65535), and 64 samples of 12 bits
  need that range. So single-ended samples add without a sign, differential and double samples with one. AOV is also set when ADFLTR or ADERR
  does not fit a signed 16-bit number ("ADACC or ADFLTR or ADERR registers have overflowed", DS40002343F 33.5.5; the Q10 names only ADACC and ADERR).
  A pair overflows by the sum after both samples. The first sample of a pair is subtracted from ADACC when it ends, the second added; ADCNT, ADFLTR and ADERR change
  after the second.
* `[A183]` An overflow raises ADTIF ("if AOV is set, a threshold interrupt is signaled", 31.4.7) unless TMD = 0. The clear at a trigger clears
  AOV as ACLR does; ACLR acts at once.
* `[A184]` TMD = 011 excludes the limits, as the register description has it and MDB does; the text of 31.4.7 says "inclusive". A reserved CALC
  leaves ADERR as it is, a reserved MD acts as basic mode, each with a note.
* Errata: DS80000832 1.4.2 (Q10: burst average with ADDSEN = 1, ADCONT = 0 does not count past 1) gives a note; the model counts.
  DS80000901H 1.1.2 (PIC18F06/16Q41 up to A6) and DS80001009E 1.1.1 (PIC16F17126/46 B0): with ADPRE = 0 and ADACQ = 0 the second sample of a pair
  gets the maximum acquisition time; a note, the model adds none.
* D-SIM-20 (decided: the sim follows the data sheets, MDB differs; silicon not measured), found with `scripts/adc_diff.py` on the Q10, the Q41 and the PIC16F13145 and 18056:
  MDB shifts ADFLTR left instead of right, tests thresholds without a sign, counts ADCNT in basic mode, never clears ADACC and ADCNT in the
  average and burst modes, treats every double sample as a computation with ADPREV = ADRES, gives 0 for the Q10's CALC 6 and 7, computes on
  left justified values with FM = 0, makes 12-bit codes on the 10-bit Q10, and on the 18056 shows ADRES = 0 after the first
  conversion of a program (its ADERR and the next ADPREV have the code). The script leaves those out (`compared`; `--all` shows them) and
  checks the rest: ADRES, ADPREV, the sums, the low-pass recurrence, ADCNT, ADERR for CALC 0 and 1, UTHR/LTHR and ADTIF.
* Tests: `crates/picsim/tests/adc_compute.rs` (PIC18F27Q10, 16Q41, PIC16F17146, 13145, 13245, 18056).

## Ports and pins (S4)

* `PORTx` read gives the pin levels, a write goes to `LATx` (DS40002043F ch.17: the pin is read, the latch written). An
  output pin (TRISx = 0) shows its latch; an input pin shows what the stimulus drives, 0 when its ANSELx bit is set
  (digital input buffer off). A read-modify-write on PORTx therefore reads the pins and writes the latch, as on the part.
  `[A16]` An input nobody drives reads 0 unless WPUx or a board pull-up raises it; explicit low stimulus overrides
  pull-ups. WPUx is disabled for outputs; K22 also requires INTCON2.nRBPU clear. ODCONx makes a high output
  release and a low output sink, after selecting LATx or a modelled peripheral PPS source. ANSEL masks digital
  readback, while the board sees physical levels. Input thresholds and pull-up resistance are not modelled.
* Timer1 GVAL (T1GCON bit 2): the gate source after GPOL, for the pin source (T1GATE = 0, pin chosen by T1GPPS, reset
  RB5 on the Q10). `[A17]` MDB reads GVAL = 0 while GE = 0 and the polarity-adjusted pin level while GE = 1, whatever
  GTM, GSPM, GGO and ON are (probed on all combinations on a low pin); the data sheet says GVAL is unaffected by GE
  (DS40002043F 20.14.2 p.318). The model follows MDB. Other gate sources read as low, with a note.
* Timer1/3/5 gate `[A103]` (DS40002043F 20.7 pp.309-313, Table 20-3, source table 20-4 p.310; Q41: DS40002214G 25.7, Table 25-5
  p.378): with GE the timer counts only while the gate source, after GPOL, is active; a closed gate holds the count and
  (assumed, not in the data sheet) the prescaler. GTM: the gate is a flip-flop that toggles on the rising edge. GSPM:
  counting starts at the first rising edge after GGO is set and stops at the next falling edge, which clears GGO (also
  cleared with GSPM). TMRxGIF is set on a falling edge of the gate, also with GE = 0; in single-pulse mode only for the
  counted pulse. GVAL itself reads the plain source level (see above). Counting in Sleep uses the same plan.
  * Sources modelled: the T*GPPS pin (GSS = 0) and the CCP, PWM (Q10), comparator and CLC outputs. They are followed through
    the span since the last look: stimulus steps for a pin, the log of PPS output source changes (`sig_log`, kept back to
    the oldest timer look) for the others. A change on cycle t is seen by clock ticks on cycle t and later (a source edge
    in tick q of cycle c counts from cycle c+1 unless q = 0). A timer gated by an output source is advanced after the
    CCP/PWM/comparator edges of the span have been made, so that it sees them in the span they fall in.
  * A change that software makes to the pin (LATx, TRISx, ANSELx, RxyPPS, or the PORTx write) is synced up to the write
    and seen from the next cycle (`Special::Sync`, only while a Timer1-type timer is ON or has GE set). A write to
    TxGATE or TxGPPS ends the span first and is not an edge of the gate; so is a write to TxGCON (a GPOL change).
  * Not modelled (the timer counts regardless, with a note): the timer overflow and post-scaled outputs (the data sheet gives
    no pulse width), ZCD, NCO, SMT and the Q41 PWM as gate sources. A gate pin driven by a peripheral through RxyPPS is read
    at the level of the end of the span, not time-resolved. With the timer OFF and GE = 0 a pin change is not synced, so
    TMRxGIF sees it at the next look, one cycle after the span starts.
  Tests: `timer1_*gate*` in `crates/picsim/tests/pins.rs`.

## Stimulus file (`crates/picsim/src/stimulus.rs`, `basil-sim --stim FILE`)

TOML; `[[uart]]` entries (`port`, `at`, `bytes` or `data`, `bit`, `gap`, `nine`, `bad_stop`), `[[adc]]` entries (`channel`, `value`, `at`), `[[pin]]` entries (`port` letter, `bit`, `level`, `at`), `[[port]]` entries (`port`, `value`, `mask`, `at`) and `[[bounce]]` entries (`pin`, `level`, `at`, `bounces`, `period` or `[min, max]`, `seed`); documented at the
top of `stimulus.rs`. Characters of one entry go out back to back; entries follow each other on the line. `at` is an
instruction cycle, `bit` the sender's bit time in instruction cycles (default: the receiver's own rate at the time the
character starts). `at`, `bit` and `gap` are capped at 2^32 cycles (larger values are a parse error). The stimulus is kept
and applied again after `Machine::reset()`. A `[[bounce]]` entry is expanded when the file is parsed into `1 + 2 x bounces` ordinary pin changes (the cores see nothing new); the intervals of a range come from SplitMix64 seeded by `seed` and depend on nothing else, so the train is the same on every run and after any reset. It is a user-supplied waveform, not a model of a contact: no datasheet value is assumed and the levels are clean logic levels. At a cycle a `[[pin]]`/`[[port]]` entry also changes, that entry wins (`Stimulus::parse` puts the bounce changes first). Two `[[bounce]]` trains on one pin that overlap in time are an error, and a bounce pin the part lacks is an error when the stimulus is applied. Tests: `stimulus.rs` unit tests, `a_bouncing_pin_*` in `tests/ioc.rs` and `tests/pic16_ioc.rs`, `a_bounce_*` in `tests/ioc.rs`, `cargo test --release -p picsim`, `tests/sim/run.sh` (a Basil program reading from it).

## Configuration words (S3)

Decoded by `crates/picsim/src/config.rs` from the bytes the hex puts at the `[[config]]` addresses; a byte the image
lacks keeps the register's unprogrammed default (0xFF). `basil-sim --config` prints the fields and the SFRs below.

* `RSTOSC` sets the reset values of `OSCCON1` (NOSC, NDIV), `OSCCON2` (COSC, CDIV) and `OSCFRQ`. Q10: DS40002043F
  Table 5-1 p.53; Q41: DS40002214G Table 12-1 p.175. 111 = EXTOSC, 110 = HFINTOSC 4 MHz / 4, 101 = LFINTOSC,
  100 = SOSC, 010 = EXTOSC + 4xPLL (OSCFRQ 4 MHz). **At 000 the tables differ**: NOSC/COSC = 110 with OSCFRQ 64 MHz on the
  Q10, NOSC/COSC = 000 with OSCFRQ 64 MHz on the Q41. 011 and 001 are reserved and change nothing.
* `WDTCON0` resets to PS = `WDTCPS` (01011 when `WDTCPS` = 11111), SEN = 0: DS40002043F 10.8.1 p.102, DS40002214G
  15.7.1 p.240. `WDTCON1` resets to WINDOW = `WDTCWS` and CS = `WDTCCS` (000 when `WDTCCS` = 111): DS40002043F 10.8.2
  p.103, DS40002214G 15.7.2 p.241.
* `MVECEN` = 1 on the Q41 (vector table, DS40002214G CONFIG3 p.46) is simulated, see `[A126]`.
* `WDTE` selects the simulated watchdog mode on Q10 and Q41; time-outs, window violations and Sleep wake-up use the shared WWDT model (see `[A88]`-`[A93]`).
* `LVP`, `STVREN`, `XINST`, code protection and write protection have no effect in the simulator.
* Not yet applied: `FEXTOSC`/`CSWEN` (`OSCCON1` is writable regardless of `CSWEN`), the OSCSTAT ready bits.

## Status (differential)

`scripts/exec-test.py --engine sim` (no MDB involved; the `' expect:` lines are the oracle):

* `lib_timer_hw` passes since the pin model (GVAL), with MDB's cycle count.
* Not yet run: `--engine both` (cycle counts against MDB), PIC16 parts (S2).

## Data EEPROM of the Q10 (S5, `periph/nvm.rs`, DS40002043F ch.12)

* Read: NVMADRU:H:L then RD; NVMDATL holds the byte on the next instruction; works with NVMEN clear (12.3.1 p.157, 12.5.1 p.162).
* Write: NVMCON2 = 55h, AAh, then WR = 1, only with NVMEN set; erase-before-write; the CPU keeps running; hardware clears
  WR and sets NVMIF (PIR7.5) when done (12.1.2 p.147, 12.3.2 p.158). Clearing NVMEN afterwards does not stop it.
* A write to an invalid address clears WR and sets NVMERR (12.3.4 p.159). NVMCON2 reads zero (12.5.3 p.164).
* Time: MEM24 10 ms typ, 11 ms max (39.3.5 p.697). `[A30]` typical, counted in instruction cycles at the board's `fosc_mhz`
  when the write starts (160 000 at the default 64 MHz). `[A31]` unlock tracking ignores instructions between the writes.
  `[A32]` not modelled: PFM read/write, sector operations, WRTD write protect, EEPROM content across power-on reset.
* Errata DS80000832G 1.6.1 (NVMERR stays set across Resets) is not modelled; the search of the errata found no other NVM item.

## Data EEPROM of the Q41 (S5, `periph/nvmq.rs`, DS40002214G ch.10)

* NVMCON1.NVMCMD picks the operation, NVMCON0.GO starts it (Table 10-1 p.87-88). Read 000 and read with post increment 001 need
  no unlock and set no NVMIF; the byte is in NVMDATL on the next instruction (10.4.1 p.101). Write 011 / write with post
  increment 100 need NVMLOCK = 55h, AAh before GO, erase first, let the CPU run, and on completion clear GO and set NVMIF
  (PIR0.4) (10.2 p.88, 10.4.2 p.102-103).
* While GO is set, writes to the NVM registers are blocked and GO cannot be cleared by software (10.1 p.88).
* WRERR (NVMCON1.7): a write while locked, to an unimplemented area, or a page operation on the DFM sets it and the GO attempt
  fails (10.5.2 p.106, 10.4.5 p.104). Software can clear it but not set it. NVMLOCK reads zero (10.5.3 p.107).
* Time: MEM24 gives 11 ms maximum and no typical value (48.3.5 p.895). `[A33]` 10 ms, counted at `fosc_mhz` as in A30.
  `[A34]` post increment adds 1 on the DFM, at completion for writes (the data sheet does not say when). `[A35]` unlock tracking
  ignores instructions between the writes. `[A36]` not modelled: PFM and page operations, WRTn protection, WRERR after a Reset
  during a write, blocking of NVMADR/NVMDAT writes while GO is set.
* Errata DS80000901H: the search found no NVM item. `exec_q41/lib_eeprom` passes (30439 cycles, not yet compared with MDB).

## Data EEPROM of the PIC16F171xx / PIC16F180x6 / PIC16F183xx (S5, `periph/nvm16.rs`, DS40002343F 15.2, DS40001839E ch.11)

* Array: 256 bytes at NVMADR = 7000h-70FFh with NVMREGS (NVMCON1.6) = 1; the PIC16F13145 and PIC16F152xx families have none
  (`memory.eeprom.size = 0`: no model). The hex image's EEPROM words (word `memory.eeprom.start`, F000h) are the initial content; a
  power-on reset (`Machine16::reset`) restores them. NVMADRH bit 7 is unimplemented and reads 1 on the 183xx (Register 11-4 p.137): an
  that bit keeps its reset value through writes and MCLR resets (`Pic16::ones`; only NVMADRH uses it: the device files give TRISA and VREGCON of some 183xx parts a 1 in an unimplemented bit too, not checked against the data sheets).
* Read (15.2.2.1 p.168, 11.4.1 p.124): RD = 1 loads NVMDATL on the next instruction and RD clears; only NVMDATL is loaded; WREN is not
  needed. On the 183xx a read outside Table 11-3 clears NVMDATH:NVMDATL (11.4.7 p.134). FSR reads of 7000h-70FFh take one extra
  cycle on both layouts (DS40002343F 9.6.4 p.58, DS40001839E 4.5.3 p.62); the 17146 returned 0 for them before.
* Write (15.2.2.4 p.172, 11.4.3 p.127): NVMREGS and WREN set, address, NVMDATL, NVMCON2 = 55h, AAh, WR = 1; the byte is erased first;
  hardware clears WR and sets NVMIF (PIR1.0 on the 171xx and 180x6, PIR2.4 on the 183xx). WR cannot be cleared by software while
  the write runs. NVMCON2 reads zero (write only). WRERR (NVMCON1.3) is set when WR is set for a write-protected address
  (WRTD = 0, 171xx; 15.2.2.5 p.172) and when a Reset interrupts the write (Register 11-5 p.138); software clears it.
* 183xx: CPU execution continues in parallel during the write (11.4.3 p.127); MEM24 4.0 ms typical, 5.0 maximum (Table 35-5 p.419).
  171xx: the general sentence of 15.2.2.2 p.169 says the processor stalls until the operation is complete; MEM24 11 ms maximum, no
  typical (44.3.5 p.627).
* `[A115]` Times 4 ms (183xx, the typical value) and 11 ms (171xx, the maximum), counted in instruction cycles at the
  board's `fosc_mhz` when the write starts, like `[A30]`. The 171xx stall is the general sentence applied to the DFM; its DFM text does not say. PIC16F18056/76:
  DS40002325C is not in the document set; the 171xx behaviour is assumed (same text in the library's header).
* `[A116]` Unlock: 55h then AAh to NVMCON2, then the next NVMCON1 write; instructions in between are not checked and any other NVMCON2
  value or NVMCON1 write restarts it. A WR written without the unlock or with WREN clear is ignored and WRERR is not set.
* `[A117]` The write keeps running in Sleep and sets NVMIF (the sleeping loop syncs it each cycle). A Reset drops a write in progress,
  the byte keeps its old content, WRERR is set. Data and address are those at the start of the write.
* `[A118]` Not modelled (with a note): program flash, User ID, configuration and device ID reads/writes (a read leaves NVMDAT alone
  on the 171xx), FREE/LWLO, write protection but WRTD, WRERR set again by every later Reset until a write succeeds (errata
  DS80000666H 4.2, DS80000667E 1.2.2, DS80000668L 4.2; `lib/eeprom.bas` does not depend on it), voltage limits.
* Tests: `tests/pic16_nvm.rs`; `Basic_Compiler/tests/exec_p16` and `exec_p183` `lib_eeprom` pass with `--engine sim` on 16F17146
  (33914 cycles), 16F18056, 16F18326 and 16F18346 (12902 cycles). MDB does not model the durations (D-SIM-3).
* `[A119]` PIC16 program flash self-write (`periph/nvm16.rs`; PIC16F13145, 152xx, 171xx, 180x6, 183xx; DS40002343F 15.1.2 p.156-162, DS40001839E 11.4):
  row = 32 words of 14 bits, erase 3FFFh; word read through RD (NVMREGS = 0); FREE erase and the 32 write latches (LWLO = 1 loads one, LWLO = 0 loads
  one and programs the row, then the latches are 3FFFh again); the CPU stalls 2 ms (at `fosc_mhz`) for an erase or a row write (2 ms typical for the erase,
  Figure 15-3 p.160; the write time is assumed the same), then NVMIF is set; a latch load takes no time and sets no NVMIF. The array changes at the
  start of the stall. An erase leaves the latches alone (p.159; the Important box p.162 disagrees; the library is safe either way). 0 -> 1 in a write
  ANDs, with a note. Not modelled: flash beyond the program memory (ignored with a note), WRTn, User ID and configuration writes.
  `lib_flashwrite` passes (`--engine sim`) on 16F17146 (29555 cycles), 16F13145, 16F15244, 16F18326, 16F18346 and, with the exec_p16 test, 16F18056; `tests/pic16_nvm.rs`.
* `[A120]` PIC16 ports (`pic16.rs` `port_levels`; DS40002343F ch.16 p.179-185, DS40001839E ch.12): a read of PORTx gives the pins, a write goes to LATx
  (16.2, 16.14.1: so BSF / INCF on PORTx read the pins and write the result to the latch). An output pin shows its latch, an input shows what `[[pin]]` /
  `[[port]]` drive (`[A16]`: 0 when nobody does), an analog pin (ANSELx = 1) reads 0 (12.2.8 p.142). The MCLR pin (RA3; RE3 on the PIC16F180x6) is always an
  input, has no analog function, reads 1 while MCLRE = 1 (DS40002343F 16.13 p.182, DS40002195E p.130, DS40002519D p.168, DS40001839E Register 12-1 note 2)
  and follows the stimulus with MCLRE = 0; its TRIS bit reads 1 and is read only where it exists (DS40002195E 16.14.3 p.133, DS40001839E Register 12-2 U-1),
  and 0 where the part has none (PIC16F131xx, PIC16F171xx), as does its LAT bit. `LVP` is not looked at for the MCLR pin. WPUx and ODCONx are modelled by `[A147]`. Not modelled: INLVLx,
  SLRCONx, the I2C pad registers, the CLKIN / CLKOUT / SOSC pin functions the oscillator configuration gives some pins (priority 1 of 16.12 p.182). IOC and INT are covered by `[A125]`. `tests/probe/port_rw.S` agrees with MDB on 16F17146, 16F13145, 16F18346 and 16F18056; on 16F15244 only PORTA bit 5 differs
  (D-SIM-9).
* `[A121]` PPS on the PIC16 core. The selection registers (xxxPPS, RxyPPS) keep their value; the input registers decode as PORT field bits 5:3 (A = 0 ...)
  and PIN bits 2:0 in the 6-bit layout and the 5-bit layout of the PIC16F183xx alike (DS40002343F Register 18-1, DS40001839E Register 13-1:
  10011 = RC3), `Pic16::pps_input` gives the level of the pin one selects for the peripherals that will read pins. PPSLOCK: the lock and unlock sequences are
  55h then AAh written to PPSLOCK, then a write whose bit 0 sets or clears PPSLOCKED (DS40002343F 18.5, DS40001839E 13.4); with the bit set every write to a PPS
  selection register is ignored (Register 18-3), a write to PPSLOCK without the sequence is ignored. The data sheets do not say what breaks a sequence; the
  model counts consecutive writes to PPSLOCK only (55h, AAh, the bit write; 55h again restarts; anything else starts over) and does not look at other instructions
  between them. PPS1WAY = 1 (the unprogrammed value): PPSLOCKED cannot be cleared once set, until a Reset (18.5.1 p.204, DS40001839E 13.5). PPSLOCKED is cleared by every
  Reset (18.7 p.204; DS40001839E Register 13-3 gives 0/0). Selections stay across a non-POR Reset (the MCLR column of the description). An unsupported RxyPPS source is noted and the pin shows its latch. CCP/PWM, CLB and asynchronous EUSART sources drive pins (`[A128]`, `[A137]`, `[A147]`, `[A153]`); CWG, comparator and CLC sources remain unsupported. Code 0 is LATxy in DS40002343F Table 18-2 and the reset value on every part, though DS40001839E Register 13-2 calls it reserved.
* D-SIM-8: MDB does not model the PPS lock (`tests/probe/pps_lock.S`, 16F17146, `--engine` compare): a write to a PPS selection register works while
  PPSLOCKED = 1; PPS1WAY is ignored (the unlock after a lock succeeds with the bit set); PPSLOCKED is set by 55h, any value, AAh, BSF and by 55h, MOVWF to another
  register, AAh, BSF, and by AAh, 55h, AAh, BSF; and 55h, AAh, MOVWF 1, BCF, BSF leaves it clear. Only a write of 1 without any sequence is ignored, as in the model.
  The simulator follows the data sheets (A121); a program that works in MDB only because of this fails here, as it would on the part.
* `[A122]` Board on the PIC16 core: `[[led]]` and bit-banged `[[oled]]` (`bus = "gpio"`) work as on the PIC18 (`periph/board.rs`, shared through `PinView`; tests `tests/pic16_board.rs`). A pin without a TRISx bit and the MCLR pin count as inputs. An OLED on a hardware I2C bus is served by the MSSP in I2C host mode (`[A124]`). A board pin must exist on the part (the 20-pin PIC16F17146 has RB4-RB7 only).
* `[A123]` Debug information on the PIC16 core: addresses in the ELF are word addresses (the assembler writes `DW_LNE_set_address` with 2 address bytes and a minimum instruction length of 1; the PIC18 tools write 4 bytes and 2), so `lines.rs` reads the address size from the first `set_address` of each line program. `Machine16::line_step` steps by BASIC line like `Machine::line_step`, with the return-stack depth as the call depth. The fixture `tests/data/p16lines.elf` is hand-written assembly with `#line` directives: `basil -g` writes no line or variable information for the enhanced mid-range core yet (it prints a warning), so Source, Variables and the call stack show nothing for a compiled PIC16 program until the compiler does.
* `[A124]` MSSP on the PIC16 core: the module of the PIC18-Q10 (`periph/mssp.rs`, SPI and I2C host modes, same rules and timings `[A45]`-`[A50]`) on a plain register array. SSPxIF is raised through `raise_flag`; a Sleep delays the steps in flight; a Reset drops them. A hardware-bus `[[oled]]` answers only when SSPxCLKPPS/SSPxDATPPS name its pins and the RxyPPS of both pins hold the SCL1/SDA1 output codes: 1Bh/1Ch on the PIC16F171xx and PIC16F131xx (DS40002343F Table 18-2 p.202, DS40002519D p.188), 07h/08h on the PIC16F152xx, 15h/16h on the PIC16F180x6, 18h/19h on the PIC16F183xx (as recorded in `lib/i2c.bas` of the compiler). Pin levels of the hardware bus are not modelled (no pull-up or open-drain on the pins); only the bytes on the bus are. The clients of the stimulus file attach to it as on the PIC18 (`[[spi]]`, `[[i2c]]`, tests `tests/pic16_bus.rs`); without a `[[spi]]` entry an SPI host receives 00h, whatever level SDI has.
* `[A180]` The pin log of a PIC16 (`Pic16::pin_log`, the `pins:` line of `basil-sim`) holds the changes of the pins a modelled peripheral drives through RxyPPS while they are outputs, and the change when a peripheral gets or gives up its pin; a pin that follows LATx is not in it. Times are the cycle the driver changes times 4 (the PIC18 log has the Fosc period). A PORTx read sees the change a cycle later, as for every output. The MSSP lines are left out because the model has no waveform for them.
* `[A125]` Interrupt-on-change and the INT pin on the PIC16 core (`Pic16::ioc_scan`; DS40002343F 17.7.1-17.7.2 p.196-197, 12.7-12.8 p.113; the other PIC16 data sheets have the same registers). After every step the resolved pin changes (`[A147]`, including `[[pin]]` and `[[port]]`) since the last look are examined, in Sleep too; a pin whose IOCxP bit is set and rises, or whose IOCxN bit is set and falls, sets its IOCxF bit whatever IOCIE says; IOCIF in PIR0 follows the IOCxF registers (read only: a software write is undone at the next step). INTF is set by the edge INTEDG selects (1 rising) on the pin of INTPPS, whatever INTE says. A pending flag with its enable wakes the part through the generic rule (PIE & PIR, `[A93]`-style, no PEIE needed). With MCLRE = 1 or LVP = 1 the MCLR pin has no IOC (Register 17.7.1 note). Program and peripheral edges are included by `[A147]`. Not modelled: an edge that arrives while IOCxF is being cleared. `sleep_dead` is false while the stimulus still has a pin change to make. Tests: `tests/pic16_ioc.rs` (16F17146, 16F18346).
* `[A126]` The watchdog on the PIC16 core (`Pic16::wdt_*`, the timing model of `periph/wdt.rs`, shared with the Q10 `[A88]`-`[A93]`). Two layouts: the windowed WWDT (PIC16F131xx, PIC16F171xx; WDTCON0/1, WDTPSL/H, WDTTMR; DS40002343F ch.14 p.144-153, same registers as the Q10) and the single-register WDT (PIC16F152xx DS40002195E 14.6.1 p.105; PIC16F183xx DS40001839E Register 10-1 p.121; PIC16F180x6: the device file only, no data sheet on disk). Modes by WDTE and SEN (Table 14-1 p.146), period 2^(PS+5) clocks of 31 kHz, PS 19..31 minimum, WDTCPS/WDTCWS/WDTCCS fix PS, WINDOW, CS and make them read only; the reset values of WDTCON0/1 come from the configuration words (`wdt_reset_regs`, after every Reset: PS and WINDOW are `q`). Cleared by a Reset, a valid CLRWDT, entering and leaving Sleep, being off, any write to WDTCON/WDTCON0/WDTCON1 (14.5 p.147, DS40002195E 14.4 p.104). A time-out awake is a Reset: TO = 0, PD unchanged, PCON0.RWDT = 0 (Table 10-4 p.76); a CLRWDT in a closed window, or one not armed by a read of WDTCON0, is a window violation: only WDTWV = 0 (`[A91]`, `[A90]`). A time-out in Sleep (WDTE = 3, or 1 with SEN) is no Reset: PC + 1, TO = PD = 0; the single-register WDT also clears RWDT (DS40002195E 14.5 p.104), the windowed one leaves PCON0 alone (Table 10-4 "WDT Wake-up from Sleep" `uuuu uuuu`, although 14.6 p.147 says RWDT "indicates" the reset: the table wins as in `[A91]`). Open: **WDTCON of the PIC16F152xx is `0` in its register table (DS40002195E p.105) but 14.3 p.104 and the "(Reset value)" tag say 2 s (PS = 01011): the model resets it to 01011 (D-SIM-10).** The time base is the board's `fosc_mhz` (64 MHz until set) as for the Q10, so a PIC16 part clocked at 32 MHz needs `fosc_mhz = 32`. WDTCS values EXTOSC/SOSC/reserved run from LFINTOSC with a note. A Sleep with the watchdog counting jumps to the time-out (or the next stimulus change; a UART still receiving is stepped by cycles) instead of stepping every cycle. An erased WDTE field is 11 (always on): programs built without configuration words now reset after 2 s of simulated time and a SLEEP they never wake is no longer "dead". Tests: `tests/pic16_wdt.rs` (16F17146, 16F13145, 16F15244, 16F18346, 16F18056).
* `[A127]` Timer0 and Timer1/3/5 on their clock and gate pins on the PIC16 core (`Pic16::sync_t0`, `sync_t1`, `t1_ticks`; as the Q10 `[A102]`). Timer0 CS = 000 counts the rising edges of the T0CKIPPS pin, CS = 001 the falling ones (DS40002343F 22.5.2 p.248, DS40002195E 19.5.2 p.159, DS40002519D 21.5.2 p.229, DS40001839E Register 26-4 p.281); Timer1/3/5 count the rising edges of TxCKIPPS for TxCLK CS = 00000 (DS40002343F Table 23-4 p.264; DS40002195E 20.11.3 p.174; DS40002519D 22.12.3 p.245) or, on the PIC16F183xx, TMRxCS = 10 with TxSOSC = 0 (DS40001839E Register 27-1 p.293). Pin changes include the resolved internal changes of `[A147]`; an edge counts on the cycle it falls on, the synchroniser (ASYNC = 0, SYNC = 0) adds no delay, and the flag is set when the step that contains the edge ends. Timer1 gate: with GE = 1, the gate source the pin (TxGATE GSS = 0, or TxGSS<1:0> = 00 on the PIC16F183xx), GTM = GSPM = 0, the timer counts, whatever its clock, only while the TxGPPS pin is at the GPOL level (DS40002343F 23.13.2 p.262, 23.7 p.256-257); toggle, single-pulse and the other gate sources hold the count with a note, as before. TxGVAL is not updated. In Sleep: Timer0 with ASYNC = 1 and Timer1 with SYNC = 1 on their pin go on counting and an enabled flag wakes the part (22.4 p.246, 23.5 p.255); with ASYNC = 0 / SYNC = 0 they halt. Not modelled: an edge made by the program or a peripheral, the Timer1 rule that a falling edge precedes the first counted rising one (Q10 `[A102]`), the other clock sources (HFINTOSC, LFINTOSC, SOSC, ...). Tests: `tests/pic16_timer_pins.rs` (16F17146, 16F18346).
* `[A128]` CCP1-CCP4 on the PIC16 core (`periph/ccp16.rs`; `Pic16::t1_count`, `pwm_apply`, `sync_captures`, `write_ccp_con`; tests `tests/pic16_ccp.rs`, `tests/xc8_ccp.rs`, the unit tests of `ccp16.rs`).
* `[A129]` STATUS TO and PD on the PIC18 core (`Pic18::status_ro`; DS40002214G 7.7.7 p.40, DS40002043F 11.8.5 p.131): read only (a write keeps them), 1 after a power-on reset and set by every CLRWDT, also with the watchdog off; a CLRWDT that is a window violation sets them before the reset, which leaves them (`[A91]`). The bits are found by field name, TO/PD or nTO/nPD, in the fields or the legacy list. The PIC18F16Q41 pack gives STATUS as `-xxxxxxx` (read as 0), so before this TO = PD = 0 at power-up and `Basic_Compiler/tests/exec/lib_system.bas` read a watchdog wake-up after `SysClearWakeFlags` (MDB: 0). Restoring a saved STATUS (fast return, vectored context) still writes TO and PD from the copy. Test `tests/status_to_pd.rs`.
  The module is the Q10's (A61-A63) on the registers of DS40002343F 27.5.1-27.5.3 p.335-337 and 28.1.1 p.340 (CCPxCON: EN 7, OUT 5 read only, FMT 4, MODE 3:0; CCPxCAP: CTS; CCPRxL/H; CCPTMRS(0), two bits a CCP, 01 = Timer1/Timer2,
  10 = Timer3/Timer4, 00 and 11 reserved), DS40002519D 24.5.1 p.279, DS40002195E 22.5.1 p.208 (no CCPTMRS: Timer1/Timer2) and DS40001839E Register 29-1 p.309. The pin is the one whose RxyPPS holds the CCP's output code while its TRIS bit is
  clear (DS40002343F 18.3 p.201, 27.3.1 p.329): CCP1/2 = 09h/0Ah on the PIC16F131xx and 171xx (Table 18-2 p.202, DS40002519D p.188), 01h/02h on the 152xx (p.148), 0Ch-0Fh on the 183xx (Register 13-2 p.163); the PIC16F180x6 has no data
  sheet here and its CCPs are noted as not modelled. PORTx and the board see the output (the pin overlay in `port_levels_at`); OUT follows the output latch. CCPxCON = 0 or EN = 0 forces the latch low (27.3.1) and clears the capture
  prescaler (27.2.4 p.328). Capture: every edge / falling / rising / 4th / 16th rising edge of the CCPxPPS pin (CTS = 0) copies TMR1 at the edge's own cycle and sets CCPxIF; edges are not watched in Sleep (27.2.5: Timer1 is
  stopped on Fosc/4). Compare: MODE 1000 sets, 1001 clears, 0010 and 0001 toggle the latch, 1010/1011 only set the flag (A63), 0001 and 1011 also clear TMR1 without TMR1IF (27.3 p.328). PWM: duty = CCPRxH:L aligned by FMT (27.4.5 p.332,
  Figure 27-5 p.333), taken at the period end, a duty of 0 never sets the pin, a pulse as long as the period leaves it set (27.4.6 p.333); Timer2 must count Fosc/4 and run free (27.4.1 p.330), other modes are noted and give no PWM;
  Sleep: Timer2 and the pin stand still and the pulse goes on after the wake-up (27.4.7 p.334; `Pic16::park_timers` shifts the pulse's end).
  Where the equations and MDB differ the model follows MDB (`tests/probe/ccp_cmp.S`, `ccp_seq.S`, `ccp_pwm_seq.S`, run with `tools/probe.py`; 17146, 13145, 15244 and 18346 agree, the OUT bit of CCP1CON is the observed signal):
  compare matches on the Timer1 clock after TMR1 reached CCPR (CCPR = 0 matches on the first clock; the flag cycle agrees with MDB for CCPR = 0, 1, 20-23, 300); after a match of MODE 0001/1011 TMR1 is 1, not 0 (the readings run
  1 .. CCPR, a period of CCPR clocks; the first period from 0 is CCPR + 1); PWM: the pin is set at the first cycle of the last Timer2 count, 2^sh - 1 cycles before TMR2 goes from T2PR to 0 (one more on the older Timer2 of the 183xx), and
  stays set for ceil(duty / 4) + 1 Timer2 counts, one count being 2^sh cycles for a 1:2^sh prescaler (the equation's duty * Tosc * prescale is shorter by about one count). Duty 57 or more of a 1:1 timer with T2PR = 15 keeps the pin set.
  Known mismatches with MDB: PR below 2 on the 183xx Timer2 with a prescaler (`tests/probe/ccp_pwm_seq.S`, `SH=1 PR=1`); see D-SIM-11 for the other two.
* D-SIM-11: MDB and the CCP outputs of the PIC16F17146 (`tests/probe/ccp_cmp.S`, `ccp_pwm_seq.S`). A read of PORTA does not show a CCP output (RA0PPS = 09h, TRISA0 = 0: PORTA bit 0 reads 0 although OUT in CCP1CON is 1 and the data sheet says a pin
  that is an output reads its level, 16.2 p.179); the model shows it. CCP1IF in PWM mode reads 1 in MDB at once and again after every clear, whatever Timer2 does; the model sets it when the pulse ends (the Q10's A62: the data sheet only
  lists "Set CCPxIF: yes" for MODE 11xx, Table 27-5 p.335). A program that polls CCPxIF in PWM mode is not meaningful on either.
* D-SIM-9: on the PIC16F15244 with the default (unprogrammed) configuration, MDB reads PORTA bit 5 as 0 with TRISA = 0 and LATA = 0FFh (`port_rw.S`, byte 27h
  is 1Fh in MDB, 3Fh in the model); the other four parts read 1. The cause is not known; the 17146 has the same default configuration (FEXTOSC = ECH) and reads 1, so it is not simply the oscillator pin (not modelled, A120). The model follows the data sheet: an output pin reads its latch (16.2).
* D-SIM-10: PIC16F152xx `WDTCON` is 0 at reset in its register table (DS40002195E 14.6.1 p.105) but 14.3 p.104 and the "(Reset value)" tag on PS = 01011 say the default period is two seconds. The model follows the text (PS = 01011); MDB has not been asked (`tests/probe/` has no WDT probe yet). If MDB resets PS to 0, a 15xxx program that enables the watchdog and never touches `WDTCON` times out after 1 ms, not 2 s.

## Program flash self-write (S5, `periph/flash.rs`, `nvm.rs`, `nvmq.rs`, `Pic18::tblwt`)

Q10, DS40002043F 12.1 p.142-156; Q41, DS40002214G 10.3 p.88-98.

* Sector (Q10) or page (Q41) = 128 words = 256 bytes, selected by NVMADR[21:8]; NVMADR holds the byte address (Table 12-2 p.142,
  10.3.1 p.89). The holding registers / buffer RAM are the 256-byte GPR bank after the last GPR bank (12.1 p.142; Table 10-2 p.92):
  bank 13 on the 18F27Q10, bank 9/13/21 on the Fx4/Fx5/Fx6Q41. The device files mark it `system`, which is where the model reads it.
* `TBLWT` writes TABLAT to the holding register / buffer byte TBLPTR[7:0] selects, not to flash; the pointer moves as for `TBLRD`
  (12.1.4 p.151, 10.3.10.5 p.99). The sector/page read fills the holding bytes; the sector/page write programs from them.
* Q10 control bits and unlock pairs (Table 12-4 p.147): WR 55h/AAh, SECWR DDh/22h, SECER CCh/33h, SECRD BBh/44h. They are gated by
  NVMEN, RD is not (12.1.4.5 p.156); an unlock for one operation does not enable another. Q41: NVMCMD 000/001 read, 010 page read,
  011/100 word write, 101 page write, 110 page erase, unlock NVMLOCK 55h/AAh (Table 10-1 p.87-88).
* The CPU stalls until a PFM erase or write ends; the control bit/GO is clear when it resumes and NVMIF is set. Reads and table writes
  set no NVMIF. An invalid address sets NVMERR (Q10) or WRERR (Q41) and the operation does not happen.
* Q10 times, typical (39.3.5 p.697): word write 50 us, sector write 6 ms, sector erase 10 ms. Q41 gives maxima only (48.3.6 p.896):
  word write 75 us, page write 10 ms, page erase 11 ms.
* `[A37]` the Q10 sector read takes no time. `[A38]` the Q41 uses its maxima. `[A39]` a Q41 page read takes no time and post increment adds 2
  to NVMADR on the PFM. `[A40]` flash programming only clears bits: a write ANDs into what is there, with a note when it would need 0 -> 1.
  All times are converted to instruction cycles at the board's `fosc_mhz` when the operation starts (A30/A33).
* Not modelled: write protection (WRTn), User ID and configuration space (such operations are ignored with a note), NVMERR/WRERR after
  a Reset during a write. Errata DS80000832G 1.9.1 (the first instruction after a self-write instruction may not execute; the library adds
  two NOPs, p.7) is not modelled either, so code without the NOPs would run on the simulator and fail on silicon.
* Results: `exec/lib_flashwrite` (18F27Q10, 28046 cycles) and `exec_q41/lib_flashwrite` (18F16Q41, 34286 cycles) pass on the sim; neither
  is compared with MDB. `tests/exec/lib_flashwrite.bas` in Basic_Compiler was changed: with flash reads modelled R3 is 1 as on hardware
  and the sector path is exercised by a second update (R5, R6).

### NVM against MDB (`exec-test.py --engine both`)

* D-SIM-3: MDB does not model self-write durations. `lib_eeprom` takes 426 cycles (Q10) / 451 (Q41) in MDB against 30414 / 30439 in the
  sim; `exec_q41/lib_flashwrite` 2061 against 34286. The `' expect:` values of those three agree on both engines; only the cycle count
  differs, by the write waits (MDB completes a write at once). `--engine both` therefore reports FAIL for NVM programs on cycles alone.
* D-SIM-4: `exec/lib_flashwrite` (Q10) fails in MDB itself (`FW_R3` 0 not 1, `FW_TA` 86 not 18, `FW_ER` 16 not 0): MDB does not model the
  program flash reads and the self-write the way the data sheet describes, so the sim (which passes) cannot be checked against it there.
* Not compared: write times against hardware (the `[A30]`-`[A38]` times stay data sheet maxima), errata 1.9.1.


## SPI of the PIC18-Q41 (S5, `periph/spi.rs`, DS40002214G ch.35)

Host mode only; the outside world is a byte-level client from `[[spi]]` in the stimulus file (`data`, `fill`, `port`); the bytes the host
sends are printed by `basil-sim` as `spiN: ...`. Chip select (SS_out, SSET), SS_in, PPS routing and client mode are not modelled.

* Sourced: transfer conditions by TXR/RXR and BMODE (Table 35-1 p.575), counter and TWIDTH (35.7.6-7 p.594-595), SCK = clock / (2 (BAUD + 1))
  (Eq. 35-1 p.579), start delay at least half a baud period unless FST (35.3.6.3 p.581), registers locked while EN = 1 (35.2.1 p.571), flags
  SPIxRXIF / SPIxTXIF / SPIxIF (35.6 p.586), STATUS and INTF bits (35.7.8, 35.7.12 p.596, 600).
* `[A40]` both FIFOs are two bytes deep (Figure 35-3 shows occupancy up to 2; the depth is not stated).
* `[A41]` a byte leaves the TxFIFO and enters the RxFIFO when its transfer ends.
* `[A42]` only CLKSEL = 0 (FOSC) is modelled; start delay `ceil((BAUD + 3) / 4)` cycles (1 with FST), no gap between back-to-back bytes,
  a byte of w bits takes `ceil(w (BAUD + 1) / 2)` cycles.
* `[A43]` bytes narrower than 8 bits use the low w bits; SDIP inverts the client's reply; LSBF and CKP/CKE/SMP do not change the data.
* `[A44]` a TXB write with EN = 0 is dropped.
* Tests: `crates/picsim/tests/spi.rs`; `tests/sim/spi_q41.bas` runs the library `Spi` module against a client.

## MSSP of the PIC18-Q10 (S5, `periph/mssp.rs`, DS40002043F ch.28)

SPI host and I2C host, and the 7-bit and 10-bit I2C client modes (SSPM = 0110, 1110, 0111, 1111) against an external `[[i2c_host]]` (`[A160]`-`[A168]`), and the SPI
client modes (SSPM = 0100, 0101) against an external `[[spi_host]]` (`[A194]`-`[A197]`). The firmware controlled I2C host (SSPM = 1011) and multi-master
bus collisions are not modelled (a note is printed for the mode; BCLxIF is never set). Pin waveforms, PPS/TRIS routing and SPI pin reception are covered by `[A155]`.
The existing byte-level host engine still runs once SSPEN is set. The outside world comes
from the stimulus file: `[[spi]]` (same as the Q41 SPI: `port` = MSSP number, `data`, `fill`) answers each exchanged byte, and `[[i2c]]`
(`port`, `address` 7-bit, `data`, `fill` default FFh; several entries make several clients) are clients on the bus. `basil-sim` prints
`spiN: ...` (bytes sent) and `i2cN: S 50W 10 Sr 50R CA FE! P`: 7-bit address with R/W, `!` after a byte nobody acknowledged (address or
write) or after a byte the host answered with NACK; `S`, `Sr`, `P` are the conditions. The bus has pull-ups: an address nobody owns is
NACKed and a read from nobody gives FFh.

* Sourced: SPI starts on the SSPxBUF write, a write while shifting is dropped with WCOL, BF and SSPxIF at the end, a read of SSPxBUF clears
  BF (28.2 p.444-445); clocks FOSC/4, /16, /64, FOSC/(4 (SSPxADD + 1)) (SSPxCON1 p.494, Eq. 28-1 p.489); I2C no queuing (28.6 p.474-475),
  Start / Repeated start / Stop / Acknowledge sequences (28.6.4-28.6.9 p.476-482), transmit BF / ACKSTAT / SSPxIF (28.6.6 p.477-478), receive
  RCEN / BF / SSPOV (28.6.7 p.479-480), S and P cleared by a disabled module (28.6 p.474), STAT.R/W = transmit in progress (p.492).
* `[A45]` the SPI transfer starts in the cycle of the write and takes 8 bit times (1, 4, 16 or SSPxADD + 1 cycles a bit); TMR2 / 2 as
  clock runs as FOSC/4 with a note.
* `[A46]` I2C TBRG = (SSPxADD + 1) / 2 cycles (BRG at FOSC/2, Fig. 28-40 p.489), sequences of k TBRG rounded up: Start 2 (S at 1), Repeated
  start 3 (S at 2), Stop 3 (P at 2), byte sent 18 (BF clears at 16, ACKSTAT at 17), byte received 16, Acknowledge 2. The data sheet gives the
  steps, not the counts.
* `[A47]` several SSPxCON2 enable bits written at once: the lowest of SEN, RSEN, PEN, RCEN, ACKEN starts, the others are dropped.
* `[A48]` the first overflow (BF set, SSPOV clear, BOEN = 0) still updates SSPxBUF and sets SSPOV; the data sheet says SSPxBUF is updated
  only while SSPOV is clear.
* `[A49]` a client acknowledges its address and every byte written to it; clearing SSPEN or changing SSPM aborts the running operation and
  clears BF, S, P, R/W (WCOL and SSPOV stay). WCOL and SSPOV are set by hardware only; software writes can clear them. A rejected SSPxBUF
  write (WCOL) leaves SSPxBUF unchanged. Two `[[i2c]]` clients with the same address on one port are a stimulus error.
* `[A50]` an SSPxBUF write with SSPEN = 0 only fills the buffer.
* `[A51]` Q41 I2C host (`periph/i2cq.rs`, DS40002214G ch.36): a TXB write with TXBE = 1 clears TXBE at once; the first write starts the Start
  after the bus free time; the address moves to the shift register one SCL period after the Start (SCIF set, MMA = 1). SCL period =
  5 (4 with FME) x (BAUD + 1) cycles; I2CxCLK other than FOSC/4 logs a note and runs as FOSC/4.
* `[A52]` at the 8th edge of a transmitted byte with TXBE = 1 and I2CxCNT != 0 the host sets MDR and stretches until TXB is written.
* `[A53]` with a count but nothing in TXB at the 9th edge (the count was written after the 8th) the host sets MDR and waits for TXB, as at the
  8th. Sourced (36.3.12 p.616, 36.5.11 note 2 p.684, Figure 36-37): at the 9th edge, that of the address too, I2CxCNT = 0 sets CNTIF and ends the
  transfer (Stop, or MDR with RSEN = 1), whatever is in TXB; otherwise the byte in TXB moves on and the count goes down.
* `[A54]` a NACK from the client sets NACKIF and ACKSTAT; RSEN = 0 stops by itself, RSEN = 1 sets MDR and waits.
* `[A55]` a TXB write (ABD = 1) or S = 1 (ABD = 0) at the MDR pause issues the Restart; RSCIF one SCL period later, the address moves to the shift register two periods later.
* `[A56]` host receive: RXB/RXBF/count at the 8th edge, MDR stall at the 7th edge of the next byte while RXBF = 1; the 9th clock sends ACKDT
  (count != 0) or ACKCNT (count 0); a NACK before the count ends is a Stop; the host's own NACK sets NACKIF.
* `[A57]` P = 1 while MMA = 1 stops within one SCL period and clears MDR.
* `[A58]` EN = 0 resets the state machine (count kept); on EN = 1 SCIF and PCIF are set 3 cycles later (errata); BFRE = 8, 16, 32 or 64
  prescaled clocks (BFRET, 36.5.3 p.673) after the enable or a Stop.
* `[A59]` TXB written with TXBE = 0 sets TXWE and NACKIF and is dropped; RXB read with RXBF = 0 sets RXRE and NACKIF and returns the old byte.
* `[A60]` TXB written with EN = 0 or in a mode that is not modelled only fills TXB. The host with 10-bit addressing, the multi-host modes, bus time-out, collisions and
  clock stretching by a client are not modelled. The R bit does not follow an address the host mode sends (36.5.4 note 1).
* Q41 I2C host, address buffers (36.3.8 p.612, 36.4.2 p.643, 36.4.2.3 p.648, 36.4.2.5 p.650, 36.4.2.7 p.652-656): with ABD = 0 the address comes
  from I2CxADB1, a TXB write is always data, and software sets S: the Start after BFRE, or the Restart at its pause. With ABD = 1 the
  address comes from TXB, whose write sets S, and software writes to S are ignored. S reads 1 until the condition is out.
  ACNT = 1 (36.3.12.1 p.617): the first byte after the address, sent or received, goes to I2CxCNTL too; a count of 0 at the 9th edge of the address sets
  CNTIF without ending the transfer, and the first byte received is answered with ACKDT.
  * `[A198]` S = 1 while a Stop goes out is kept, and the Start follows after BFRE (the text has S wait for BFRE); with ABD = 1 a byte written to TXB meanwhile
    starts the next transfer or is lost, by the clock of `[A199]`. S = 1 at any other
    time while the host runs, but for the pause for a Restart, does nothing and is not kept; a Start that S asked for is not taken back by S = 0 or CLRBF; a byte that was not sent (address refused, count 0) stays in TXB; the byte ACNT loads leaves I2CxCNTH alone and is not counted, as for
    the client (`[A191]`). With ACNT = 1 and neither a count nor a byte in TXB at the 9th edge of the address nothing holds SCL (MDR needs a count), so the
    transfer ends.
  * Notes: S written with ABD = 1 or in the middle of a transfer; TXB written during a Stop with ABD = 1; TXB written with ABD = 0 while idle and no S within 100 SCL periods; the end of an ACNT transfer for want of a byte; I2CxBTOC selecting a clock.
    Checked with an XC8 program (write, Restart and read, counted block) against a memory client; not compared with MDB, and with silicon only for `[A199]`.
  * `[A199]` the pause for a Restart. **Measured on a PIC18F16Q41** (Curiosity Nano, 64 and 16 MHz, SCL 100 kHz, ABD = 1, MCP9808, 2026-12-23); 36.5.1 p.669 has RSEN looked at
    only at the 9th falling edge. RSEN = 0 at the pause ends the transfer with a Stop, with I2CxCNT = 0 and = 2 alike: MDR falls, then MMA, then PCIF is set, and later BFRE. An
    address written before the next edge of the I2C clock (BAUD + 1 clocks of FOSC/4, here 2 us) still gets its Restart. Of 16 transfers in different phases the Stop came in 4 with
    0.56 us between the two writes, 6 with 0.81, 8 with 1.06, 10 with 1.31, 12 with 1.56, 14 with 1.81 and in all from 2.06 us on; never both. With the address first and RSEN = 0
    0 to 140 us after it the Restart came in all of 512 transfers. The Restart sets RSCIF and not PCIF. With RSEN = 0 by then MMA reads 0 from RSCIF until S is cleared, with
    RSEN = 1 it stays 1. D follows the bytes the host sends and receives (36.5.4 p.674), at the 8th falling edge.
    An address that comes after the Stop began: in its first 2 clocks (4 us) it is kept and the Start follows when the bus is free; from there until MMA falls, 3.5 clocks into the
    Stop, it stays in TXB and nothing starts, not even later; after that it starts the next transfer as on an idle bus. 80 gaps from 0.7 to 81 us, 16 transfers each: the
    simulator has the same number of Restarts, new Starts and lost addresses for every one of them; the new Start comes up to 2.4 us later on the part.
    That MMA reads 1 until the Start when the address was kept fits three diagnostic builds of 2026-12-15 (PCIF interrupt with MMA = 1, BFRE = 0, count 2), which cannot be built
    again with the same timing. Assumed: the clock runs on from the 9th edge, S = 1 (ABD = 0) at the pause counts like the address, and every Stop has these times, also one after a
    NACK, after the last byte or by P. A program that clears RSEN at the pause, or writes TXB during a Stop, gets a note.
    Drivers, 100 reads of the MCP9808 each, board / simulator: interrupts with the address first 100 / 100 good; interrupts with RSEN first fail in both with the same registers in the
    Stop interrupt (PIR 05, STAT0 88, STAT1 00, CON0 84, count 2); a polling driver with RSEN first 2 / 0 good in one build. In another build of it the address follows after 3 us, in
    the first 2 clocks of the Stop: it reads the sensor in both, by a Stop and a new Start.
  * `[A200]` pins (21.4 p.324, Table 21-1 note 1 p.323, 36.3.2 p.605, 36.5.4 p.674): SCL and SDA each need one pin that I2CxSCLPPS / I2CxSDAPPS and RxyPPS (0x21, 0x22) both select; else no
    client hears the host and its address gets a NACK. BFRE needs both lines high: an analog pin (reads 0) or a line held low, by a `[[pin]]` or by LATx on a pin without the
    module, keeps the Start waiting, and it goes out the bus free time after both are high; a host whose bus stays low for 100 SCL periods gets a note. BFRET and BAUD count as they are when the time ends. The bus has pull-ups for the module, not for PORTx. Levels are not looked at during a transfer. ODCONx = 0 and
    TRISx = 1 only give a note: 36.3.2 asks for open-drain outputs with TRISx clear, 21.3 p.323 has the I2C module override TRISx.
  * `[A201]` the client modes hear a Start, Restart or Stop, and set its flag, when the pins are set up so at that moment; they take part in a transfer when they heard its Start or Restart.
  * `[A202]` RxyI2C (19.14.9 p.313): PU other than 00 pulls the pin up, whatever WPUxy is, also on an open-drain output. SLEW and TH are electrical and do nothing here; SLEW = 10 and PU = 11 with
    FME = 0 are reserved and give a note (the table has a two-bit FME, I2CxCON2 of this part one bit).
  * D-SIM-22: after a Reset DS40002214G (Table 3-1 p.13, Table 21-1 p.322) has SCL1 on RC0 and SDA1 on RC1 of the 14-pin parts; Microchip's device file (PIC18F-Q_DFP 1.31.492,
    PIC18F06Q41.PIC) resets I2C1SCLPPS to 0x11 (RC1) and I2C1SDAPPS to 0x10 (RC0). The simulator has the values of the device file; a program should write both registers. Not measured.
* Q41 I2C client modes (`periph/i2cq/client.rs`; DS40002214G 36.4.1 p.622-642, Figures 36-9, 36-10, 36-13 to 36-22, registers 36.5; `tests/i2cq_client.rs`): MODE 000 (four 7-bit
  addresses), 001 (two, masked), 010 (two 10-bit addresses) and 011 (one, masked), against the byte-level `[[i2c_host]]` script (`port` = I2C module). The edges have their times, but
  nothing is put on the pins.
  * 7th falling SCL edge: RXBF = 1 holds SCL until RXB is read; with ABD = 1 also for a 10-bit low byte while the high byte is unread. 8th falling edge: a matching address sets SMA, R and
    ADRIF and goes to ADB0 / ADB1 (ABD = 0) or RXB (ABD = 1); a data byte goes to RXB, sets WRIF and D and counts. ADRIE / WRIE hold SCL until the program clears CSTR, TXBE = 1
    with a count until TXB is written.
  * 9th clock: ACKDT, or ACKCNT for data with a count of 0; a NACK while TXWE, RXRE, TXU or RXO is set. Then ACKTIF, CNTIF for a count of 0, NACKIF for a NACK; ACKTIE holds SCL
    after an ACK. Start, Restart and Stop set SCIF, RSCIF and PCIF; the last two clear SMA. Every reason to hold SCL has to be answered (I2CxCON0 note 3).
  * `[A188]` SMA stays set after a NACK until the Stop or Restart (Figures 36-13, 36-16, 36-22, I2CxSTAT0; step 12 of 36.4.1.3.1 has the NACK clear it), but the module takes and sends
    nothing more until then. ACKTIE does not hold SCL after a NACK (text and I2CxPIE note 2; Figure 36-15 does).
  * `[A189]` I2CxRXIF stays until RXB is read or CLRBF, also after the Stop. I2CxTXIF needs SMA, TXBE and a count, as the text says, so it is also set while the client receives.
  * `[A190]` ABD = 1 with RXB still full at an address: nothing holds SCL yet (SMA = 0), so the address is lost with RXO and a NACK.
  * `[A191]` a byte lost by RXO still counts and sets WRIF. With CSD = 0 and a count of 0 an empty TXB sends FFh without TXU. ACNT loads the byte into I2CxCNTL (I2CxCNTH stays) and does
    not count it.
  * `[A192]` 10 bits: the pair (ADR0/1 or ADR2/3) whose high byte matched has to match the low byte; the read after a Restart needs the same pair, and any other address forgets it.
    CNTIF is not set by the high byte with R/W = 0 (SMA is still 0).
  * `[A193]` EN = 0 or another MODE drops the transfer, SCL and SMA; the script goes on with its next operation when the client is on again.
  * Notes: no `[[i2c_host]]`; I2CxBTOC selecting a clock; CSD set between a Start and the 8th SCL edge, which holds SCL for good on the part (DS80000901 1.3.5). Wake-up from Sleep is
    not modelled: the host waits. Not compared with MDB or silicon.
* I2C client mode of the Q10 MSSP (DS40002043F 28.5 p.456-474, `periph/mssp.rs`, tests `tests/mssp.rs` `client_*`): sourced rules are in the module
  header (address match under SSPxMSK on A[7:1], BF / R/W / D/A, SSPOV and BOEN, SEN stretch, read address clears CKP, WCOL, AHEN / DHEN with ACKTIM,
  Start/Stop interrupts with SSPM = 1110 or SCIE / PCIE, CKP only holds SCL once the host has pulled it low).
  * `[A160]` the host script runs only while SSPEN = 1 with SSPM = 0110 / 1110, from its `at` or the enable if later; disabling or changing SSPM drops the
    operation in flight and the rest waits for the next enable; a warm reset keeps the rest of the script.
  * `[A161]` timing: SCL period `period` cycles (default 40); Start and Stop half a period, a byte nine periods; a held clock resumes one cycle after CKP is set;
    the host never releases SCL for a byte, Restart or Stop while CKP = 0 (so a client that never sets CKP stalls the bus).
  * `[A162]` an overflowed byte still sets SSPxIF on the ninth falling edge; BF = 1, SSPOV = 0, BOEN = 0 updates SSPxBUF then sets SSPOV (as `[A48]`); any overflow
    is NACKed; with AHEN / DHEN software owns the ACK.
  * `[A163]` a host read of a client not addressed for reading returns FFh and touches no register.
  * `[A164]` the pins show the bus: SCL / SDA waveforms of the host and the client's acknowledge (and read data) reach the PPS-selected pins as open-drain levels (the board needs a pull-up, `[[pin]] level = 1`); a clock held by CKP is SCL left low. Levels the firmware drives are not fed back to the module. Test `client_pins_*` in `tests/mssp.rs`.
  * `[A165]` an outside device holding SCL low (a `[[pin]]` driving the SCL pin low) stops the host's clock; its remaining waveform is delayed by the hold, to instruction granularity (a pulse shorter than the instruction it falls in is not seen). Tests `client_host_waits_while_an_outside_device_holds_scl_low` and `client_host_is_not_delayed_by_a_hold_that_has_ended` in `tests/mssp.rs`.
  * `[A166]` an outside device holding SDA low (a `[[pin]]` driving the SDA pin low) is wired-AND with the bus: a data bit it holds low at the rising SCL edge reads 0 (in a byte the host writes and in a byte the client sends), and on the ninth clock of a read it makes a host NACK read as an acknowledge (ACKSTAT = 0, CKP stays clear). Not modelled: a Start/Stop made by the outside device, the host's own view of the client's acknowledge, arbitration. PIC18 / K22 only. Tests `client_data_bit_held_low_*` and `client_host_nack_reads_as_ack_*` in `tests/mssp.rs`.
  * `[A167]` general call (DS40002043F 28.5.8 p.473, DS40001412H 15.5.8 p.234): with GCEN = 1 the address byte 00h (R/W clear) is taken as the module's own address whatever SSPxADD / SSPxMSK hold, and acknowledged like any address (BF, SSPxIF, AHEN stretching, overflow NACK; R/W = 0, D/A = 0). 00h with R/W set (01h) is not a general call. Tests `client_general_call_*` in `tests/mssp.rs`.
  * `[A168]` 10-bit client (SSPM = 0111 / 1111; DS40002043F 28.5.1.2 p.457, 28.5.4 p.468, 28.5.5, 28.5.6.2 p.472, 28.5.8 p.473, 28.5.9 p.474; DS40001412H 15.5.1.2 p.219, 15.5.9 p.257): the first byte after a Start or Restart is compared as `11110 A9 A8` with SSPxADD<2:1> (SSPxMSK not applied; R/W ignored). A match with R/W clear is loaded and acknowledged like a 7-bit address (overflow NACK, AHEN); at its ninth falling edge UA is set with SSPxIF and SCL stays low, CKP untouched, until SSPxADD is written (which clears UA); the host waits as for CKP = 0. The next byte is the low address: all eight bits against SSPxADD under SSPxMSK<7:0>; UA and SSPxIF are set whether it matches or not; a match is loaded and acknowledged, a mismatch is NACKed with BF unchanged and its data bytes are not the client's. Firmware must write the high address back before the next address. A high byte with R/W set matches only after a full match (the prior match flag: set by the low byte match, cleared by a Stop, a new high byte with R/W clear, or a failed high byte), then behaves as a 7-bit read address (R/W = 1, no UA, CKP cleared). SEN does not stretch after an address byte (UA does) but does after data. A general call is as in `[A167]` and sets no UA; the byte after it is data. Assumptions the datasheet does not settle: a high byte NACKed for overflow or by AHEN software sets no UA and the module goes idle; a low byte received while BF / SSPOV is set is NACKed but still sets UA and SSPxIF; AHEN / DHEN apply to the low byte as to any matching address; a write to SSPxADD while UA = 0 only changes the address; SSPxADD is read at the byte's eighth falling edge. Tests `client_10bit_*` in `tests/mssp.rs`. The client modes of the Q41 module are described with `[A188]`-`[A193]`.
  * Not modelled: SBCDE slave bus collision, Sleep wake-up on an address match (the host is paused in Sleep), SDA held low by an outside device while the module is not in a byte (spurious Start/Stop), arbitration,
    SDAHT, pin waveforms on PIC16 parts (their `[[i2c_host]]` runs at byte level only, test `i2c_host_drives_the_client_mode_of_a_pic16_mssp` in `tests/pic16_board.rs`).
* SPI client modes, SSPM = 0100 (SS pin control) and 0101 (`periph/mssp/client_spi.rs`; DS40002043F 28.2.2-28.2.5 p.446-450, Figures 28-6 to 28-8, SSPxSTAT, SSPxCON1, SSPxCON3;
  DS40001412H 15.2.4-15.2.6 p.211-214; DS40002343F 31.2.2-31.2.5 and DS40002519D ch.30, the same module), on the Q10, K22 and PIC16 parts. The `[[spi_host]]` script drives SCK, SDI
  and SS of the module; the pins, their PPS and TRIS are not looked at, and the clock always has the polarity and edge the module is set to. SDO reaches its pin on the PIC18 core.
  * Bits come MSb first. The eighth moves the byte to SSPxBUF and sets BF and SSPxIF, at the last clock edge with both values of CKE. With BF still set SSPOV is set; SSPxBUF is
    then updated only with BOEN = 1.
  * A write to SSPxBUF also loads the shift register. While a byte is shifting it is dropped with WCOL: from the first clock edge with CKE = 0, from the falling edge of SS with CKE = 1.
    Without a write the module sends back the byte it received before (the daisy chain of 28.2.3).
  * SSPM = 0100: SS high clears the bit counter, the clock is ignored and SDO floats; SS falling copies SSPxBUF into the shift register again (Figure 28-6). SSPM = 0101 does not look at SS, so
    a client that missed a bit stays out of step.
  * The shift register works in Sleep and SSPxIF wakes the part (28.2.5), on both cores.
  * Notes: no `[[spi_host]]`; CKE = 1 with SSPM = 0101 (28.2.4 note 2); SMP = 1 (note 3, ignored).
  * `[A194]` the script runs only while SSPEN = 1 in one of the two modes, from its `at` on; switching off drops the operation in flight and the rest waits for the next enable. `select` takes
    half a clock period; `release` a whole one, SS rising in its middle. The level of SS stays over a switch-off and a reset.
  * `[A195]` with CKE = 0 a write is good again from SSPxIF on (28.2: a collision needs a byte in transmission; Figure 28-7 draws the detection active until SS rises), with CKE = 1 until the
    next clock edge.
  * `[A196]` SSPOV does not keep a later byte out of SSPxBUF once BF is clear; a byte that overflows sets SSPxIF too. Enabling the module copies SSPxBUF into the shift register, as SS falling does.
  * `[A197]` SDO changes one Fosc period after its clock edge.
  * Tests: `tests/spi_client_mode.rs`. Not compared with MDB or silicon.
* Tests: `crates/picsim/tests/mssp.rs`; `tests/sim/spi_q10` and `tests/sim/i2c_q10` run the library `Spi` and `I2c` modules (compiled with
  `basil`) against clients.

## Q10 CCP1/CCP2 and the pin-output layer (`periph/ccp.rs`, DS40002043F ch.22 p.345-359, 18.2 p.286-287)

* Pin-output layer: `RxyPPS` selects a source (Table 18-2; CCP1 = 0x05, CCP2 = 0x06). A pin with a modelled source and TRIS clear
  shows the source level on PORTx and every change goes to `Periph::pin_log` as (Fosc tick = 4 * cycle + quarter, port, pin, level);
  `basil-sim` prints it as `pins:`. Changes made to PPS/TRIS while a source is already high or low are not logged. Other sources
  (EUSART, MSSP, CWG, ...) are not driven by this layer yet and the pin keeps showing its latch.
* Modelled: capture (CTS = 0000, the CCPxPPS pin, MODE 3-7, 1:4 and 1:16 prescaler), compare (MODE 1, 2, 8, 9), standard PWM
  (pin set at the Timer2 period match, cleared after CCPR * TOSC * prescale; FMT alignment; duty 0 never sets). CCPTMRS picks the timer: Timer1/3/5 for
  capture and compare, Timer2/4/6 (FOSC/4) for PWM (reserved code 00 and timers the part lacks give a note).
* `[A61]` Compare match on the Timer1 clock that makes TMR1 = CCPRx; with clearing (MODE 1, 11) TMR1 goes to 0 on the next clock,
  so the period is CCPRx + 1 clocks. Basis: DS40002043F 22.3 (p.348) says only that a match sets the flag and drives the pin and that
  MODE 0001/1011 reset TMRx; it gives no clock-exact timing. This is a modelling choice, to be checked on hardware (MDB is not a reference).
* `[A62]` In PWM mode CCPxIF is set when the pin clears. Basis: none beyond Figure 22-4's "set CCPIF" arrow; PIR6 (p.205) calls the flag
  unused in PWM mode. Modelling choice, to be checked on hardware.
* `[A63]` Pulse output (MODE 10, 11) sets the flag (and clears TMR1 for 11) but does not drive the pin: the data sheet (Table 22-6, 22.3)
  gives no pulse width.
* Timers 3-6 are the same models as Timer1 (3, 5: 16-bit, T3GATE/T3GPPS gate table DS40002043F p.311) and Timer2 (4, 6); their
  flags are TMRxIF. Hook codes 226-235 and 244-253 are the extra instances.
* Not modelled: capture sources other than the pin, the ADC auto-conversion trigger from a compare, PWM3/PWM4. A CCPTMRS write
  while a PWM edge is scheduled does not cancel that edge.
* Tests: `crates/picsim/tests/ccp.rs`.

## Q10 CWG1 (`periph/cwg.rs`, DS40002043F ch.25 p.377-405)

* Data input CWG1ISM 1-4 = CCP1, CCP2, PWM3, PWM4 (Table 25-1); outputs CWG1A..D are PPS codes 0x01-0x04 (Table 18-2). Other inputs (pin, CMP, DSM, CLC)
  are not modelled and add a note. Hook codes 41-47 are the CWG1 registers.
* Modes (CWG1CON0 MODE): 0 asynchronous and 1 synchronous steering (STRy = 1 follows the input with POLy, STRy = 0 shows OVRy; only STR is
  synchronised, at the next rising edge), 2/3 forward/reverse full bridge, 4 half bridge, 5 push-pull. 6/7 reserved: outputs inactive.
* Dead band (half bridge; full bridge after a direction change): DBR delays the turn-on of A/C, DBF that of B/D; an input that turns round
  first shows no pulse. Count buffers: loaded on write with EN = 0; with EN = 1 at the rising edge after the first falling edge following LD = 1.
* Auto-shutdown: SHUTDOWN set by software or by the AS0E pin source (low); CWG1IF set on the change; LSAC/LSBD override levels (tri-state lets the
  pin show its latch); steering modes override only STRy = 1 pins; software clear refused while a source is active; outputs resume at the next
  rising edge; REN = 1 clears SHUTDOWN by hardware.
* `[A73]` Dead band is exactly DBx Fosc periods (the data sheet says DBx to DBx + 1); CS = 1 (HFINTOSC) is counted as Fosc with a note.
* `[A74]` After EN goes 1 the modulated modes keep the inactive level until the first rising edge; steering follows the input at once.
* `[A75]` EN = 0 drives all four outputs low.
* `[A76]` The AS0E pin is sampled on CWG register writes and input edges only; AS1E-AS7E (Timer2/4/6, CMP, CLC) are not modelled (note).
* `[A77]` POLy = 1 inverts (register description p.398); 25.6.2 says the opposite and is not followed.
* `[A78]` A full-bridge direction change (MODE[0] written while EN = 1) takes effect at the next rising edge; the new modulated output waits DBR
  (forward to reverse) or DBF (reverse to forward). Until that edge the outputs keep the old direction; writing the old MODE[0] back, or a mode that is not full bridge, cancels it.
* A write to a CWG register while a dead-band turn-on is pending drops it and applies the steady-state levels at once. While a turn-on waits, its output is inactive, also after a shutdown.
* Tests: `crates/picsim/tests/cwg.rs`.

## Q10 comparators C1/C2 (`periph/cmp.rs`, DS40002043F ch.34 p.589-600)

* Stimulus `[[analog]] pin = "RA0" volts = 1.5 at = 0` (0..6 V, 0 V until set, later entries replace earlier ones) gives pin voltages. FVR_Buffer2
  follows FVRCON (FVREN and CDAFVR = 1.024 / 2.048 / 4.096 V). AVSS is 0 V.
* Output = (CxVP > CxVN) XOR POL; a disabled comparator makes a 0 before POL, so changing POL or EN while disabled gives an edge (34.5 note).
  OUT (CMxCON0 bit 6) and MCxOUT (CMOUT) follow it and are read only; CxIF (PIR2 bit 0 / 1, p.201) is set on a rising edge with INTP and a falling edge
  with INTN. PPS codes 0x0D (CMP1) and 0x0E (CMP2); CWG1 data inputs ISM 5 / 6 and shutdown sources AS4E / AS5E (output low).
* Pins (28-pin Table 3 p.5): CxIN0- RA0, CxIN1- RA1, CxIN2- RB3, CxIN3- RB1; CxIN0+ RA2; C1IN1+ RA3; C2IN1+ RB0.
* `[A79]` Voltages come from the stimulus only; VDD, ANSELx and TRISx are not looked at. `[A80]` No offset, hysteresis (HYS is stored), response time or
  Timer1 synchronisation (SYNC adds a note). `[A81]` The DAC input (PCH = 101) and not-connected selections read 0 V (DAC adds a note). `[A82]` 28-pin pins only.

## CLC1-CLC8 (DS40002043F ch.26 p.406-426; `periph/clc.rs`, `tests/clc.rs`)

* Registers p.414-426: CLCxCON EN 7, OUT 5 (read only), INTP 4, INTN 3, MODE 2:0; CLCxPOL POL 7, G4POL..G1POL 3:0; CLCxSEL0-3 D1S-D4S 5:0;
  CLCxGLS0-3 bit 2(k-1)+1 = GyDkT, bit 2(k-1) = GyDkN; CLCDATA MLCxOUT bit x-1. Output PPS codes 0x18-0x1F (Table 18-2 p.287); a disabled cell outputs 0.
* Gate = (OR of the enabled terms dkT/dkN) XOR GyPOL (Figure 26-2 p.408, Table 26-1 p.410: GLS 0x00 gives GyPOL). The prose of 26.1.2 says "ANDed"; the figure
  ANDs each term with its enable bit and ORs the terms, and the table agrees with that.
* Functions (Figure 26-3 p.411): 000 (g1&g2)|(g3&g4); 001 (g1|g2)^(g3|g4); 010 g1&g2&g3&g4; 011 S-R S=g1|g2 R=g3|g4; 100 D-FF D=g2 CLK=g1 S=g4 R=g3;
  101 D-FF D=g4|g2 CLK=g1 R=g3; 110 J-K J=g2 K=g4 CLK=g1 R=g3; 111 latch D=g2 LE=g3 S=g4 R=g1. CLCxIF on the rising (INTP) or falling (INTN) edge of the output (26.2).
* `[A83]` Evaluated after every instruction and on every change of a modelled input (pin stimulus times, PPS source changes); no propagation delay (39.4.20 not used).
  `[A84]` R wins over S when both are 1 (not stated). `[A85]` Disabling clears the flip-flop; enabling takes the present clock level as the previous one; enabling or disabling can itself be an output edge that sets CLCxIF per INTP/INTN (not described). A loop of cells that does not settle logs its edges on every pass.
  `[A86]` Inputs modelled: CLCIN0-7 pins, CCP1/2, PWM3/4, CMP1/2, CWG1A/B, CLC outputs. Others read low and add a note. `[A87]` Loops are iterated at most 8 times.
* Not modelled: ADC auto-trigger, Timer2/4/6 reset from a comparator, wake from Sleep.
* Tests: `crates/picsim/tests/cmp.rs`.

## Board parts: LEDs and an SSD1306 OLED (`periph/board.rs`, stimulus `[[led]]` / `[[oled]]`, GUI "Board" tab)

* LED: lit while its pin is an output (TRIS clear) at the active level (`active = "high"` or `"low"`); an input pin leaves it dark.
  The share of cycles it is lit gives a brightness (PWM/multiplexed LEDs); every change is kept with its cycle (`basil-sim` prints
  `led NAME (RB0, active high): ON, on N of M cycles, K changes: 1@123 0@456 ...`).
* OLED (SSD1306, 128 x 64 or 128 x 32, address default 0x3C): the pins are chosen in the stimulus file (`scl`, `sda`) or in the GUI
  and the program must use the same ones.
  * `bus = "i2c1"`/`"i2c2"` (hardware I2C host): the OLED acknowledges only when `SSPxCLKPPS`/`SSPxDATPPS` (Q41: `I2CxSCLPPS`/
    `I2CxSDAPPS`) select its SCL/SDA pins and `RxyPPS` of both pins holds the bus output code: Q10 MSSP1 SCL 0x0F, SDA 0x10,
    MSSP2 0x11/0x12 (DS40002043F Table 18-2 p.287, "PPS input and output select the same pin" 18.3); Q41 I2C1 SCL 0x21, SDA 0x22
    (DS40002214G Table 21-2 p.323). Otherwise the address gets a NACK and `status` names the register that is wrong.
  * `bus = "gpio"` (bit-banged): the two pins are watched after every instruction. Start/Stop are SDA edges while SCL is high, a bit
    is SDA at the rising SCL edge, the OLED pulls SDA low for the acknowledge (and for the bits of a read, which returns 0). A line is
    low when the PIC drives it low (TRIS clear and LAT clear) or the OLED holds it; external pull-ups are assumed, so a released
    pin reads 1 (an input pin with no OLED on it still reads 0 until driven, as before).
  * Commands (SSD1306 data sheet Rev 1.1, `docs/pdf/SSD1306-Rev1.1.pdf`, Table 9-1 p.28-32): display on/off, contrast, addressing mode
    0/1/2 with the pointer rules of 10.1.3 (p.34-35; page mode returns to the column start address, not 0), column/page range, page
    and column start, start line, display offset and multiplex ratio (Tables 10-1..10-3 p.37-38: COM c shows line c + offset and RAM
    row line + start line, modulo the ratio), segment remap (applies to data written afterwards, 10.1.8), COM scan direction, invert,
    entire display on, charge pump, scrolling (below).
  * Charge pump (application note p.3, 8Dh A[2]; reset = disabled): the panel is lit only with the pump enabled or `external_vcc = true`
    on the `[[oled]]` (modules with their own VCC); display on without either gives a note and a dark panel (the GUI shows why and has the
    checkbox). The pump setting counts whenever it is made; the documented order 8Dh 14h AFh is not required `[A65]`.
  * Scrolling (Table 9-1 p.28-29, 10.2 p.44-46): 26h/27h shift pages start..end right/left one column per step (SEG127 wraps to SEG0),
    29h/2Ah add E rows per step inside the A3h scroll area (rows move down, the last wraps to the first, A3h note 4 `[A67]`). The RAM is
    not changed, the picture moves. A step is C[2:0] frames (5, 64, 128, 256, 3, 4, 25, 2); a frame is D x K x MUX display clocks at Fosc
    (8.3 p.22), D from D5h, K = phase 1 + phase 2 + 50 from D9h (54 at reset), MUX from A8h. `[A66]` Fosc is 370 kHz (Table 13-1 typ) whatever
    D5h A[7:4] says: the data sheet gives no table for that field. At reset a step of 5 frames is about 47 ms. Time comes from the PIC
    clock: `fosc_mhz` in the stimulus file (default 64) or the GUI's Fosc box (`Board::fosc_mhz`). 2Eh stops it and the picture returns to the RAM
    (a note repeats 10.2.3: the RAM must be rewritten); a note is also printed for 2Fh with no setup, an end page below the start page
    (ignored), a setup while scrolling and RAM writes while scrolling (10.2.1, 10.2.2, 10.2.4).
  * Reads: "Under serial mode, only write operations are allowed" (PDF p.17), "No data read is provided in serial mode operation"
    (9.1, p.33) and "No status read is provided for serial mode" (10.1.21, p.43). The status register of Table 9-2 therefore does not
    exist on I2C. The OLED acknowledges the read address (8.1.5 a: it responds to the address including R/W#) and drives nothing: the
    host reads 0xFF and a note is printed.
* `[A64]` The data sheet defines no behaviour for the data phase after a read address (only that read mode exists); acknowledging the
  address and leaving SDA high is the model's choice. The 8Dh charge pump command is from the application note at the end of the same PDF.
* `[A65]` Charge pump order not enforced; `[A66]` Fosc fixed at 370 kHz; `[A67]` vertical scroll direction read from A3h note 4 (the data sheet shows it only in Figure 10-10).
* The GUI Board panel is shown before a program is loaded (pins of the selected device) and the wiring is applied on Load.
* Pin changes in the GUI re-attach the part: the OLED starts blank, like a power-up. Reset keeps the wiring.
* Tests: `crates/picsim/tests/board.rs` (hardware bus through the MSSP model, bit-banged lines driven by the test, wrong-pin cases).

## WWDT and resets (Q10: DS40002043F ch.10 p.96-106, 9.5-9.12 p.88-90; Q41: DS40002214G ch.15 p.236-246, Table 14-1 p.223-224; `periph/wdt.rs`, `Pic18::reset_cond`, `tests/wdt.rs`)

The shared register model runs on Q10 and all six Q41 parts. `tests/wdt.rs` covers each part: configured reset values, software enable, time-out resets and retained RAM, CLRWDT, armed/open windows, window violation resets and Sleep wake-up. The Q41 watchdog was previously excluded by the Q10 peripheral discovery guard; its hooks are now installed independently of that guard.

* Modes by WDTE (Table 10-1): 3 on, 2 on while awake, 1 on with WDTCON0.SEN, 0 off. Period 2^(WDTPS+5) clocks of 31 kHz LFINTOSC (WDTCS = 000) or 31.25 kHz
  MFINTOSC (001); WDTPS 19-31 give 2^5. WDTCPS, WDTCWS, WDTCCS other than all-ones make WDTPS, WINDOW, WDTCS read only. WDTCON0 reset value PS = 01011 (2 s).
* Window: WDTTMR[7:3] counts 32nds of the period; WINDOW 110..000 close the first 4, 8, 12, 16, 20, 24, 28 counts; 111 is not windowed. In windowed mode a CLRWDT
  needs the WWDT armed (read of WDTCON0; WDTTMR.STATE) and an open window, otherwise it is a window violation. Cleared by a valid CLRWDT, by being off, by
  any write to WDTCON0/WDTCON1 and by any reset.
* Table 9-3 (p.89-90) for the resets: WDT time-out: STATUS.nTO = 0, PCON0.RWDT = 0; window violation: PCON0.WDTWV = 0 (STATUS unchanged); RESET instruction: PCON0.RI = 0.
  Registers take the MCLR column of the pack (`u`, `q`, `x` bits unchanged); configuration-dependent ones (OSCCON/OSCFRQ/WDTCON) are set again from the configuration words.
  PC = reset vector, data RAM and program stay.
* `[A88]` The time base is exactly 31 kHz (31.25 kHz) with no tolerance; Fosc comes from the stimulus `fosc_mhz` (default 64): 516.13 cycles per clock at 64 MHz. The watchdog is
  looked at after every instruction, so the reset happens at the end of the instruction in which the deadline passes.
* `[A89]` PSCNT (WDTPSL/WDTPSH/WDTTMR[1:0]) = elapsed clocks modulo 2^WDTPS (debug registers; the data sheet gives no more).
* `[A90]` A valid CLRWDT in windowed mode disarms the WWDT again; the read of WDTCON0 arms it in every mode; a write to WDTCON0/1 disarms it.
* `[A91]` The table, not the prose of 9.5 (TO, PD and RWDT "change"), decides which bits a reset changes: a time-out clears nTO and RWDT, a violation only WDTWV. PD is not touched.
* `[A92]` After a reset other than the power-on reset the peripherals are rebuilt (all their state starts over) and the stimulus is applied again from its start (a `[[uart]]` stream
  begins again; pin and analog levels are by absolute cycle and stay right). The `[[spi]]` and `[[i2c]]` clients are outside devices and are not reset: they go on from the byte they had reached (REVIEW-2026-11-11 B17; `tests/warm_reset.rs`). The logs (`tx`, `pin_log`, ...), the notes and the board stay. The reset takes no time.
* `[A93]` Sleep (DS40002043F 7.2.1 p.69, 10.6 p.99, Table 9-3 p.90): SLEEP sets TO = 1, PD = 0 and clears the WWDT; with an enabled interrupt flag already pending (Q10: PEIE for groups after PIR0; Q41: no PEIE; GIE ignored) it is a NOP.
  The WWDT counts in Sleep for WDTE = 3, or 1 with SEN; WDTE = 2 is off. A time-out wakes the part with no reset: PC + 2, TO = PD = 0, PCON0 unchanged (the table, as `[A91]`). An enabled interrupt flag wakes it
  with TO = 1, PD = 0 (the OV = 0 in the table row is not modelled); with GIE set the vector is taken after the instruction following SLEEP. The WWDT is cleared again on wake. With no interrupt enabled the
  run jumps to the time-out; with nothing that can wake the part `Stop::Sleep` ends the run. No oscillator start-up delay; brown-out resets are not modelled (stack resets: `[A99]`, MCLR: `[A100]`). What the peripherals do meanwhile is `[A94]`.
* `[A94]` Peripherals in Sleep (DS40002043F 7.2 p.68, 7.4 p.71: Fosc and Fosc/4 are off, every other clock source runs; the Q41 says the same, DS40002214G 34.19 p.545, 36.3.15 p.621). Everything the model clocks
  from Fosc or Fosc/4 has no clock: Timer0 (synchronous, 19.4 p.298), Timer1/3/5 (Fosc/4 and Fosc, 22.2.5 p.348; on a pin, LFINTOSC or SOSC with SYNC = 1 they go on, `[A102]`), Timer2/4/6 (21.7 p.337) and so CCP compare, capture and PWM edges, the EUSART and UART
  (29.4 p.523; Q41 34.19), the MSSP and SPI hosts and the I2C hosts (28.2.5 p.450; Q41 35.5 p.586, 36.3.15 p.621), and a running ADC conversion (33.2.4 p.552, only the FRC clock works in Sleep and it is not modelled).
  They stop where they are and go on from there at the wake-up: every cycle they have in hand moves later by the length of the Sleep (`Periph::thaw`). Pins keep their levels (22.4.7 p.354).
  Still running: the watchdog (`[A93]`), the comparators, the CLCs, the CWG dead band (`[A73]`: counted in Fosc, which a CS = 0 CWG does not have in Sleep, 25.4 p.389; the model does not stop it) and the data EEPROM
  write (its clock is not stated; it is not stopped). Idle (CPUDOZE IDLEN = 1, 7.3 p.71) keeps every peripheral clock running; the rest of Idle (PD/TO, WWDT wake) is as for Sleep.
  Doze is modelled since 0.2.22, see `[A171]`.
  The K22 selects Idle with OSCCON.IDLEN (DS40001412H Register 2-1, 3.1.3) and the PIC16 parts with CPUDOZE.IDLEN (DS40002343F 13.3,
  DS40001839E 9.1.3): peripheral clocks run, and a watchdog time-out wakes the part instead of resetting it. On the PIC16 core the
  watchdog runs in Idle in the modes it runs in Sleep (assumption, as on the PIC18; not measured).
  Assumptions: a character the stimulus sends to a UART in Sleep, or being received when SLEEP executes, is lost (no clock to sample it); an edge on a capture pin in Sleep is ignored (a Timer1 that does count in Sleep, `[A102]`, captures nothing);
  a conversion in progress at SLEEP finishes after the wake-up. A Sleep with an enabled interrupt that nothing can raise (its timer has no clock) goes on until the watchdog or the end of the run; `sleep_dead` does not look at that.
* `[A102]` Timer0 and Timer1/3/5 on the clocks that run in Sleep (DS40002043F Table 19-1 p.296, 19.2.2-19.2.3 and 19.4 p.296-298, Table 20-2 p.306, 20.5 p.308, 20.9 p.314, OSCEN p.60, 7.4 p.71; Q41: T0CON1 p.360, Table 25-4 p.377).
  Sources modelled: the T0CKIPPS / TxCKIPPS pin (Timer0 CS = 000, or 001 inverted: falling edges; Timer1 CS = 00000), LFINTOSC 31 kHz (Timer0 100, Timer1 00100) and SOSC 32.768 kHz (Q10: Timer0 101, Timer1 00110; Q41: Timer0 110, Timer1 00111). Each counts awake as well (the
  edges by absolute time: edge `k` falls on cycle `ceil(k * Fosc / (4 * f))`, Fosc from the board's `fosc_mhz`, 64 MHz until set; pin edges are the stimulus changes of the pin). Not modelled, they do not count and a note says so: HFINTOSC, MFINTOSC, EXTOSC, CLKREF, CLCx_out, the timer overflow sources.
  In Sleep a timer goes on when it is ON and its input is asynchronous (Timer0 T0ASYNC = 1, Timer1 SYNC = 1) on one of those sources; otherwise it halts like a Fosc/4 timer and `thaw` moves it. The decision is taken at SLEEP and kept for that Sleep (`sleep_run`). The flag is set on the cycle of the edge that
  overflows or matches, and an enabled flag wakes the part there (PEIE for PIR1 and up); a CCP compare on such a Timer1 works in Sleep. An oscillator timer needs no OSCEN bit and no start-up time: selecting the source is the peripheral request that 7.4 p.71 counts ("enabled manually or
  through peripheral clock selection before the part enters Sleep"); SOSCEN / LFOEN, OSCSTAT.SOR / LFOR, SOSCPWR and the 20.4 start-up delay are not modelled. The synchroniser of SYNC = 0 / T0ASYNC = 0 awake adds no delay. The Timer1 rule that a falling edge must precede the first counted
  rising edge (20.2.2 p.307) is not modelled (every rising edge after the timer is on counts). Pin edges made by the program (an output latch) or by a peripheral are not seen, as `[A101]`. Idle keeps all of this running as it does Fosc/4. To keep a long Sleep cheap the run jumps from edge to edge of the
  oscillator (and to the watchdog time-out, a stimulus change, a scheduled pin change or the end of an EEPROM write) while an interrupt is enabled; with no interrupt enabled it still jumps to the watchdog time-out. Tests: `tests/timer_sleep.rs`.

## Q10 CRC and memory scanner (DS40002043F ch.14 p.174-192; `periph/crc.rs`, `tests/crc.rs`)

Facts (data sheet):
* CRCCON0 EN/GO/BUSY/ACCM/SHIFTM/FULL, CRCCON1 DLEN[7:4] and PLEN[3:0], CRCDAT, CRCACC, CRCSHIFT, CRCXOR (bit 0 reads 1, polynomial LSb always 1) (14.12 p.182-187). The shifter starts on a write to CRCDATL (14.4.1 p.176); FULL = data waits for the shifter; CRCIF is set when BUSY goes 1 -> 0 (14.6 p.177).
* Figure 14-1 p.175 (data 55 66 77 88, x16+x15+x2+1, seed 0, DLEN 7, PLEN 15, ACCM = 1) gives 0x32D6 (SHIFTM = 0) and 0x6BA2 (SHIFTM = 1). These are the direct CRC algorithm, equal to the augmented shifter followed by PLEN+1 zeros. ACCM = 0 is the augmented shifter without the zeros; entering PLEN+1 zeros afterwards gives the ACCM = 1 value (14.5 p.176). Unit tests in `crc.rs`.
* Scanner (14.8-14.10 p.178-179, SCANCON0 p.188-189, SCANLADR/HADR p.190-191): SCANGO needs SCANEN and the CRC EN and GO, else INVALID = 1 and no scan; LADR > HADR clears SCANGO; the scan ends at HADR or an unimplemented address with SCANIF; SCANLADR/HADR writes are ignored while SCANGO = 1; Burst stalls the CPU until the end, Concurrent shares memory cycles, Peek uses dead cycles only, Triggered waits for a rising edge of the SCANTRIG source; INTM = 1 pauses Concurrent/Triggered during an interrupt. SCANE (CONFIG4) and SCANMD/CRCMD (PMD0) switch the modules off.

Assumptions (the data sheet is silent):
* `[A95]` The shifter takes one instruction cycle per data bit (DLEN + 1 cycles per word). A word written while the shifter is busy is held (FULL = 1) and starts when the shifter frees; a third word replaces the held one `[A96]`. With GO = 0 nothing shifts (data wait, BUSY = 1); a word already shifting finishes. Clearing EN abandons the shifter and the held word (no CRCIF). The shifter has no clock in Sleep. CRCSHIFT shows the word with the consumed bits shifted out.
* `[A97]` INVALID is cleared on a valid start and set when SCANGO is refused, when the CRC stops under a scan, and when the address rolls over past program memory. A scan that ends is flagged with SCANIF; SCANGO cleared by software also sets SCANIF (14.9: 1 -> 0 transition).
* `[A98]` The scanner fetches one program byte per access (SCANLADR + 1 each time; the data sheet does not give the width) and hands it to the CRC when the CRC can take it. Burst: each fetch costs one cycle and the CPU waits for the shifter; the stall ends when the last byte is handed over (the shifter finishes after). Concurrent and Triggered: after every instruction the scanner fills the CRC and each fetch steals one cycle. Peek: one fetch per dead cycle (cycles of an instruction beyond the first). INTM = 1 in Burst is not modelled (note). Trigger sources modelled: CLC1-CLC8 only (TSEL 16-23); the others never start the scan (note). The first trigger level seen when the scan starts is the previous level, not an edge. SCANBUSY mirrors "running and the CRC can take a word".
* `[A99]` Stack faults (DS40002043F 11.1.2.2-11.1.2.3 p.111, Table 9-3 p.90; DS40002214G 9.1.3.2 p.61). STKOVF (PCON0 bit 7) is set by a push onto a full stack (the 32nd on the Q10, the 128th on the Q41), STKUNF (bit 6) by a pop from an empty one, which returns 0; both bits are set whether or not STVREN is. With STVREN = 1 (default, also when the part has no such bit) the part resets at the end of that step (the instruction or the interrupt entry that did it): PC to the reset vector, STKPTR 0, the flag stays, other PCON0 bits unchanged. With STVREN = 0 a full stack keeps STKPTR and the new address overwrites the top entry, and an empty stack only returns 0. STKPTR bits 7:6 are not used (the older PIC18 STKFUL/STKUNF in STKPTR do not exist on these parts).
* `[A100]` MCLR pin (DS40002043F 9.4 p.87-88, 9.10 p.88, Table 9-3 p.89, CONFIG2 p.32). The stimulus `[[mclr]]` (`level`, `at`; high until driven) drives the pin. A falling edge is a reset only while the pin is the reset input: LVP = 1, or MCLRE = 1 (otherwise the pin is an ordinary input and nothing happens). Reset: as `[A91]`, RMCLR (PCON0 bit 3) cleared, STATUS untouched (so a reset in Sleep keeps TO = 1, PD = 0 as SLEEP left them, which is the table's -10u), the part wakes. While the pin stays low the part is held (time passes, nothing runs, peripherals stay in their reset state); it runs again at the rising edge. The 10 Fosc delay after the release (p.88-89), the minimum pulse width (TMCLR) and the oscillator start-up are not modelled. A pulse that starts and ends inside one step still resets. The pin level in PORTE.RE3 is not modelled.
* `[A101]` Interrupt-on-change and INT0-INT2 (DS40002043F 17.4-17.8 p.271, 15.8 p.195, 15.10 p.195, INTCON p.198). Edges are looked for on resolved pin levels (external stimulus and internal GPIO/peripheral outputs, `[A155]`) after every instruction and also in Sleep: a pin whose IOCxP bit is set and rises, or whose IOCxN bit is set and falls, sets its IOCxF bit whatever IOCIE says; IOCIF in PIR0 is rewritten from the IOCxF registers after every step (so it is read-only and follows a software clear). INTx: the pin of INTxPPS, the edge of INTxEDG, sets INTxIF whatever INTxIE says. In Sleep the pending flag with its enable wakes the part through the generic rule `[A93]` (INTxIE, IOCIE; PEIE not needed in PIE0). The Sleep run stops at every stimulus change so the wake-up is at the edge. Not modelled: the rule that an edge seen while IOCxF is being cleared sets the flag again. Q41 uses IOCIF = PIR0.7 and INT0/1/2IF = PIR1/6/10.0, with edge selection in INTCON0. These flags feed both fixed (`MVECEN = 0`) and vectored (`MVECEN = 1`) interrupt entry, including priority and hardware context restoration. Tests: `tests/ioc.rs` (Q10), `tests/q41_ioc.rs` (all six Q41 parts; PPS remapping, both edges, per-port IOC flags and summary clearing, enable-gated Sleep wake-up with GIE clear, both interrupt modes and priorities, RETFIE FAST).
* Not modelled: ICD interaction (Table 14-3), WWDT is not paused by a scan (as the data sheet says).
* `[A103]` Implemented masks of SFRs in the device descriptions, corrected against the data sheets (tests: `tests/q41_irq_masks.rs`). They had dropped real bits, so software writes were lost. Q41 (DS40002214G): `PIR2`/`PIE2`/`IPR2` 0xF1 (p.148), `PIR0`/`PIE0`/`IPR0` 0xFF (bit 5 CLC1IF/IE/IP, p.144/133/163), `PMD0` 0xFB (p.293), `PMD1`/`PMD2`/`PMD4` 0xFF (p.294-297), `WDTPSL`/`WDTPSH` 0xFF, `MD1CARH` 0x0F, `DAC1DATL`/`DAC2DATL` 0xFF, `CLCDATA` 0x0F. Q10 (DS40002043F): `PMD0`/`PMD3` 0xFF, `PMD2` 0x67, `PMD4`/`PMD5` 0xF1 (p.77-83), `PIE3`/`IPR3` 0xFF (p.210, 218; the old masks left TX2/RC2/SSP2/BCL2 unusable). 16F131xx/152xx/171x6 (DS40002519D, DS40002195E, DS40002343F): `WDTPSL`/`WDTPSH` 0xFF, `PORTC` 0x3F on the 14-pin parts and 0xFF on the 20-pin parts (pin allocation tables). PIC16F153xx and 180x6: `PORTC` 0x3F on the 14-pin parts and 0xFF on the larger ones (it was 0 and 0xC0, so the pins read 0; DS40001897C p.181, DS40001889E p.190, 15354 and 15356 sheets p.188 and p.214, DS40002325C p.160; `tests/pic16_ports.rs` `port_masks_cover_the_tris_masks`). Reset values of TRISB and TRISC on the 16F/16LF15344 and 15345, of TRISC on the 16LF15323 and of TRISB on the 16F18344: 1 in every implemented bit (they had unknown bits, which start as 0, an output; same sheets, R/W-1/1). 180x6: `CWG1AS1` 0xFF (AS7E, DS40002325C p.255). `OUT` of CCPxCON and PWMxCON (DS40002043F 23.12.1 p.366) reads the live output level (after POL); MDB does not model it, so tests that read those registers mask bit 5. Not audited: the other registers whose mask is narrower than their declared fields (many are legitimate: selector fields declared 8 bits wide), and reset values (the Q41 `IPR0` reset is listed as 00000000, the data sheet says 10111111).

## PIC16 enhanced mid-range core (S2, `pic16.rs`, `machine16.rs`, `tests/pic16_core.rs`; PIC16F17126/46, DS40002343F; PIC16F183xx, DS40001839E)

Core, Timer0/1/2 and the EUSART are modelled; every other peripheral register is plain storage and `basil-sim` prints "unmodelled SFRs touched". `Machine` (GUI, `Stimulus`, the `Periph` set) is still PIC18 only; `basil-sim` picks `Machine16` for `family = "pic16e"`, which takes `--stim` files with `[[uart]]` sections only (any other section is an error). Symbols from `;SYM`/`equ` are word addresses for code and data addresses for variables; the PC is in words.

* Instruction set: Table 41-3 p.592-594, descriptions p.595-607. 50 instructions, 14-bit words, byte `2w`/`2w+1` of the hex file. `GOTO`/`CALL`: PC[10:0] = k, PC[14:11] = PCLATH[6:3] (p.597, 599; the GOTO text says PCLATH[4:3], the CALL text and 9.4.3 p.52 say [6:3]; the model follows the latter). `CALLW`: PCLATH[6:0]:W. `BRA`: PC + 1 + k (9 bits signed), `BRW`: PC + 1 + W. `ADDFSR` k is 6 bits signed. `MOVIW`/`MOVWI` mm: 00 `++FSR`, 01 `--FSR`, 10 `FSR++`, 11 `FSR--`; `MOVIW` sets Z (p.601, 603). `SUBWFB` is f - W - NOT C. `SUBWF`/`SUBLW`: C = 1 when no borrow (p.606).
* Cycles (p.591): 1; 2 for CALL, CALLW, RETURN, RETLW, RETFIE, GOTO, BRA, BRW, a taken skip; +1 when an instruction reaches program flash through INDFn (p.591 note 2, 9.6.3 p.57). A write to PCL is taken as 2 cycles (the PC changes) `[A104]`.
* Data memory: 64 banks of 128 bytes; offsets 00h-0Bh (core registers) and 70h-7Fh (common RAM) are the same bytes in every bank (9.2 p.42-43, Fig. 9-5.. p.44-46). `FSRn`: 0000h-1FFFh banked, 2000h-2FEFh linear (80-byte GPR blocks of banks 0-50 end to end, 9.6.2 p.57), bit 15 set = program flash word (low 8 bits, reads only, 9.6.3 p.57), the rest reads 0. An `INDF` that points at an `INDF` reads 0 and ignores writes (9.6 p.55).
* STATUS (9.3 p.50): when the destination is STATUS and the instruction sets Z, DC or C, those three bits are not written; TO and PD are never written. `CLRF STATUS` leaves C and DC and sets Z (p.50-51).
* Stack (9.5 p.52-55): 16 levels of 15 bits, STKPTR 5 bits resets to 1Fh (empty), at power-on too: the PIC16F183xx packs and Table 4-4 p.55 of DS40001839E give its POR value as unknown, but 4.4 Fig. 4-4 p.57 says the stack is empty after Reset with STKPTR at 1Fh (before this basil-sim started those parts one entry deep). The 17th push gives pointer 10h, sets STKOVF and overwrites entry 0, or resets the part when STVREN = 1 (the push is not done). A pop of an empty stack sets STKUNF and resets the part when STVREN = 1. TOSL/TOSH read the entry STKPTR points at; with an empty stack 0 if STVREN = 1, entry 0Fh if not (Fig. 9-14 p.53); writes with an empty stack are dropped.
* Interrupts (12.5 p.110-111, 12.9 p.113, Fig. 12-1 p.110): taken when GIE = 1 and a PIEn & PIRn bit is set, for group 0 (PIE0/PIR0) always and for groups 1-7 only with PEIE = 1. Entry: GIE cleared, PC pushed, W, STATUS (not TO/PD), BSR, FSR0/1 and PCLATH saved in `*_SHAD` (bank 63, readable and writable), PC = 0004h. `RETFIE` pops, restores them and sets GIE. SLEEP: PD = 0, TO = 1; any enabled PIE & PIR pair wakes it (GIE and PEIE not needed); the instruction after SLEEP runs before an interrupt (12.7 p.113).
* Configuration words are 14-bit words at word addresses 8007h-800Bh (bytes 1000Eh.. in the hex); `Config::decode_words`.
* The `RESET` instruction clears PCON0.nRI (p.603-604); every reset loads the MCLR column of the SFRs and empties the stack.
* PIC16F183xx (PIC16(L)F18313/23/24/25/26/44/45/46; DS40001839E, also on disk with its errata DS80000709): the same core with a 5-bit
  BSR, chosen when the description's BSR `implemented` mask is 1Fh (`Pic16::bsr5`). Instruction set Table 34-3 p.399-400: the same 50
  instructions and encodings except `MOVLB k` = `00 0000 001k kkkk` (0020h-003Fh, 0 <= k <= 31, p.406); 0140h-017Fh (the 6-bit parts'
  MOVLB) is undefined there and logs a note. 32 banks (4.2 p.29), core registers and common RAM as on the 6-bit parts, shadow registers
  in bank 31 (8.5 p.99). FSR map (Fig. 4-8 p.60, 4.5.1-4.5.4 p.60-62): 0000h-0FFFh banked, 1000h-1FFFh reserved, 2000h-29AFh linear
  (banks 0-30), EEPROM bytes 00h-FFh at 7000h-70FFh (read only through the FSR, one extra instruction cycle; the bytes are the EEPROM words of the hex image
  and what the program wrote through the NVM registers, see the PIC16 data EEPROM section), 8000h-FFFFh program flash; reserved space reads 0. Interrupts as on the 6-bit parts (Fig. 8-1 p.96:
  PIR0/PIE0 without PEIE, PIR1-PIR4 with it; entry 8.1 p.97). Stack 4.4 p.57-59 as above. Timer0 has the same T0CON0/T0CON1
  (Register 26-4 p.281). Timer1/3/5 (ch.27): no TxCLK, the clock is TMRxCS<1:0> = T1CON<7:6> (00 Fosc/4, 01 Fosc, 10 pin/SOSC,
  11 LFINTOSC; Register 27-1 p.293), no RD16 bit (bit 1 unimplemented, although 27.4 p.286 describes RD16 mode), TxGCON as on the
  newer parts. Timer2/4/6 (ch.28 p.297-300): TMRx/PRx/TxCON with TxCON = -/OUTPS<3:0>/TMRxON/CKPS<1:0>, prescaler 1, 4, 16, 64,
  Fosc/4 only, no HLT modes; TMRx clears on any reset, PRx becomes FFh; prescaler and postscaler cleared by a TMRx or TxCON write
  (28.1 p.298).

Assumptions (the data sheet is silent):
* `[A104]` A write to PCL costs 2 cycles; an interrupt costs 2 cycles beyond the interrupted instruction (the two forced NOPs of Fig. 12-2 p.112, not the "3-5 TCY" latency, which includes the time the event takes to be sampled). A request that is already pending when `BSF INTCON,GIE` or `RETFIE` sets GIE is taken at once (MDB agrees: `tests/probe/retfie_pending.S`, vector 2 cycles after the instruction, stacked PC = the instruction at the return address). So is a request that software makes pending while GIE is set (MDB: `tests/probe/sw_pending.S`, `BSF PIR0,TMR0IF` with TMR0IE set and `BSF PIE0,TMR0IE` with TMR0IF set, each followed by 1-cycle and by 2-cycle instructions: vector 2 cycles after the BSF, stacked PC = the instruction after it). A request that a peripheral raises while the program runs is `[A108]`.
* `[A105]` Pushes beyond the 17th with STVREN = 0 keep counting STKPTR (up to the empty marker 1Fh); the data sheet describes only the 17th. Stack underflow with STVREN = 0 returns entry 0Fh and leaves STKPTR at 1Fh; the data sheet does not say what the pointer does.
* `[A106]` Timer0 on the PIC16 core (DS40002343F 22.1-22.5 p.244-249, T0CON0 p.247, T0CON1 p.248, TMR0H p.249; same behaviour as the Q10 model, `[A1]`-`[A3]`). Only the Fosc/4 clock (CS = 010) counts; other sources log a note and do not count. It does not count in Sleep (Fosc/4 stops). A register access brings the timer to the cycle of the accessing instruction (`[A2]`: a write takes effect after that cycle; a TMR0L read sees the count through it); the timer is also brought up to date at the end of every step, so the flag is set before the next interrupt check. The TMR0IF interrupt then goes through the existing PIE0/PIR0 path (`[A104]`, `[A108]` entry timing; flag time agrees with MDB when polled, `tests/probe/t0_poll.S`, and `isr_single` gives MDB's variables and cycle count). A reset (RESET, stack fault) clears count, prescaler and postscaler; ASYNC, the pin, the PPS input and the CLC source are not modelled.
* `[A107]` Timer1/3 and Timer2/4/6 on the PIC16 core (DS40002343F ch.23 p.252-267, ch.24 p.268-287; same behaviour as the Q10 model). Timer1: 16-bit, prescaler 1:1-1:8, TMRxIF on FFFFh -> 0000h, RD16 buffers TMRxH; a write to TMRxL, or to TMRxH while RD16 = 0, clears the prescaler (23.3 p.255; with RD16 = 1 only TMRxL, 23.6; MDB, `[A110]`); clocks Fosc/4 (CS = 1) and Fosc (CS = 2, four ticks a cycle) only, or TMRxCS = 00/01 on the PIC16F183xx. GE = 1 (gate) is not modelled: the timer holds and a note is logged. Timer2: T2TMR counts to T2PR and goes to 0 on the next clock, postscaler OUTPS+1 matches per TMRxIF, prescaler/postscaler cleared by a write to T2TMR or T2CON (T2TMR is not, 24.1); CS = 1 (Fosc/4) and 2 (Fosc); MODE 00000 (software gate) and 01000 (software-start one-shot, clears ON at the match); other MODEs run as the software mode with a note (no external reset sources). The count is kept when ON is cleared (HLT note 6). No timer counts in Sleep. Resets: Timer1 keeps its count (MCLR column u), T2TMR clears and T2PR becomes FFh (MCLR column). The two-instruction-cycle flag synchronisation of Fig. 24-2 is not modelled; PSYNC/CSYNC/CPOL, TMRxGIF, the CCP special event trigger and PWM use are not either. Timer1 was checked against MDB in `[A110]`; the newer Timer2 is not checked yet (the PIC16F183xx's older Timer2 is, `[A110]`).
* `[A108]` Interrupt entry when the request arrives while the program is running (measured against MDB with `tests/probe/int_first.S`: the first interrupt cutting a chain of 1-cycle or of 2-cycle instructions, six flag phases each: cycle and stacked PC identical; `isr_single`: all 300 entries and the total cycle count identical). The instruction already fetched at the return address is executed first (Fig. 12-2 p.112: Execute PC, then the two NOPs; note 2 p.113: the latency is the same for 1- and 2-cycle instructions); the stacked PC is the one after it, and the vector is reached 3 cycles after that instruction started (2 cycles after a 1-cycle instruction, 1 after a 2-cycle one). A request counts as arriving while running when a peripheral sets a flag that makes it pending (every peripheral sets its flag through `raise_flag`), also when software cleared that flag earlier in the same step; a request that was already pending, or that software made pending (PIE, PIR or PEIE write), is `[A104]`. MDB treats the fetched instruction and the entry as one step (`int_first.S`, CHAIN=1 PERIOD=10: STEPI from the fetched instruction stops at the vector with the entry done; a breakpoint at the stacked PC is not hit before the vector), and so does `step()`. When the fetched instruction is SLEEP it executes as a NOP, PD and TO unchanged (13.2.2 p.139 for any enabled flag set before SLEEP executes; MDB: `tests/probe/sleep_fetched.S`). Not matched yet: a request that arrives while SLEEP executes (MDB reaches the vector about 1000 cycles later, basil-sim wakes at once; `sleep_fetched.S` SLEEPAT=7). back-to-back interrupts where the request arrives in the last cycles of the handler and the main program has 2-cycle instructions (`tests/probe/retfie_phase.S`: later entries differ by 1-2 cycles for most periods; MDB keeps the entry spacing equal to the timer period there). A fresh request whose instruction clears GIE or PIE drops the interrupt. A software clear of a flag in the cycle Timer1/3/5 or the PIC16F183xx's Timer2/4/6 sets it wins, one in the cycle Timer0 or the newer Timer2/4/6 sets it does not (MDB, `[A110]`); a flag cleared and set again within one step comes from a set in a later cycle of that step, or from Timer0/newer Timer2 in the clearing cycle. Not measured: making a group-1+ request pending by setting PEIE (taken as `[A104]` here, like the measured PIE0/PIR0 writes); a peripheral request that arrives while another enabled flag is already pending but not taken (no new request: `[A104]` timing).
* `[A110]` Timer timing measured against MDB (probes run with `tools/probe.py`, which assembles each variant and compares basil-sim with MDB; `tests/probe/t1h_prescaler.S` on PIC16F18346 and PIC16F17146, `tests/probe/t2_f183.S` on PIC16F18346; samples of TMR1L/TMR2/PIR1 every two cycles at two phases, so to the cycle, and the cycle count at `done`): (1) Timer1 counts its first clock one cycle later after TMRxON goes 0 -> 1 than the `[A2]` rule gives for a running timer (both parts; Timer3/5 too, see below); the PIC16F183xx's Timer2 does the same after TMR2ON goes 0 -> 1 (not measured on the newer Timer2, which keeps `[A2]`). (2) With RD16 = 0 a write to TMR1H clears the prescaler on both parts, as DS40002343F 23.3 and DS40001839E 27.3 say (23.6/27.4 "only TMRxL" is RD16 mode). (3) A read of a PIRn register sees a flag that Timer1/3/5 (both layouts) or the PIC16F183xx's Timer2/4/6 sets in the reading cycle, as a timer register read sees the count (`[A2]`). Timer0 (PIC16F17146 and PIC16F18346) and the newer Timer2/4/6 (with TxHLT; PIC16F17146) set their flags after the access instead: a read in that cycle does not see it yet. (4) Accordingly a BCF, CLRF or MOVWF that clears TMR1IF or the 183xx's TMR2IF in the cycle the timer sets it leaves it clear, while one that clears TMR0IF or the newer TMR2IF in that cycle leaves it set. Measured with `tests/probe/t1_poll.S` (both parts), `t2_f183.S` (CLR = 1-3), `t2_poll.S` (PIC16F17146) and `t0_poll.S` (both parts): the clear and the poll swept over 14 phases, cycle count at `done` identical in all variants (Timer1 on the PIC16F17146: the three variants whose clear removes an already set flag wait 65536 cycles for the next overflow and were not completed in MDB). Timer3/5 have Timer1's one-cycle start delay (1), measured with `tests/probe/t135_start.S` (PIC16F18346 Timer1/3/5, PIC16F17146 Timer1/3); their flags are taken to behave like Timer1's (not measured). The data sheets are silent on (1), (3) and (4). A write through an FSR to the EEPROM range is ignored without an extra cycle (4.5.3 gives the cycle for reads only; not measured).
* Not modelled: the watchdog (CLRWDT only sets TO and PD), oscillator and `RSTOSC` reset values, all peripherals but the timers, the ADC, the EUSART and the data EEPROM, Timer1/3/5 clocks other than Fosc/4 and Fosc and the gate, ELF debug information (the compiler emits none for the enhanced mid-range core yet, so `run16` needs the `.S` listing), the Memory Execution Violation reset, NVM/EEPROM/flash writes.

Status: `Basic_Compiler/scripts/exec-test.py --device 16F17146 --engine both` (run from the Basic_Compiler repo) on its `tests/exec_p16` (addressof_byref, addressof_table, delay_1ms, delay_50, delay_us, delay_var, float_random, lib_i2c, lib_pwm, lib_spi) gives MDB's variables and cycle counts exactly. `lib_i2c`, `lib_pwm` and `lib_spi` pass because registers are plain storage, as in MDB-compatible register-protocol tests; they say nothing about the peripherals. `isr_single` also passes now (Timer0/Timer2 interrupts, 262004 cycles, same as MDB). The other five (lib_adc, lib_eeprom, lib_flashwrite, lib_serial, lib_serial2) needed the ADC, NVM and the EUSART (S3-S5); lib_adc, lib_serial and lib_serial2 pass now, lib_eeprom and lib_flashwrite wait for the NVM.
PIC16F18056/76 (device files copied from Basic_Compiler 0.1.152; same `Pic16` core, DS40002325C not re-read for the core): the register-only `Basic_Compiler/tests/exec_p180` programs (lib_i2c, lib_intosc, lib_spi) halt; the others need Timer0/1/2, the ADC, the EUSART or the oscillator registers (`lib_system` reads OSCSTAT-dependent bits). `float_compare`, `lib_floatlib_edge`, `arith_integer` and `arith_word`, which MDB gets wrong on these parts (it ignores writes to 5A0h-5A3h), give the expected results here with identical cycle counts on 16F18056, 16F18076 and 16F17146 (`Basic_Compiler/scripts/exec-test.py --engine sim`; in this repo `tests/pic16_core.rs` only runs a four-instruction smoke program on each of 16F17126/46, 16F18056/76, 16F13145 and 16F15244).
PIC16F183xx: `Basic_Compiler/scripts/exec-test.py --engine both --device 16F18346` gives MDB's variables and cycle counts on `tests/exec_p16` (addressof_byref, addressof_table, delay_1ms, delay_50, delay_ms, delay_us, delay_var, float_random, isr_single 261701 cycles) and `tests/exec_p183` (lib_i2c, lib_pwm, lib_spi, lib_system, lib_timer_f183, pinmode); the same set passes on 16F18326, and on 16F18313 the programs that fit it (addressof_byref, delay_1ms, delay_var, isr_single, lib_timer_f183, lib_system). `exec_p16/lib_i2c` and `lib_spi` report the part's own PPS codes (24/25 on the 183xx; MDB gives the same), not the 17146's in their `' expect:` line. lib_adc, lib_eeprom, lib_flashwrite, lib_serial and `exec_p183_parts/small` need the ADC, NVM and EUSART. After `[A110]` the five 6-bit parts were run again with the same results (16F17146 isr_single 262004 cycles).
* D-SIM-5: with PR2 = 0 MDB never sets TMR2IF on the PIC16F18346 (`t2_f183.S` CON = 04h/06h, PR = 0: TMR2 reads 0 and the poll does not end in 27 million cycles). The data sheet gives the period as PRx + 1 (Register 28-3 p.300) and the match resets TMR2 on the next clock (28.1 p.298), so the sim sets the flag every (prescaler x postscaler) cycles.
* `[A109]` Timer0 OUT (T0CON0.5) on the PIC16 core reads 0 once EN is cleared. MDB (PIC16F13145 and PIC16F17146, probe: three matches, OUT reads 1 while running, `CLRF T0CON0` then `MOVF T0CON0,W` reads 0) does this; DS40002519D 21.3.1 p.227 and the T0CON0 table p.228 say only that OUT is the monitorable output. Before this, OUT stayed at its last value after EN = 0 and `isr_single` (`While T0CON0 <> 0`) never ended on 16F13145 and 16F15244, where the handler's last timer match left OUT at 1 (it passed on 16F17146/18056/76 by an even match count). The count and the postscaler are not changed by this.

* `[A111]` EUSART on the PIC16 core (`periph/uart.rs`, shared with the Q10 model in `periph.rs`; tests `tests/pic16_uart.rs`). PIC16F17126/46 DS40002343F ch.32 p.453-484 describes the module of the Q10 (DS40002043F ch.29): TXIF set while TXEN and nothing is held in TXREG and cleared only by the shifter being busy with a held byte (32.1.1.4 p.456, read-only, software cannot clear it), TRMT (32.1.1.5), a two-deep receive FIFO (32.1.2, p.458), baud formulas of Table 32-2 p.462-463. So the Q10 rules `[A6]`-`[A11]` apply unchanged, and `[A94]` (no clock in Sleep: a character whose Start bit falls then is lost, a transmission in flight resumes after the wake-up). The PIC16 core syncs the EUSART at every access to its registers or to a PIRn register and after every instruction; a flag it raises goes through `raise_flag`, so it is a request arriving while the program runs (`[A108]`). Flag times are therefore the end of the instruction in which they fall, not the cycle: not measured against MDB. MDB's EUSART timing cannot be compared either: `exec_p16/lib_serial` and `lib_serial2` give MDB's variables on 16F17146 but 4248 / 4257 cycles in basil-sim against MDB's 657 / 693 (the Q10 `lib_serial` differs in the same way, 8429 against 15098). Not modelled, as on the Q10: synchronous mode (note), auto-baud and the break character. PIC16 asynchronous RX/TX pin levels and TX polarity are covered by `[A147]`.
* `[A126]` Q41 vectored interrupts, `MVECEN` = 1 (`Pic18::irq_check`; DS40002214G 11.3-11.8 p.113-122; test `tests/xc8_vec.rs` with an XC8 build). The source is the lowest vector number among the pending, enabled flags of the winning priority (Table 11-2: vector = 8 * n + bit of PIRn, checked for PIR0-PIR10); with IPEN = 0 every source has one priority. The ISR address is the 16-bit entry at `IVTBASE + 2 * vector` shifted left by 2; WREG receives the vector number and IVTAD the entry address after the context is saved; INTCON1.STAT follows the interrupts in service (also with `MVECEN` = 0). An entry or ISR address beyond the program memory resets the part and clears nMEMV (PCON1). With `MVECEN` = 0 the high vector is IVTBASE and the low vector IVTBASE + 16 bytes. Assumption: entry takes three cycles after the instruction (the data sheet's fixed latency) with the same flag-timing rule as the legacy entry plus one; not measured against MDB. Not modelled: IVTLOCK (IVTBASE is writable), the access-control sequence.

## CLB (PIC16F131xx DS40002519D ch.29 p.317-336; PIC16F132xx DS40002686B ch.29 p.359-383; `periph/clb.rs`, `tests/pic16_clb.rs`)

* `[A133]` **The netlist is not the bitstream.** On the part the Microchip CLB Synthesizer writes a bitstream to program memory and the NVM scanner loads it into the CLB latches (29.9); neither data sheet gives its layout, so the simulator does not read it. The netlist comes from the `[clb]` section of the stimulus file (`docs/MANUAL.md`), one entry per latch group, numbered as the figures number them (Table 29-1 input values, the 5-bit BLE input selections of Fig. 29-10, Fig. 29-11 outputs, Fig. 29-13 interrupts). A program that relies on the scanner-loaded configuration runs with every BLE output low, and the first write of EN = 1 without a `[clb]` section puts a note in the report. A LUT is `bit(A + 2B + 4C + 8D)`: the data sheet says the four inputs are the address of 16 storage elements and does not say which input is the least significant bit.
* `[A134]` **Input selections and edge detectors** (DS40002686B 29.4.1 p.363-366, Fig. 29-4 to 29-9; DS40002519D 29.4.2 p.321-325). Four ways: bypassed and asynchronous (the level goes straight to the LUTs), bypassed and synchronised (a flop on BLE_clk), edge and asynchronous (the edge sets a latch the LUTs see at once, the next tick clears it), edge and synchronised (the latch is copied to a flop on the tick and cleared: the pulse the LUTs see lasts one BLE_clk). Positive or negative edge. The pins are looked at where the stimulus changes them (cycle boundaries). Sources the model has a value for: CLBIN0-3PPS pins, FOSC as a clock, the CLBSWIN BUSY bit, CCP1/CCP2 and IOCIF at their current level; every other Table 29-1 source (oscillators, timers, PWM, CLC, EUSART, SPI, comparators, HLVD, CLKR) reads low and a note says which.
* `[A135]` **Counter** (29.3 p.361, Fig. 29-2 p.362). A 3-bit counter on BLE_clk. While the reset BLE is high it is 0; otherwise while the stop BLE is high it holds; otherwise, if enabled, it counts up and wraps at 7. Fig. 29-2 shows the eight decodes COUNT = 0..7 going into the "Counter[nx] Output Selection Latches", the text says they pick "a count bit": the model follows the figure, so Counter[x] is high while the count equals the value the netlist gives it. Level or edge sensitivity of stop and reset is not stated; levels are used.
* `[A136]` **Software registers.** CLBSWINU/H/M/L are four plain bytes; a write to CLBSWINL copies all four into holding latches and sets BUSY, the next BLE_clk tick moves them into CLBSWIN and clears BUSY; while BUSY = 1 writes to the four registers are ignored (29.4.2 p.366-367, DS40002519D 29.4.1 p.321: one BLE_clk). With no running clock BUSY stays set. CLBSWOUTH/L (PIC16F132xx) show BLE[15:0]: "only 16 of the 32 BLEs" are available (29.5.2 p.369) and the data sheet does not say which, so BLE[15:0] is an assumption. RDHOLD = 1 captures the outputs and keeps them until it is cleared; 0 shows them as they are. CLBDEBUG0 selects one BLE whose output is DB0 (CLBCON bit 2) and RxyPPS = 3Eh (29.10 p.373).
* `[A137]` **Pins.** RxyPPS = 24h-2Bh (PIC16F131xx, DS40002519D Table 18-2 p.187) or 36h-3Dh (PIC16F132xx, DS40002686B p.207) selects CLBPPSOUT0-7, each one of four BLEs (Fig. 29-11: BLE[4n + sel]); the pin shows it while its TRISx bit is 0. The output enables: PIC16F132xx TRISxyPPS = 1-8 (Register 18.9.3 p.213) and PIC16F131xx OESELn = 8-15 of CLBPPSCONn (Table 29-3 p.326) hand the direction to a BLE, **1 meaning output** and, on the PIC16F132xx, CLBPPS_OE[n] being BLE[4n + 3] (the 131xx table says so; the 132xx only shows the name): neither is stated for the 132xx. Only the ports that have TRISxyPPS registers in the device description take part.
* `[A138]` **Clock and time.** The block runs in Fosc periods (quarter cycles). CLBCLK = FOSC or CLBIN0-3PPS / CLBCLKPPS (a rising edge of the pin is a tick); every other CLBCLK source needs a frequency the model does not carry and leaves the block unclocked with a note. BLE_clk is CLBCLK divided by the netlist's `divider`; the ticks are at multiples of it counted from power-on (the phase after EN = 1 is not known). Sleep: FOSC does not run, so the block does not advance (29.8 p.371); a pin clock in Sleep is not modelled. The flops, the counter, the synchronisers (BUSY too) and the interrupt edge detectors are cleared by EN = 0, CLBMD = 1 (PMD4) and any Reset. The BLE outputs are zero while the block is in Reset. A combinational loop is settled in up to 40 passes; one that does not settle is left and a note says so.
* `[A139]` **Interrupts** (29.7 p.370): CLB1IFn (PIR7) is set by a rising edge of the BLE the netlist names for it; PIE7 and the usual interrupt rules apply. DS40002686B says "if the CLB Interrupt Output is configured" (the Synthesizer): the netlist's `irq` stands for that.
* `[A140]` **Not modelled:** a pin the CLB drives does not set IOCxF/INTF (the model sees only stimulus edges there, as for CCP outputs), and a pin level asked for at a past cycle shows the CLB output as of the last sync; the CLB as the clock, gate, capture or trigger source of Timer0/1/2/3/4, CCP1/2 and the ADC (Table 29-2 p.369), and the other way round for all but the sources in `[A134]`; the auto-configuration at start-up (CLBSU, CPUHALT, CLBSA configuration bits, 29.9); the scanner loading of the bitstream; the CLB Synthesizer's debug outputs beyond CLBDEBUG0. Tests: `tests/pic16_clb.rs` (16F13245, 16F13145).

* `[A169]` PIC16 comparators C1/C2 (PIC16F131xx DS40002519D ch.34 pp.490-500, PIC16F132xx DS40002686B ch.34, PIC16F171xx DS40002343F ch.36;
  `pic16.rs`, `periph/cmp.rs`, `tests/pic16_cmp.rs`). Registers CMxCON0 (EN 7, OUT 6 read only, POL 4, SP 2, HYS 1, SYNC 0), CMxCON1 (INTP 1,
  INTN 0), CMxNCH, CMxPCH, CMOUT (read only). OUT = CxVP > CxVN, inverted by POL; with EN = 0 the comparator gives 0 and POL is applied
  to that, so changing POL raises the interrupt even when disabled (34.2.3, 34.4). CxIF is set on a rising edge with INTP and a falling one
  with INTN. Inputs: PCH 000 CxIN0+ (C1 RA0, C2 RC0), 100 DAC1OUT, 101 DAC2OUT (171xx), 110 FVR_Buffer2, 111 VSS; NCH 000 CxIN0- RA1,
  001 CxIN1- RC1 (RA4 where the part has no PORTC), 010 RC2, 011 RC3, 101 OPA1OUT (171xx), 110 FVR_Buffer2, 111 VSS; the pins are those of
  the 14- and 20-pin pin allocation tables (Table 3-1 and following). FVR_Buffer2 is 1.024 / 2.048 / 4.096 V for CDAFVR = 01 / 10 / 11
  while FVREN is set. The output is C1OUT 0x19, C2OUT 0x1A in the RxyPPS table (18.2). The comparators run in Sleep (34.9): an enabled
  CxIE wakes the part. Assumptions as `[A79]`-`[A82]`: pin voltages come from `[[analog]]` (0 V until set; ANSELx and TRISx are not looked
  at), no offset, hysteresis or response time (the internal output is not latched with the instruction cycle), SYNC is stored and gives a
  note, a DAC or op-amp input reads 0 V with a note. The PIC16F180xx and 183xx comparators (other registers) and the ADC auto-trigger by a
  comparator are not modelled.

## PIC18(L)F2x/4xK22 (DS40001412H; `pic18.rs`, `periph.rs`, `periph/adc.rs`, `periph/nvm.rs`, `periph/ccp.rs`, `periph/uart.rs`)

The sixteen parts PIC18(L)F23/24/25/26/43/44/45/46K22: an older PIC18 with no PPS, fixed peripheral pins and classic peripheral registers. The
core, Access Bank (Access RAM 000h-05Fh, SFRs F60h-FFFh; F38h-F5Fh are banked SFRs, Figs. 5-5 to 5-8 p.72-75), 31-level stack and
vectors 0008h/0018h are those of the Q10. Tests: `tests/exec_k22` of the basil repository (basil's `k22_programs_in_simulator`).

* Interrupts: IPEN is RCON bit 7 (Register 4-1 p.56), not INTCON bit 5, which is TMR0IE here (Register 9-1 p.109). Besides the PIRn/PIEn/IPRn
  groups there are core sources: TMR0 (INTCON 2/5, priority INTCON2 bit 2), INT0 (INTCON 1/4, always high), RB (INTCON 0/3, INTCON2 bit 0),
  INT1 and INT2 (INTCON3 0/3 and 1/4, priorities INTCON3 6/7) (Registers 9-1 to 9-3 p.109-111). Without priorities GIE alone enables the
  core sources and PEIE gates the peripheral ones (9.1 p.106); entry and RETFIE are the Q10's (9.3 p.106). `Pic18::core_irq`, `rcon_ipen`.
* XINST: the setting named ON is 1 here (CONFIG4L bit 6, Table 24-1 p.344), 0 on the Q parts; the core looks the value up by name.
* Timer0 (`Timer0::classic`): one T0CON = TMR0ON | T08BIT | T0CS | T0SE | PSA | T0PS<2:0>; 8-bit mode counts to FFh (no period register),
  16-bit mode buffers TMR0H as on the Q10, prescaler 1:2..1:256 or none, no postscaler or T0OUT, FOSC/4 only (T0CS = 1, the RA4 pin, is
  not modelled, a note), stopped in Sleep (Register 11-1 p.154, 11.2-11.5 p.155-156). TMR0IF is in INTCON (`Flag::find` looks there after PIRx).
* Timer1/3/5 (`Timer1::classic`): no TxCLK or TxGATE; the clock is TMRxCS<1:0> of TxCON (00 FOSC/4, 01 FOSC, 10 the TxCKI pin or, with
  TxSOSCEN, SOSC), the gate source TxGSS<1:0> of TxGCON (00 the TxG pin; 01 Timer2/4/6 match and 10/11 the comparators are not modelled)
  (Registers 12-1, 12-2 p.166-167, Table 12-2 p.158). Timer1's pins are fixed, T1CKI = RC0 and T1G = RB5 (Tables 2, 3 p.6-7); the model
  names a fixed pin as `FIXED_PIN + PPS code` where a PPS register would be. Timer3/5 get no pin (their pins move with T3CMX).
* Timer2/4/6 (`Timer2::classic`): TMRx/PRx, TxCON = TxOUTPS<3:0> (6:3) | TMRxON (2) | TxCKPS<1:0> (1, 4, 16), FOSC/4 only (Register 13-1 p.171).
* EUSART1/2: the Q10 model; the baud registers are SPBRGn/SPBRGHn (the pack's aliases give the other names) (Registers 16-1 to 16-3).
* MSSP1/2: the Q10 model unchanged (the K22's SSPxSTAT/CON1/CON2/CON3/ADD/BUF have the same bits, Registers 15-2 to 15-7).
* ADC (`Adc::k22`): the simple ADC with ADCON2 = ADFM | ACQT<2:0> | ADCS<2:0> and CHS<4:0> an AN number; `[A141]` (Figures 17-3, 17-4 p.292):
  GO, ACQT TAD of acquisition (the input sampled at its end), 11 TAD and one cycle; with ACQT = 0, 10 TAD + 2 TCY. FRC is not modelled.
* FVR: VREFCON0 is the pack's FVRCON alias and has FVREN/FVRST at the Q10's bits 7/6 (Register 21-1 p.332), so the FVR model applies.
* Data EEPROM and program flash (`Nvm::find_k22`, `Pic18::tblwt`): EECON1/EECON2, EEADR(H), EEDATA; 55h, AAh, WR with WREN set before; a
  data EEPROM write `[A143]` 3 ms (TDEW D175 p.430) with the CPU running, then WR clears and EEIF is set; flash: TBLPTR<21:6> picks a 64-byte
  block, FREE erases it, otherwise the 64 holding registers (TBLWT, TBLPTR<5:0>) are written and go back to FFh, the CPU stalled `[A144]`
  2 ms (TIW D183 p.430) (6.5, 6.6 p.95-97, 7.3, 7.4 p.101). `[A142]` the unlock is tracked as `[A31]`. CFGS = 1 is not modelled (a note).
* CCP1..CCP5 in PWM mode (`Ccp::k22`): no EN bit (CCPxM = 0 is off), duty = CCPRxL:DCxB, CCPxM = 111x makes P1A..P3A active low on the
  ECCPs, timer from CCPTMRS0/1 (00 = Timer2) (Registers 14-1 to 14-4 p.198-201); the pins are fixed and two move with CONFIG3H
  (`Periph::route_k22_ccp`: CCP1 RC2; CCP2 RC1/RB3 by CCP2MX; CCP3 RB5 or RC6/RE0 by CCP3MX; CCP4 RB0/RD1; CCP5 RA4/RE2, Tables 2, 3 p.6-8).
  Half- and full-bridge outputs are not modelled (a note).
* CCP1..CCP5 in capture and compare mode (14.1, 14.2 p.174-178, Registers 14-1, 14-2 p.198-200), all five alike, on Timer1, 3 or 5 by
  CxTSEL (11 is reserved: a note). Capture: 0100 falling, 0101 rising, 0110 4th, 0111 16th rising edge of the pin; the prescaler is cleared
  when the module leaves capture mode, not by a change between capture modes (14.1.4). Compare: 0010 toggle, 1000 set, 1001 clear, 1010
  CCPxIF only, 1011 special event trigger: the timer is reset on its next clock without TMRxIF, and CCP5 sets GO/DONE when ADON = 1.
  0001 and 0011 are reserved (off, with a note).
* The CCPx pin belongs to the port unless the module drives it (PWM, 0010, 1000, 1001). Up to 0.2.25 the model gave RC2, RC1, RB5, RB0 and RA4
  (RD1, RE2 on the 40/44-pin parts) to the CCPs all the time, so LATx never reached them.
* `[A185]` An edge the program makes on the CCPx pin is captured (14.1.1 note). The timer value is that of the cycle in which the new level is
  on the pin (`[A147]`); D-SIM-21: MDB takes the value at the start of the instruction that writes the latch, two less.
* `[A186]` Selecting 1001 sets the output latch and 1000 clears it, as MDB does; the data sheet only says that CCPxCON = 0 clears it (14.2.1
  note). D-SIM-21: MDB keeps the latch over CCPxCON = 0 and answers a match in the toggle mode with a short pulse; the model follows the data sheet.
  A match in modes 1010 and 1011 changes neither the pin nor the latch (Registers 14-1, 14-2: the pin is unaffected).
* A special event of CCP5 in Sleep starts no conversion: compare does not work properly there (14.2.5 p.178) and the ADC has a clock only with FRC (17.2.7 p.293), which is not
  modelled. The flag is still set.
* `[A187]` Capture and compare with the timer on FOSC are not allowed (14.1.2, 14.2.2 notes): a note, the model still counts. The false capture
  interrupt after a mode change (14.1.3 "may be generated") is not modelled.
* `[A61]` holds here too: with `tests/probe/ccp_k22.c` MDB shows CCPxIF and the pin changing at TMR1 = CCPR1, and a special event period of
  CCPR1 + 1 clocks, at all 143 timer values both engines looked at. DS80000498K (25/45K22) lists nothing on capture or compare.
  Tests: `crates/picsim/tests/k22_ccp.rs`.
* Oscillator status (`Pic18::osc_status`): OSCCON.OSTS = 1 with SCS = 00, OSCCON.HFIOFS = 1 while the internal block clocks the part,
  OSCCON2.PLLRDY = 1 when the 4x PLL runs (SCS = 00 and PLLEN with FOSC 1000-1111, or PLLCFG with FOSC 0000-0111) (Registers 2-1, 2-2
  p.30-31, Table 2-1 p.28). `[A145]` the oscillators are stable at once (no start-up or PLL lock time) except as `[A157]` gives. `[A146]` the PLL follows Table 2-1:
  FOSC 0000-0111 by PLLCFG only, 1000-1111 by PLLEN only; 2.8.1 p.37 says PLLEN also works "for any of the external oscillator modes",
  which the table does not show for 0000-0111 (to be settled on a part).
* Device files: the PIC18F-K_DFP `impl` masks are wrong for these parts (PIR3, PIE3, WPUB 0; CCP3CON .. CTMUICON 07h), so basil's devgen
  takes the implemented mask from the `access` letters for this pack; `tools/audit/audit_summary.py` checks them against Table 5-2
  (p.79-83), and the known differences are the baselines `tools/audit/baseline/18F25K22.json`, `18F45K22.json` (ADCON0 bit 6 is CHS4 per
  Register 17-1; EECON2 is written by the unlock; TRISE of the 28-pin parts has WPUE3 only; T1GCON's GVAL is bit 2 per Register 12-2).
  Corrected by hand against the data sheet: OSCCON reset `0011q000` (IRCF = 011, 1 MHz, Register 2-1 p.30; the pack gives `0110q000`) and
  TBLPTRU reset `--000000` (Table 5-2).

### K22 against MDB (`exec-test.py --engine both`, MPLAB X 6.35)

* Equal cycle counts: Timer0/1/2 (`lib_timer`), `isr_save`, `events_isr`, `gosub_isr`, `bit_packed_isr`, `lib_pinio`; the device-independent
  programs of basil's `tests/exec` (as on the Q10). `isr_single` differs by 331 cycles (the D-SIM-1 kind: MDB drops prescaler counts around
  TMR0 accesses) and `isr_dual` by 1, with the scratch temp `__ISV1` (a saved value, GPR 11Dh) also different since the D-SIM-2 fix: on the K22 every `isr_dual` entry is 1 cycle later than MDB's from the first one (old and new core alike; the Timer0 flag phase of the K22 model, not examined), so the last interrupt lands on another instruction. The EEPROM write times differ as D-SIM-3 says.
* D-SIM-12: an ADC conversion takes one TAD more in MDB than Figures 17-3/17-4 give: GO to GO clear, polled, with FOSC/64 and ACQT 8 TAD is 305
  cycles in the sim and 320 in MDB, with FOSC/16 and ACQT 20 TAD 125 and 128 (the poll loop takes 3 cycles a pass, so short conversions do
  not separate). The model follows the data sheet.
* D-SIM-13: after a program flash write MDB leaves the 64 holding registers 00h, so a later write of fewer than 64 bytes programs the rest of the
  block to 00h; the data sheet says they go back to FFh after every write (6.6 note p.96), which the model does. basil's `flashwrite` loads
  all 64 on the K22, so it works either way.
* D-SIM-14: MDB does not model OSCCON.OSTS, OSCCON.HFIOFS or OSCCON2.PLLRDY: they read back as written (OSCCON reads 70h after 70h is
  written with FOSC = INTIO67). Programs that wait for them (basil's `intosc`) run in the sim only (`' engine: sim`).

## XC8 debug information (`debuginfo.rs`; tests `tests/xc8_*.rs`)

* `[A130]` XC8's software stack (`-mstack=reentrant`, and the routines `hybrid` puts there; `DebugInfo::shape`, `DebugInfo::frames`, `Pic18::entry_sp`, `Pic16::entry_sp`; test `tests/xc8_stack.rs`). Seen in XC8 4.00 output for the PIC18F27Q10 and PIC16F17146 (`-Wa,-a` listings), not in a Microchip document: a stack variable has `DW_AT_location` = `DW_OP_fbreg k`, and its routine `DW_AT_frame_base` = `DW_OP_addr` of FSR1L (FE1h, 06h); the variable is at FSR1 + k while the body runs. FSR1 points just past the frame; the stack grows upward. The prologue, at the start of the routine, adds the size of the locals (PIC18: `MOVF POSTINC1,F` once per byte, or `MOVLW lo; ADDWF FSR1L,F; MOVLW hi; ADDWFC FSR1H,F`; PIC16: `ADDFSR 1,k`, several for more than 31 bytes). The caller pushes the stack parameters below the frame (`MOVWF POSTINC1`) and the callee's epilogue takes off the locals and those parameters together. A call can be made while the caller has already pushed arguments of an outer call (`mix(loc[0], leaf(loc[1], 5), loc[2])` pushes `loc[0]` before calling `leaf`), so a caller's frame cannot be found from its callee's. The cores therefore note FSR1 whenever a return address is pushed (CALL, RCALL, CALLW, interrupt entry), by return-stack level, and again when the PC reaches the first instruction of `main` (entered with GOTO) or of a routine whose frame base is FSR1L, for the current level (`DebugInfo::entry_points`, `[A132]`); a call's frame base is that value plus the routine's prologue size, given only to a routine whose `DW_AT_frame_base` names the part's FSR1L (with `hybrid`, the routines on the compiled stack have none). An interrupt routine saves FSR1 and loads a separate interrupt stack (PIC18 `LFSR 1,___inthi_sp`, PIC16 `___int_sp` into FSR1; its own locals are compiled, without `DW_AT_frame_base`); the cores mark a return address an interrupt pushed (`entry_irq`), and the routine below is the one containing that address (not the instruction before it, as for a CALL). A routine's parameters may still have fixed addresses (`btemp` registers) when XC8 does not need them on the stack. XC8 stops a PIC18 frame at 128 bytes (error 1465). Assumption: the prologue is the run of FSR1 increments at the start of the routine. On a PIC16, FSR1 is a linear address (2000h + n is byte 20h + n mod 80 of bank n / 80, up to 2FEFh: DS40002343F 9.6.2 p.57, Figure 9-20; `pic16::linear_to_data`), and `DebugInfo::data_view` appends that view to data memory.
* `[A131]` XC8 4.00 writes `DW_AT_high_pc` as a routine's last address (the second byte of a PIC18's final RETURN, a PIC16's final RETURN word: `rec` 0x799-0x7EB in the `xc8_stack_p16` listing has its RETURN at 0x7EB). A one-word routine (an empty `void e(void) {}` on the PIC16F17146) has `high_pc` = `low_pc`. `DebugInfo::from_elf` adds one for the XC8 units, so a PC on a PIC16 routine's final RETURN is in the routine (test `routine_ranges_of_every_xc8_fixture_do_not_overlap`). basil's `high_pc` is already the address after the routine.
* `[A132]` XC8 4.00 at `-Os` and `-O3` (not `-O1` or `-O2`) replaces a CALL followed by RETURN with a jump to the callee: PIC18 `GOTO`, PIC16 `LJMP` (`MOVLP` + `GOTO`). Seen in the `-Wa,-a` listings for the PIC18F27Q10 and PIC16F17146 with `-mstack=reentrant`, not in a Microchip document. A routine that has a frame of its own on the software stack never ends that way (its epilogue follows the call), but a routine without one that pushes the callee's stack arguments does: `hop(a)` = push `0xA5`, push `a`, `GOTO _inner` (fixture `xc8_tail_*`). FSR1 at the CALL of `hop` is then two bytes below where `inner`'s frame starts, so the cores note FSR1 again at `inner`'s first instruction, for the level `hop` was called at (test `a_routine_entered_by_a_tail_jump_has_its_own_frame`). Assumption: when the PC is at the first instruction of a routine with a frame, FSR1 is that call's entry value (a branch back to the first instruction, as in a loop, finds FSR1 as it was at entry).


### Firmware clock timing

`oscillator.rs` derives nominal Fosc from configuration and oscillator registers. Sources checked locally: DS40002043F Table 5-1 and OSCFRQ (PIC18 Q10); DS40002214G Table 12-1, Tables 12-2/12-3 and OSCFRQ (Q41); DS40001412H Register 2-1, Figure 2-2 and Table 2-1 (K22); DS40002343F Table 11-1 and OSCFRQ (PIC16F171xx); DS40001839E Tables 7-1/7-2, Register 7-6 (PIC16F183xx); DS40002195E Table 11-1 (PIC16F152xx); DS40002325C Table 11-1 and OSCFRQ (PIC16F180x6); DS40002519D and DS40002686B oscillator chapters (PIC16F131xx/132xx). The PIC16F183xx table differs: OSCFRQ 3/4/5/6/7 gives 4/8/12/16/32 MHz; source 000 uses the 2x PLL with 8/12/16 MHz inputs. K22 IRCF 000..111 gives 31.25 kHz, 250 kHz, 500 kHz, 1/2/4/8/16 MHz; INTSRC and MFIOSEL choose different oscillators with the same nominal rates. SCS 1x bypasses the primary PLL.

A zero board `fosc_mhz` follows firmware. Positive stimulus, GUI or CLI settings are final Fosc overrides, not external crystal input frequencies. External and reserved selections have no derivable frequency: they retain the family-maximum fallback with a note. Existing Q41 RSTOSC=000 reset register encoding from `config::reset_sfrs` is accepted as HFINTOSC; subsequent source requests use Table 12-2. Frequency transitions are instantaneous, CSWEN and CSWHOLD are respected, and current source/divider registers are read-only. Readiness follows enabled/selected sources immediately. Trim and fail-safe monitoring remain unmodelled; start-up and PLL lock times are modelled for every part with a clock switch (PIC18 Q10/Q41, PIC16 OSCCON1 parts, K22; `[A157]`); the PIC16F152xx and PIC16F18056/76 have no run-time switch. NVM writes already in flight retain their start-time completion cycle.

Board clock segments preserve accumulated elapsed time across frequency changes; the GUI stopwatch and LFINTOSC/SOSC timer phase use those segments. The watchdog carries its elapsed real time through changes. Instruction-cycle event schedules remain cycle-based. Pacing updates between run slices (CLI) or frames (GUI). Tests: `tests/oscillator.rs`, existing watchdog, board, sleep-timer and strict-mode suites.

## PIC16 pin connectivity (`[A147]`, `tests/pic16_connectivity.rs`)

* WPUx enables a weak pull-up on an input; an explicit low stimulus overrides it. Unspecified pins float and default to zero without a pull-up.
  WPU is disabled while a pin is configured as an output, including an open-drain output released high (DS40002343F 16.6 and Register 16.14.5 p.188;
  DS40001839E Register 12-5). ODCONx replaces the high-side driver with a release; a low GPIO, CCP, CLB or EUSART output still sinks
  (DS40002343F 16.9 p.184). External OLED pull-ups also raise released open-drain outputs. The board sees physical levels while PORT/PPS
  digital reads are masked by ANSEL, including on outputs (DS40002343F 16.5 p.181). No voltage thresholds, rise times or contention-current model.
* Timer clock/gate, capture, IOC and INT consumers share resolved pin transitions, so a PPS peripheral output can loop back through a PPS input
  selecting the same pin. GPIO/configuration changes, CCP/CLB changes observed at an instruction boundary, and calculated UART bit transitions reach edge consumers on the following
  instruction clock; this propagation delay is a simulator assumption, not measured against MDB. Two-cycle instructions observe boundary states;
  sub-instruction CCP/CLB pulses are not reconstructed. The compact electrical history retains the preceding state for pending consumers.
* Asynchronous EUSART TX drives idle, Start, LSB-first data (eight or nine bits), Stop and SCKP polarity. SPEN/TXEN enable the selected TX pin's
  driver independently of TRIS (DS40002343F 32.1.1.1-32.1.1.3 p.455-456; DS40001839E 31.1.1.1 p.369). PPS codes: TX1/TX2 = 13h/16h on
  PIC16F131xx/132xx/171xx, 05h on PIC16F152xx, 14h on PIC16F183xx, 0Eh/11h on PIC16F180x6 (the compiler's `lib/serial.bas` and `serial2.bas`
  record the family PPS tables). RXnPPS (RXPPS on PIC16F183xx) selects a resolved digital pin. The receiver detects falling Start edges and samples
  at bit centers using its baud generator; its FIFO, RX9D, ADDEN, FERR, OERR, RCIF and CREN recovery use the existing receiver rules.
  Pin sampling uses one sample per bit rather than hardware majority voting. Transmitter bit boundaries are calculated from the latched frame baud
  and width, including across two-cycle instructions. TX9D is latched with a held TXREG byte. PIC16F183xx uses unnumbered TXIF/RCIF flag names.
* `[[uart]]` and interactive receive streams continue to inject characters directly, independently of PPS, and take precedence over pin sampling while
  queued or receiving. Synchronous mode, auto-baud, wake-on-receive and break generation remain unmodelled. MSSP hardware bus pin waveforms remain
  outside this model (`[A124]`). Tests cover six PIC16 families, GPIO/IOC/Timer0 loopback, PWM-to-Timer0/capture, both EUSARTs, fastest back-to-back
  nine-bit frames, framing errors and overrun recovery, weak pull-ups, ANSEL and open-drain release.

## Stimulus extensions (`stimulus.rs`, `drive.rs`)

These are configurable outside-world models, independent of a particular peripheral's electrical protocol:

* Time strings resolve at load using explicit `fosc_mhz`, TCY = 4/Fosc, rounded up to whole cycles. Firmware clock changes do not reschedule them. Integer cycle syntax remains unchanged.
* `[[clock]]` starts high at `at`, falls after `high` cycles, and repeats every `period`. Edges at or after optional `until` are excluded; the last level remains driven. Static changes win ties; the next periodic edge resumes the clock. `Drive` merges periodic and static times lazily; Sleep deadlines see the next periodic edge.
* `[[uart_device]]` matches suffixes of completed TX bytes, including overlapping matches, and schedules eight-bit valid-Stop RX frames after `delay` from the last Stop bit. The shared EUSART and Q41 UART models call the same matcher. Reply reception follows the existing baud, FIFO and receiver-enable rules. An aborted transmission does not reach the matcher.
* I2C `mode = "memory"` on either PIC18 host has 256 registers, a wrapping eight-bit pointer, and immediate writes. Each write address arms pointer selection by the next byte; following bytes write sequentially. Read addresses preserve the pointer, including across Stop/Restart. `readonly` acknowledges and advances past writes while preserving memory. This models a simple register device, without stretching or EEPROM programming delays.
* Explicit simulator Reset reconstructs these models from the stimulus. Coverage: `tests/stimulus_extensions.rs`, `tests/mssp.rs`, `tests/i2cq.rs`, `tests/timer_sleep.rs`, and `drive` unit tests.


## Q41 DMA and peripheral coverage

Sources below are the locally supplied DS40002214G. Tests are `tests/q41_dma.rs` and
`tests/q41_peripherals.rs`; all six 04/05/06/14/15/16Q41 variants are exercised.

* `[A148]` DMA (`dma.rs`, ch.16 pp.246–282): four DMASELECT banks, EN initializes SPTR/DPTR from
  SSA/DSA and SCNT/DCNT from SSZ/DSZ (Table 16-3 p.251). Each byte has a source read and destination
  write (16.3 p.248); XIP identifies the retained buffer between them. Both counters decrement on a
  completed transaction; a zero reloads its pointer/count, sets its interrupt and clears DGO; SSTP/DSTP
  also clear SIRQEN (16.3.3–16.4 pp.250–254). Soft stop retains state; EN clear discards XIP and the
  next enable reloads. AIRQ clears DGO/SIRQEN/AIRQEN and raises DMAxAIF. Repeated edge requests during
  DGO set DMAxORIF without stopping; level requests do not overrun (16.7 pp.255–256).
  Flag::set records hardware request pulses independently of whether the PIR bit was already set;
  IOC summary/status refreshes do not create extra pulses. RX/TX requests sample UART/SPI/I2C status.
  Table 16-6 pp.279–280 supplies vector numbers, including PWM parameter requests 58h–5Dh.
  Arbitration follows `[A152]`. One bus phase costs one instruction cycle, shared with the CPU where
  the required bus is free. DMA-only mirrors (Fig.16-2 pp.249–250) remain unmodelled. A stop takes
  effect at the next simulated phase rather than reconstructing the hardware extra-cycle pipeline.
  Zero message size wraps a 12-bit counter. Unimplemented flash/EEPROM reads return FFh. DMA pauses
  with Fosc in Sleep, runs in Idle, and resets with the part. Transfers into SFRs use CPU read/write
  dispatch, including FIFO and timer side effects; DMA control-register cross-access is diagnosed.

* `[A149]` Shared Q41 CCP/comparator/CWG/CLC: Table 21-2 pp.323–324 maps CLC1–4 to PPS 01h–04h,
  CWG1A–D to 05h–08h, CCP1 to 09h, PWM outputs to 0Ah–0Fh and comparators to 19h/1Ah. Internal signal
  numbers stay private to the shared models and are translated at pin routing. CCPTMRS0 (ch.29 p.440)
  selects Timer1/2 or Timer3/4; Q10 CCP rules A61–A63 and their stated limits apply (Q41 ch.28).
  Comparator input pins follow the Q41 package pin tables pp.6–9 and selections in ch.43 pp.787–788;
  Q10 assumptions A79–A81 still apply, with Q41 positive RA0/RC0 and negative RA1/RC1/RC2/RC3.
  CLCSELECT and CLCn banks (ch.22) retain independent configuration/state; gate/logic rules A83–A87
  apply, with Table 22-2 p.341 input numbers. Supported inputs are pins, CCP, modelled PWM, CMP, CLC
  and CWG; other sources read low and are diagnosed. CWG Table 31 input selection p.490 and shutdown
  table p.493 differ from Q10: comparator shutdown enables are AS3E/AS4E. Other existing CWG
  assumptions A73–A78 apply. Timer/CLC shutdown sources remain unmodelled. PMD bits are discovered
  from the device descriptions.

* `[A150]` Q41 PWM (`periph/pwmq.rs`, ch.30 pp.441–465): independent 16-bit counter, two outputs per
  module; FOSC clock 2, prescale CPRE+1, postscale PIPOS+1. Left aligned has count < P; right aligned
  is active for P clocks at the end of PR+1. Compare-pulse lasts one clock; compare-toggle changes
  state on each parameter match. Polarity applies even while disabled; push-pull alternates periods.
  PR/P1/P2 load on EN and on period reload with LD; PWMEN/PWMLOAD mirror the control bits (30.5–30.6
  p.452). GIR stores parameter events and GIE gates the aggregate PWMxIF; PWMxPIF follows the period
  postscaler (30.7 pp.452–453). DMA parameter requests are independent of GIE. Non-FOSC clocks and external reset/load sources are diagnosed as unmodelled. **Assumption:** no
  three-clock load exclusion or register propagation delay; outputs are scheduled at Fosc-tick
  resolution and are not validated against silicon.

* `[A151]` Q41 CRC (`periph/crcq.rs`, ch.13 pp.201–220): PLEN/DLEN+1 cover 1–32 bits; polynomial
  constant term always 1, seed in CRCOUT, input order follows SHIFTM; the examples at p.203–204 and
  independent standard check values are regression targets. CRCDATAL commits the assembled input
  word; another word may wait in the data buffer. BUSY/FULL are read only; BUSY falling sets CRCIF.
  SETUP selects accumulator/shifter/polynomial in their shared address window. The diagram and pack
  put SETUP at bits 3:2; the prose incorrectly says 4:3, overlapping ACCM. **Assumption:** one bit per
  instruction cycle, paused with GO or Fosc stopped; timing is not measured. PMD/EN disable discards
  pending data. The scanner and arbitration are covered by `[A156]`; exact Q-clock and NVM-busy ordering remain outside the model.


## Q41 priority arbitration and PIC16 standalone PWM

* `[A152]` System arbiter (`dma.rs`, `pic18.rs`; DS40002214G 7.1–7.2 pp.25–27,
  7.7.1–7.7.5 pp.35–39, CONFIG2 PR1WAY p.45; ch.16): priorities 0–7, lower wins.
  Ties favor ISR, MAIN, DMA1, DMA2, DMA3, DMA4, scanner (Table 7-1). MAINPR/ISRPR
  select the CPU priority according to interrupt context. PRLOCK starts unlocked and DMA
  cannot access memory until locked. Writes 55h, AAh, then 0/1 change PRLOCKED; priority
  writes while locked are ignored. PR1WAY prevents unlocking after the first lock until reset.
  **Scheduling assumptions:** high-priority DMA occupies a whole instruction cycle per
  read/write phase; interrupts are checked after that phase. Low-priority DMA shares unused
  data-bus cycles of literal/control instructions; taken branch/skip flush cycles free flash
  and data buses. EEPROM reads can share CPU cycles. MOVFF/MOVFFL/LFSR/TBLRD/TBLWT
  reserve their multi-cycle buses conservatively; arbitrary file writes to PCL are not classified
  as branch bubbles. Idle frees all buses, Sleep stops the DMA clock. CPU instructions remain
  atomic: shared DMA actions commit at the instruction boundary, before peripheral sync and
  interrupt dispatch. Scanner priority contention is covered by `[A156]`; no Q-clock bus ordering or NVM-busy arbitration is claimed. DMA-only register mirrors and DMA control-register cross-access remain unmodelled.
  Tests: `q41_dma.rs` covers lock/one-way/reset, competing channels and ties, CPU progress,
  flash/data bubbles, ISR preemption and Sleep/Idle.

* `[A153]` PIC16 standalone 10-bit PWM (`periph/pwm16.rs`, `pic16.rs`): DS40002519D
  ch.26–27 pp.285–295; DS40002195E ch.23 pp.209–216; DS40001839E ch.23 and ch.30;
  DS40002325C PWM chapter. EN/POL/OUT are bits 7/4/5, OUT is read only. Duty DCH:DCL[7:6]
  latches at timer rollover (independent of interrupt postscale), period is 4*(PR+1)*Tosc*prescale,
  pulse width duty*Tosc*prescale. Unlike the CCP model's MDB-specific `[A128]`, no extra count
  is added to the pulse. PWMTMRS fields PnTSEL choose Timer2/4/6 (01/10/11); absent selector
  means Timer2; 00 selects none. PPS codes: 131xx PWM1/2 = 2Ch/2Dh (Table 18-2 p.187);
  152xx PWM3/4 = 03h/04h; 180x6 PWM3/4/5 = 0Bh/0Ch/0Dh; 183xx PWM5/6 = 02h/03h.
  **Assumptions/limits:** pins and OUT sample instruction boundaries; fractional-cycle falling
  edges round up. POL affects OUT and the pin; EN/PMD off forces low. Timer stop and Sleep
  freeze the remaining pulse duration; timer modes other than free-running Fosc/4 hold the
  waveform with a note. Timer source 00 leaves a held output. No hardware validation claimed.

* `[A154]` PIC16F17126/46 (DS40002343F ch.29 pp.342–366) and PIC16F132xx
  (DS40002686B PWM chapter) use the shared 16-bit PWM engine (`periph/pwmq.rs`),
  with rules/limitations `[A150]`. PPS codes 0Bh–0Eh are PWM1P1/P2 then PWM2P1/P2.
  Period and enabled GIR parameter flags raise native PIC16 interrupts; aggregate PWMxIF
  follows GIR & GIE. PMD disables/resets internal counters; Sleep parks the FOSC clock and
  holds output. PIC16 only samples the final output at instruction boundaries, unlike the
  PIC18 Fosc-tick pin log; sub-cycle pulses are not visible to pin-connected peripherals.
  Tests `pic16_pwm.rs` cover both output designs, multiple families/modules, buffering,
  polarity, prescale/postscale, timer choice, flags, interrupt dispatch, PMD, Sleep and reset.

* `[A155]` PIC18 pin connectivity (`periph.rs`, `periph/uart.rs`, `periph/quart.rs`,
  `periph/mssp.rs`; tests `pic18_connectivity.rs`). GPIO configuration and output state are
  retained across instruction boundaries. Resolved GPIO and peripheral output changes reach
  timer clock/gate inputs, CCP capture and IOC/INT inputs on the following instruction clock.
  External stimulus edges retain their specified cycle. Peripheral output edges between clocks
  round up before propagation; pulses entirely between instruction clocks are not captured.
  PORT and board readback show the current physical output immediately, with ANSEL masking
  digital PORT/PPS inputs. Open drain releases high and sinks low; external pull-ups are needed
  on a released output (the internal WPU remains disabled for an output).
  Q10 EUSART TX1/2 PPS codes are 09h/0Bh; K22 uses its fixed UART pins. SPEN and asynchronous
  TXEN enable the EUSART pin driver, overriding TRIS. RX samples RXxPPS (K22 fixed RX) at bit
  centers, sharing the existing FIFO, framing, ninth-bit and overrun handling. SCKP inverts TX.
  Q41 UART1/2/3 use TX PPS codes 10h/13h/16h and UxRXPPS, retain TRIS control, and apply
  TXPOL/RXPOL, data/parity/address width and stop-bit settings. Byte stimuli and UART replies
  keep their direct receiver interface and take precedence over pin reception.
  MSSP SPI drives SCK/SDO through PPS and output TRIS, MSB first with CKP/CKE timing. Without
  an explicit `[[spi]]` byte client, SDI samples the selected SSPxDATPPS pin (K22 fixed SDI).
  Explicit SPI clients keep their byte-level response interface. I2C drives open-drain SCL/SDA
  for Start, Restart, Stop, transmit, receive and acknowledge operations. The corresponding
  PPS input and output must select the same pin; I2C takes output-enable control with TRIS set.
  K22 uses its fixed MSSP pins. The pin log includes serial transitions in Fosc ticks, including
  SPI half-cycle clock edges. Serial clocks and in-flight output levels pause in Sleep.
  Limits: I2C clients remain byte-level devices; arbitrary external pin-driven I2C clients,
  clock stretching by a client device and arbitration/collisions are not modelled
  (the client mode runs against a byte-level `[[i2c_host]]` whose waveforms reach the pins, `[A160]`, `[A164]`; the SPI client modes against a
  byte-level `[[spi_host]]`, only SDO on its pin, `[A194]`). Byte-level
  I2C stimuli retain their existing abstract bus interface even without physical routing;
  board I2C devices still require their configured wiring. SPI SMP does not change sampling
  (SDI is sampled at the end of each bit). No hardware validation is claimed.


## Validation extensions (2026-11-17)

* `[A156]` Q41 scanner (`periph/crcq.rs`, `dma.rs`, `pic18.rs`): DS40002214G
  13.7–13.12 pp.207–220 and 7.1–7.2 pp.25–27. SCANEN/SGO require CRCEN/CRCGO;
  clearing CRCGO clears SGO. SCANLADR advances through inclusive SCANHADR;
  a falling SGO sets SCANIF, separately from CRCIF when shifting finishes.
  MREG selects flash or EEPROM offsets. SCANMD prevents transfers. PRLOCK must
  be locked; lower SCANPR wins against MAIN/ISR/DMA, ties favor the CPU and DMA.
  Low-priority flash scans use branch-flush cycles; EEPROM scans may share CPU
  cycles. BURSTMD keeps requesting the bus while CRC is full, preventing lower
  priority CPU progress; higher-priority CPU/DMA can still preempt it. TRIGEN
  gates data fetch on the selected level. Supported trigger sources are
  LFINTOSC (31 kHz nominal), Timer0 OUT and CLC1–4; others wait with a note.
  **Timing assumptions:** one byte per granted instruction cycle, assembled
  little-endian into DLEN+1 bits (1–32); a final short word is zero-filled. Reads
  beyond implemented memory return FFh. CRC still shifts one bit per cycle.
  Register accesses occur at instruction boundaries; BUSY has no sub-cycle
  observability. No Q-clock ordering, NVM-busy arbitration or silicon validation
  is claimed. Sleep stops the scanner/CRC clocks; Idle permits bus work.
  Tests: all six Q41 parts, standard CRC-16 vector, flash/EEPROM, 32-bit input,
  lock, CPU priority, DMA ties, burst reservation, trigger/abort/PMD.

* `[A157]` Shared 16-bit PWM alignment (`periph/pwmq.rs`): DS40002214G
  30.1.2.3–30.1.2.4 pp.446–447, 30.5 p.452, GIR pp.460–461. Center alignment
  uses two PR+1 counter periods; output i is active for 2*Pi clocks centered on
  the intervening reset. Parameter flags and DMA requests follow both output
  transitions. LD takes effect on every second reset. Variable alignment sets
  both outputs at P1 and clears them at P2, retaining state across period wrap;
  simultaneous matches clear (modelling choice). Period interrupt postscale
  still counts timer resets. Existing A150/A154 clock, load-latency and pin
  sampling limits apply. Tests cover complete centered/wrapped waveforms,
  parameter/period flags and both PIC16 16-bit PWM families.

* `[A158]` K22 watchdog (`periph/wdt.rs`, `pic18.rs`): DS40001412H CONFIG2H
  p.347, 24.3–24.4 pp.354–355. WDTEN 00 off, 01 awake-only, 10 SWDTEN, 11 always.
  WDTPS selects a 1:2^n postscale, n=0–15. Nominal period is 4 ms times postscale
  (idealized, no oscillator tolerance). SLEEP/CLRWDT/OSCCON.IRCF changes clear
  the counter. Awake timeout resets while retaining RAM; Sleep timeout resumes
  at the following instruction. TO/PD use RCON bits 3/2, separate from STATUS
  arithmetic flags. Tests cover F/LF and 28/40-pin parts, reset, Sleep,
  software enable, CLRWDT, postscale and IRCF clearing.

* `[A159]` K22 external interrupts/IOC: DS40001412H 9.8–9.9 pp.122–123,
  10.3.2 pp.132–133, IOCB p.153. INT0/1/2 sample fixed RB0/1/2 using INTEDG0/1/2;
  flags and enables in INTCON/INTCON3 participate in Sleep wake-up independently
  of GIE. IOCB<7:4> compares input pins against the last PORTB read/write latch.
  A mismatch sets/reasserts RBIF; a port access acknowledges the baseline,
  then software clears RBIF. Peeks and MOVFF do not acknowledge it. MCLR retains
  the mismatch baseline. Instruction-boundary sampling does not reconstruct
  Q2 read/edge collisions or enforce the datasheet's one-instruction gap before
  RBIF clear. Tests cover rising/falling edges, Sleep, persistent mismatch,
  peek and MOVFF behavior.

* PIC16F18056/76 PCON0 mask: DS40002325C 10.12.2 p.76: bit 5 is
  unimplemented. Both descriptions use DFh, fixing the compiler `lib_system`
  regression (raw flags 29, cleared flags 31). The field list already omitted
  bit 5; the generated implemented mask had incorrectly included it.

* D-SIM-15: Q10 computed PCL writes cost one fewer cycle in MDB than the
  datasheet requires. `tests/probe/pcl_cycles.S` executes MOVLW 0, ADDWF PCL,F
  and NOP before `done`: basil-sim reports 4 cycles, MDB 6.35 reports 3, and
  all eight sampled RAM bytes agree. DS40002043F 11.2.2 p.114 and the
  instruction-summary timing note 3 p.630 require an extra cycle when the PC changes.
  The simulator retains that flush cycle. The three `select_dense*` programs'
  cycle differences are consistent with this defect; their declared results
  pass under the simulator. Reproduce with `tools/probe.py`, a PIC18-Q DFP
  override, and the probe's dummy define as recorded in the regression report.

## Q10 full-snapshot differential (2026-11-18)

`scripts/gpr_snapshot.py` compares every general-purpose RAM byte listed in the device file (3615 on the 18F27Q10), not only
declared results, after running each program to `__halt` in both engines. Results and classification: `MDB-DIFFERENTIAL-2026-11-18.md`.

* D-SIM-15 (extended): the cycle differences of `lib_spi_pins` (+128) and `lib_pwm_pins` (+528) are also the computed-PCL
  flush cycle. `lib_pwm_pins` executes `addwf PCL,f` exactly 528 times in the sim (`--trace`), its whole difference; a
  single `SpiInit` with a run-time pin differs by 1 cycle (`tests/exec` copies in the report), with a constant pin by 0.
* D-SIM-16: after `CLRF T0CON0`, MDB keeps a Timer0 prescaler count from the earlier run, so a 16-bit Timer0 restarted at
  1:1 counts one more in its first cycles. The sim clears the prescaler on a write to TMR0L, T0CON0 or T0CON1 (DS40002043F
  19.2.4 p.297), all of which `Timer0Start16` does. `tests/probe/t0_read_phase.S` (`PRE` = NOPs spent in an earlier 1:2 run
  before the stop; `READ=2 NOPS=0`): the byte read at 20h is 2 in the sim for every PRE; MDB gives 2, 3, 2, 3, 3 for PRE = 0, 1, 2, 3, 5
  (an odd PRE leaves an odd prescaler count). Re-run 2026-11-18 with PRE = 0..8: MDB reads 2 for even PRE and 3 for odd PRE; with PRE = 1
  and NOPS = 0..4 it reads 3, 4, 5, 6, 7 against the sim's 2..6, so the leftover is a constant +1 that does not decay, as if MDB's
  1:2 prescaler phase is simply not reset by the CLRF/MOVWF writes to T0CON0, T0CON1 and TMR0L. (The cycle counts MDB prints for this probe are
  not meaningful, see below.) Same family as D-SIM-1; it makes `exec/lib_timer` `LT_A` 2 against 3
  (4 against 5 at `-O0`) with identical cycle counts, the only snapshot difference at equal cycles. (`tools/probe.py`
  compares the cycle count at `done` too, which does not stop on this PIC18 probe; read the 20h byte only.)
* D-SIM-17: MDB's EUSART transmitter takes about 1.8 times the data sheet's character time. The data sheet gives one Start
  bit, eight data bits and one Stop bit, each 1/baud (DS40002043F 29.1.1.1 p.504), 10 bit times; `SerialInit` then
  `SerialWriteByte` n times and `SerialFlush` at 64 MHz give, sim against MDB: 115200 baud 1 byte 1419 / 2529, 2 bytes 2810 / 5033,
  3 bytes 4202 / 7535; 9600 baud 1 byte 16699 / 30034, 2 bytes 33372 / 60042. The sim's step per byte is 10 bit times;
  MDB's is about 18. This is the whole cycle difference of `lib_serial` and `serial_word_digits`. 
  Probe `tests/probe/eusart_char.S` (Q10, one character written to TX1REG, passes of a 7-cycle loop counted until TRMT; the same
  code in both engines, MDB's stopwatch not used), 2026-11-18. Data sheet: BRG base clock FOSC/64 (BRG16 = 0, BRGH = 0), FOSC/16
  (BRG16 = 0, BRGH = 1 and BRG16 = 1, BRGH = 0, p.515), FOSC/4 (BRG16 = 1, BRGH = 1, TXxSTA BRGH p.530); bit time = base divisor x (n+1)
  Fosc clocks, divisor/4 x (n+1) instruction cycles.
  * BRG16 = 0 (both BRGH): MDB and the sim give identical counts for n = 3, 15, 63, one and three characters, TX9 0 and 1 (TX9 adds one bit time).
  * BRG16 = 1, BRGH = 1: MDB takes 18 (n+1) cycles per character (n = 3: 77, 7: 147, 15: 294, 63: 1155, 255: 4613, 300: 5418), the
    sim 10 (n+1). MDB's bit time is the data sheet's, the character is 18 bit times long; TX9 adds one bit time in both.
  * BRG16 = 1, BRGH = 0: MDB takes 288 (n+1) cycles (n = 3: 1155, 15: 4613, 63: 18438) = 18 bit times of 16 (n+1) cycles, i.e. the
    FOSC/64 base clock instead of FOSC/16; the sim takes 40 (n+1) (10 bit times of 4 (n+1)), as the data sheet.
  So the 1.8 of `lib_serial` (BRG16 = 1, BRGH = 1) is 8 extra bit times per character whenever BRG16 = 1 (a 16-bit BRG treated as 16
  data bits, 1 + 16 + 1 = 18, is a guess that fits both the count and TX9; not shown), and BRG16 = 1 with BRGH = 0 has a base clock four
  times too slow in MDB. The sim stays on the data sheet.
  K22 (PIC18F25K22, DS40001412H Table 16-3 p.272, Table 16-6 p.276, same formulas; `eusart_char.S` with `K22=1`): the same result, pass for pass.
  BRG16 = 0: identical in both engines (n = 3, 15, 63; TX9 adds one bit time). BRG16 = 1, BRGH = 1: counts 42 (n = 15) and 165 (n = 63)
  in MDB against 23 and 92 in the sim, TX9 and a second character add 9 and 165 passes as on the Q10; BRG16 = 1, BRGH = 0: 659 and 2634 against
  92 and 366. So the defect is in MDB's EUSART model of both the Q10 and the K22. Receive side and the PIC16 and Q41 UARTs not probed.
* D-SIM-18 (decided: the sim stays, MDB differs from the data sheet; silicon not measured): on the Q10 one ADC conversion (`ADCON2` = A0h | ADCS 31, FOSC/64, polled `GO`) takes 289 cycles in the sim
  and 247 in MDB, 42 less (a repeated `AdcRead(13)`; the first call, which also selects the channel, differs by 84).
  This is the opposite sign to D-SIM-12 (K22). `lib_adc` (717 / 633, 84 = two conversions) and `lib_adin` (1345 / 1177, 168 = four) differ by whole multiples of it. Probe `tests/probe/adc_q10.S`
  (cycles from setup to GO clear, 22 of them fixed; ADCLK 31 = TAD 16 cycles at 64 MHz): ACQ = 0: sim 206, MDB 236; ACQ = 5: sim 284, MDB 242;
  ACQ = 100: sim 1805, MDB 335; ACQ = 255: sim 4286, MDB 491. So MDB counts ADACQ in instruction cycles (about 1 per count whatever ADCLK is)
  and the sim in ADC clocks. ADPRE ≠ 0 with ADACQ = 0 adds about 256 cycles in MDB (the maximum acquisition, which the Q10 data sheet does not state;
  the Q41's does, 8192 Fosc clocks), the sim adds ADPRE clocks. With ADACQ = 0 the conversion is 13.5 TAD - 2 cycles in MDB (ADCLK 7/15/31/63: 52, 106, 214, 430 cycles),
  11.5 TAD in the sim. Data sheet DS40002043F: ADPRE and ADACQ (33.7.9, 33.7.10 p.575-576) are "number of ADC clock periods", but Figure 33-2 p.550
  labels the same intervals "1-255 TCY"; 33.1.4 p.549 gives 11.5 TAD per conversion and AD22 p.705 gives 11 + 3 TCY in TAD (GO set to GO clear).
  The register text is the normative one and the sim follows it; MDB's 13.5 TAD matches neither conversion figure and its acquisition matches the figure
  only. The sim's 11.5 TAD is 5 cycles above AD22 at TAD = 16 cycles; not changed (the two data-sheet figures disagree). Settle on silicon with
  an `ADACQ` sweep before changing the sim.
* D-SIM-19: with `RSTOSC = HFINTOSC_64MHZ` MDB's `SysClockHz` returns 0 (the `lib_system` test comment says MDB leaves the oscillator
  registers at 0 after reset; not re-measured here), the sim returns 64 000 000 because it loads them from the configuration
  (commit ec40006). Data sheet check (DS40002043F Table 5-1 p.53, OSCFRQ 5.6.5 p.58): CONFIG1[RSTOSC] = 000 gives the SFR reset values
  NOSC/COSC = 110 (HFINTOSC), NDIV/CDIV = 0000, OSCFRQ = 64 MHz (HFFRQ 1000 = 64), so the registers are not 0 after reset and
  MDB's 0 contradicts the data sheet; the sim is right.
  `lib_system` differs in `SysClockHz`'s result bytes (GPR 16h-18h at `-O0`) and by 128 cycles; the MDB value 0 is measured by the
  snapshot, that it is *because* the oscillator registers read 0 is the test comment's statement, not shown here. Do not change the sim from this entry alone. Its declared
  results do not include the value, the test's own comment on this ("the simulator does not load the oscillator registers") is out of date.
* MDB does not complete the library's MSSP, oscillator-ready and RTCC/I2C waits, so its programs end by timeout: `lib_spi` has
  `SpiStatus` 1 (timeout) in MDB and 0 in the sim, and the cycle counts of `lib_spi`, `lib_i2c`, `lib_aht30`, `lib_rtcc`, `lib_intosc`
  and `lib_intosc_div` are millions in MDB against hundreds or thousands in the sim (D-SIM-14 covers the oscillator-ready bits).


### Clock switch timing, PIC18 Q10/Q41, PIC16 and K22 (`[A157]`)

Code: `oscillator.rs` (`write_at`, `request`, `poll`, `k22_request`), `pic18.rs` and `pic16.rs` (`osc_poll`, `osc_event`). Tests: `tests/oscillator.rs`, `tests/k22.rs`.

* A write of NOSC/NDIV that differs from COSC/CDIV starts a switch: the old clock keeps running, COSC/CDIV stay, ORDY (OSCCON3 bit 4) is 0 until the switch completes. When the new source is ready NOSCR rises and CSWIF is set (Q10 PIR1 bit 6, Q41 PIR0 bit 3, the PIC16 part's own PIRx bit); with CSWHOLD = 0 the switch completes there (OSCCON2 = OSCCON1, ORDY = 1, NOSCR = 0); with CSWHOLD = 1 NOSCR stays 1 until software clears CSWHOLD or copies COSC into NOSC (DS40002043F 5.3.1 p.48, Figures 5-6/5-7 p.49, 5.6.3 p.56; DS40002214G 12.2.2-12.2.3 p.185). ORDY and NOSCR are read only.
* A divider-only change is ready at once (5.3.1 p.48). A switch does not complete in Sleep (Fosc stopped); in Idle (IDLEN = 1) Fosc runs and it completes (the data sheet rule is stated for Sleep only, so Idle is an inference); on wake it completes on the first step with CSWHOLD = 0 (5.3.3 p.49; the hold-set wake rule, "new clock requested again", is approximated by NOSCR being set again). A reset or a program load abandons a switch.
* Start-up time of the new source: EXTOSC with LP/XT/HS (FEXTOSC 0-2): the OST counts 1024 oscillations (5.2.1.3 p.44, RST05 p.704); EC modes: none (5.4.4 p.51); the 4x PLL (NOSC 010) adds 200 us once its input is ready (PLL03 p.701; DS40002214G PLL03 p.900, 12.2.4 p.185). Time passes at the frequency the part runs at when NOSC is written.
* `[A157]` assumptions: the data sheets give no start-up time for HFINTOSC, LFINTOSC or SOSC, so those are ready at once; the external oscillator frequency is unknown, so the OST uses the stimulus/CLI Fosc override, else the family maximum; the 200 us is the typical value. OSCSTAT shows the current source only (EXTOR/HFOR/PLLR of the pending source are not shown while it starts). The oscillator-fail (FSCM) path "PLL fails to lock" is not modelled. 
* PIC16 parts with OSCCON1/OSCCON3 (PIC16F171xx, F131xx/F132xx, F183xx) follow the same rules: DS40002343F 11.2.3-11.2.5 p.93 and DS40001839E 7.3 p.85-87 give the NOSCR/ORDY/CSWIF/CSWHOLD sequence, the Sleep rule and abandoning a switch; the OST is 1024 oscillations (DS40002343F 11.1.1.3 p.87, DS40001839E 7.2.1.3 p.82) and PLL03 gives 200 us (DS40002343F p.631, DS40002686B p.606, DS40001839E Table 35-9 p.425). NOSC codes: EXTOSC 111, EXTOSC with the 4x PLL 010 (001 on the F183xx); the F183xx also has HFINTOSC with the 2x PLL (000), given the same 200 us (`[A157]` assumption: the data sheet lists one PLL lock time). The PIC16F131xx data sheet (DS40002519D 11.1.3 p.89) states the OST rule but its electrical table was not found with a PLL03 row: the 200 us is taken from the same module in DS40002686B. A PIC16 switch is held, not completed, while the part sleeps (DS40002343F 11.2.5 p.93); CSWIF rises through the ordinary interrupt-flag path.
* K22 (no NOSC/ORDY): a write that changes SCS, the INTOSC enable (IRCF/INTSRC/MFIOSEL) or the PLL keeps the old clock and the old OSTS/HFIOFS/PLLRDY until the new clock is ready (DS40001412H 2.11.3 p.40, Figure 2-9 p.41): LP/XT/HS take TOST = 1024 oscillations (Table 27-11 p.440); the PLL on an external oscillator adds TPLL, about 2 ms (Figure 2-9 note p.41, 2.10 p.38, Table 2-2 p.32); the HFINTOSC/MFINTOSC takes TIOBST = 0.25 ms typical (Table 27-11 p.440) when it was not already running; an IRCF change inside the running INTOSC is immediate (3.2.3 p.45); writing the old selection back abandons the request. `[A157]` assumptions: the secondary oscillator, LFINTOSC, EC and RC have no stated start-up time and are ready at once; PLLEN on an INTOSC has no stated lock time and is immediate; the 2 old + 3-4 new cycle pause of the glitch-free switch (2.11 p.39) and the Sleep/two-speed start-up interaction are not modelled; Fosc of an external crystal is the stimulus/CLI override, else the family maximum.

## dsPIC33CK core (`dspic*.rs`, `machine_ds.rs`; dsPIC33CK64MC105 DS70005399D, CPU FRM DS70005158C, PRM DS70000157G)

What is modelled: the whole dsPIC33C instruction set (`dspic_isa.rs` decodes and disassembles it; `dspic_exec.rs` runs it): the MCU
group, `BFEXT`/`BFINS`, `MOV.D`, the table instructions, `DO`/`REPEAT`, the divides (done in the first pass of the `REPEAT`; a
divisor of 0 is the math error trap), `CTXTSWP` (alternate W arrays, no automatic switch on interrupts), and the DSP engine
(`dspic_dsp.rs`: MAC, MSC, MPY, MPY.N, ED, EDAC, MOVSAC, CLR with X/Y prefetch, modulo and bit-reversed addressing, accumulator
write-back, LAC/SAC/SFTAC/NORM/MAX/MIN, CORCON rounding, saturation and fractional/integer modes). Exceptions (`dspic_exc.rs`): the six
traps with their IVT vectors, interrupts by IRQ number (`IFSx`/`IECx`/`IPCx`, vector at `0x14 + 2 * IRQ`), `DISI`, `GIE`, `INTTREG`, Sleep
and Idle. Peripherals with a model: I/O ports (`PORTx` reads the pins, `LATx`), Timer1, UART1 to UART3, the 12-bit ADC (one shared
core, software trigger), the oscillator with its unlock sequences, clock switching, FRC divider and PLL (`dspic_clock.rs`: the clock
a program runs at follows `OSCCON`, `CLKDIV`, `PLLFBD`, `PLLDIV`), RCON, the watchdog, and the NVM controller (double-word write,
page erase of 1024 instructions). Every other SFR is plain storage and is listed as "unmodelled" when a program touches it.

Addresses: the PC and every program address are the values the hardware shows (two per instruction). A hex file holds four bytes per
instruction (three of the word and a zero) at twice the PC value.

### Timing (measured against MDB)

* An instruction takes one cycle; a taken branch, `GOTO`, `CALL`, `RCALL` four; `RETURN`/`RETFIE`/`RETLW` six; a compare-and-skip or
  bit-test skip one plus the words skipped; a taken `CPBxx` five; `DO`, `MOV.D`, `BFEXT`/`BFINS` two; `TBLRD` five (PRM) -- see below.
* A read of a non-CPU SFR costs one more cycle (PRM 3.2.1 note 3).
* Read-after-write stall (CPU FRM 11.1): if an instruction wrote W*n* (as a result, or by modifying a destination pointer) and the
  next one forms a source address from W*n*, that one takes a cycle more. MDB shows no stall after a direct write of W15; picsim copies it.
  Checked: `arith` 762 cycles and `reentrant` 4090 cycles to `__halt` equal MDB's stopwatch, `lib_serial` is 1 cycle off, and the
  cycle windows of the compiler's `lib_i2c`, `lib_onewire` and `lib_softserial` tests hold.
* Differences from MDB that picsim follows the data sheet on: `DC` is the carry out of bit 3 for word operations (MDB agrees); software
  writes to `OA`, `OB`, `SA`, `SB` and `W15<0>` stick in MDB but not in picsim; `CORCON.SFA` is read only; MDB traps a Y-space
  prefetch outside `0x2000..0x2FFF` and so does picsim.

### Differential tests

`scripts/dspic_roundtrip.py` (decoder against the XC-DSC assembler on random words, 500,000 clean), `scripts/dspic_diff.py` (random
instructions run in MDB and picsim from the same random state; registers, accumulators, CORCON, RAM checksums and cycles are compared),
`scripts/dspic_try.py 'asm; asm'` (one snippet in both) and `scripts/dspic_exec_check.py` (the compiler's `exec_dspic` programs).

## PIC16F153xx (added 2026-12-19)

Device files copied from the compiler repository (PIC16F1xxxx_DFP 1.32.471), data sheets DS40001897C (15313/15323), DS40001889E (15324/15344), DS40001865F (15325/15345), DS40001853E (15354/15355) and DS40001866E (15356/15375/15376/15385/15386). The 6-bit-BSR `Pic16` core, the 152xx-style Timer1/Timer2 (T1CLK, T2HLT/T2CLKCON), the simple ADC and the 171xx-style flash self-write run them unchanged.

* `[A170]` What is specific to the 153xx, all read from the data sheets above:
  * RxyPPS output codes (DS40001897C Table 15-4 p.190, the same in the other four data sheets): CCP1/2 09h/0Ah, PWM3-6OUT 0Bh-0Eh, TX1/CK1 0Fh, DT1 10h, TX2/CK2 11h, DT2 12h, C1OUT 13h, C2OUT 14h, SCK1/SCL1 15h, SDO1/SDA1 16h, SCK2/SCL2 17h, SDO2/SDA2 18h. The receive pin is `RXxDTPPS`.
  * Oscillator (Register 5-1 p.109, Registers 9-1 to 9-6, Table 9-1 p.111): RSTOSC 000 starts the HFINTOSC at 32 MHz (OSCFRQ 110), 001 the HFINTOSC at 16 MHz with the 2x PLL (OSCFRQ 101), 110 the 1 MHz clock (OSCFRQ 010, CDIV 4:1), 101 the LFINTOSC, 010 EXTOSC with the 4x PLL, 111 EXTOSC. OSCFRQ 000..110 is 1, 2, 4, 8, 12, 16, 32 MHz. NOSC 000, 011 and 100 are reserved and a write of one is ignored. OSCSTAT is EXTOR, HFOR, MFOR, LFOR, ADOR and PLLR. The 2x PLL is modelled only on a 16 MHz HFINTOSC (other frequencies give no derivable Fosc and a note). The start-up time of a switch is the one the other parts use (1024 Tosc for a crystal, 200 us for a PLL).
  * The simple ADC (ADCON0 CHS<5:0>/GO/ADON, ADCON1 ADFM/ADCS/ADPREF, 11.5 TAD, DS40001897C 20.1.4 p.216) is the 152xx/183xx model; FVRRDY always reads 1 (Register 18-1 note 1 p.209).
  * Device-file masks corrected against the data sheet (the pack drops bits, as for R2 and R27 in `REVIEW-FINDINGS.md`): `T2CON` 127 -> 255 (ON, bit 7; with the old mask Timer2, and so PWM, never ran) and `DAC1CON0` 28 -> 189 (EN, OE1, NSS) on all 26 parts.
  * Not modelled, as on the PIC16F183xx: the comparators (modelled since, `[A173]`), the CLC (modelled since, `[A174]`), the CWG (modelled since, `[A177]`), NCO, DAC, ZCD, SMT, CRC and scanner, and the MSSP waveforms on the pins (byte level only).

* `[A171]` Doze (CPUDOZE.DOZEN; PIC16 and PIC18 parts that have CPUDOZE; DS40001897C 11.1 p.139-140 and Register 11-2 p.144, DS40002214G 17.1-17.3 p.288-289): the CPU executes one instruction cycle out of N, N = 2 << DOZE<2:0> (1:2 ... 1:256), and the peripherals keep the system clock, so an instruction of c cycles takes c x N peripheral cycles (a multi-cycle instruction is executed to completion, Fig. 11-1 note 1). The ratio is the one in force when the instruction starts, so the instruction that sets DOZEN runs at full speed and the one that clears it at the reduced rate. ROI = 1 clears DOZEN when an interrupt is recognised (the prefetched instruction then already runs at full speed), and when an interrupt ends Idle; DOE = 1 sets DOZEN when RETFIE executes. Interrupt latency grows with the ratio because the interrupt is looked for only at the end of an instruction. Not modelled: the ICD override of DOZEN (note 2 of Register 11-2). **MDB does not model Doze** (`tests/probe/doze.S`: the same cycle count with every ratio), so this follows the data sheets alone; `tests/pic16_doze.rs`.

* `[A172]` Program flash write protection on the PIC16F153xx (`periph/nvm16.rs` `WriteProt`; DS40001897C 4.2 p.29-30, Registers 5-4 p.80, Table 5-1 p.81, 13.3.3 p.167, 13.3.8 p.168, Table 13-4; the same text and tables in DS40001889E, DS40001865F, DS40001853E and DS40001866E): the user flash is the boot block (BBEN = 0: 512 words for BBSIZE 111, 1024 for 110, 2048 for 101, 4096 for 100, 8192 below, never more than half the flash), the storage area flash (SAFEN = 0: the last 128 words) and the application block (the rest). WRTB counts only with BBEN = 0, WRTSAF only with SAFEN = 0, WRTAPP always; a 0 protects. A row erase, or a row write (LWLO = 0), whose NVMADR is in a protected block changes nothing, clears WR (no stall, no NVMIF) and sets WRERR; a latch load (LWLO = 1) ignores protection. The protection is read from the configuration at the time of the NVMCON1 write; "sticky" fuses (Register 5-4 note 1) matter only to a programmer. Code protection (CP) affects only external programmers (13.0 p.154) and has no simulated effect. The write protection of the other PIC16 families (their block sizes and the SAF size differ per data sheet) and of the PIC18 parts is still not modelled (`[A119]`); `tests/pic16f153_wp.rs`.
* `[A173]` Comparators C1 and C2 of the PIC16F153xx (`periph/cmp.rs` `pos_in`/`neg_in`; DS40001897C ch.23 p.245-253, Registers 23-1 to 23-5, Table 23-2, RxyPPS Table 15-4; the same chapter and tables in DS40001889E, DS40001865F, DS40001853E and DS40001866E). Registers: `CMxCON0` ON 7, OUT 6 (read only), POL 4, HYS 1, SYNC 0; `CMxCON1` INTP 1, INTN 0; `CMxNCH`, `CMxPCH` 3 bits; `CMOUT` mirrors OUT. Inputs: negative 000..011 CxIN0-..CxIN3-, 110 FVR_Buffer2, 111 VSS, 100/101 not connected; positive 000 CxIN0+, 001 CxIN1+, 101 DAC output, 110 FVR_Buffer2, 111 VSS, 010..100 not connected. Pins (pin tables of each data sheet): PIC16F15313/23/24/25/44/45: C1IN0+ RA0, C2IN0+ RC0, CxIN0- RA1, CxIN1- RC1 (RA4 on the 8-pin 15313, which has one comparator), CxIN2- RC2, CxIN3- RC3 (a data sheet note puts NCH 010/011 on the 15323 only); no pin carries CxIN1+ on these. PIC16F15354/55/56/75/76/85/86: CxIN0+ RA2, C1IN1+ RA3, C2IN1+ RB0, CxIN0- RA0, CxIN1- RA1, CxIN2- RB3, CxIN3- RB1 (the same map as the PIC18F27Q10). C1OUT is RxyPPS code 13h and C2OUT 14h; the power-disable bits are `CMP1MD`/`CMP2MD`. Everything else is as `[A79]`-`[A82]`: pin voltages come from `[[analog]]`, no offset, no hysteresis, no response time, SYNC adds a note, the DAC reads 0 V with a note, the comparators run in Sleep and CxIE wakes the part. The Timer1 gate and CWG auto-shutdown connections of the comparator output are not modelled (those peripherals are plain storage on these parts). Not compared with MDB (MDB takes no analog stimulus in the probe harness); `tests/pic16f153_cmp.rs`.

## CLC1-CLC4 on the PIC16 parts (added 2026-12-22)

The cell is the one of the Q10 (gate and logic rules, `[A83]`-`[A85]`): PIC16F171xx DS40002343F ch.30 p.370-388, PIC16F131xx DS40002519D ch.28, PIC16F132xx DS40002686B ch.28, PIC16F180x6 DS40002325C ch.28, PIC16F153xx DS40001897C ch.31 p.344-358 (and DS40001889E, DS40001865F, DS40001853E, DS40001866E), PIC16F183xx DS40001839E ch.21, DS40001799F ch.21, DS40001800E and DS40001795 ch.21. Tests: `tests/pic16_clc.rs`.

* `[A174]` Registers and codes. PIC16F171xx, 131xx, 132xx, 180x6: one window of `CLCn` registers that `CLCSELECT` banks (0 = CLC1, DS40002343F 30.7 p.374); a `CLCSELECT` value above the last cell reads 0 and ignores writes (the data sheet does not say). PIC16F153xx, 183xx: registers per cell; the 18313 and 18323 have CLC1 and CLC2 only. CLCxOUT is RxyPPS code 01h-04h, on the PIC16F183xx 04h-07h (DS40001839E Register 13-2 p.163). Inputs modelled, by LCxDyS value:

  | Input | 171xx (Table 30-2 p.379), 131xx (Table 28-2 p.307), 132xx (Table 28-2 p.349) | 153xx (Table 31-2 p.346) | 180x6 (Table 28-2 p.296) | 183xx (Table 21-1 p.222) |
  | --- | --- | --- | --- | --- |
  | CLCIN0-3PPS pins | 0-3 | 0-3 | 0-3 | 0-3 |
  | CCP1, CCP2 (CCP3, CCP4) | 20, 21 | 15, 16 | 19, 20: the CCP of these parts is not modelled, reads low | 12, 13 (14, 15) |
  | PWM | 22-25 PWM1S1P1..PWM2S1P2; 131xx: 47, 48 PWM1, PWM2 | 17-20 PWM3-6 | 21-23 PWM3-5 | 16, 17 PWM5, PWM6 |
  | C1, C2 | 31, 32 | 22, 23 | not modelled | not modelled |
  | IOCIF | 34 | 25 | 27 | 27 |
  | CLC1-CLC4 | 35-38 | 26-29 | 28-31 | 4-7 |
  | TX1/CK1, TX2/CK2 | 39, 40 | 31, 33 | 32, 33 | 22 |
  | CWG1A, CWG1B | 45, 46 on the 171xx (`[A177]`); the 131xx and 132xx have no CWG | 38, 39 | 38, 39 | - |

  Every other source (clocks, timer overflows, MSSP lines, EUSART DT, NCO, ZCD, DSM, CLKR) reads low and adds a note. The TX line is that of the asynchronous transmitter; it reads low while the transmitter is off (not documented). No other peripheral takes a CLC output as its input yet (timer gate and reset, CCP capture, ADC trigger), except the CWG (`[A177]`): their own notes say so.
* `[A175]` Evaluation: once a cycle while a cell is on, also inside a longer instruction (two cycles, or Doze), so a one-cycle pulse on any modelled input counts and a one-cycle output pulse reaches the pin. For that time all peripherals are brought forward cycle by cycle. IOCIF, which this model sets at the end of an instruction, is the OR of the IOCxF bits. The cells have no propagation delay. The cells without a state (AND-OR, OR-XOR, AND) settle first, and what they pass through on the way counts nowhere (no zero-width hazard pulses, which the silicon may give); then the latches and flip-flops all step at once from the outputs before the step, so those on a common clock shift by one place whatever their numbers; and again until none changes, so ripple counters work and a flip-flop that resets itself still gives its edges to CLCxIF. Latches that feed each other and swing that way are taken one at a time from the start, the other cells as before. When both inputs of a latch built of two gates are released in the same cycle, the lower cell decides first. What does not settle is a ring oscillator: noted, its frequency is not modelled. An output shows on its pin at the next cycle, as every PIC16 peripheral output does.
* `[A176]` EN = 0 or `CLCxMD` = 1 gives a low output (before and after POL). Any Reset clears `CLCxCON` and the POL bit and leaves the selections, gates and gate polarities (30.3 p.374, 30.8.3 p.378; they are unknown after power-on, the model starts at 0). The cells run in Sleep (30.5 p.374) and `CLCxIF` wakes the part; the inputs that stand still in Sleep (CCP, PWM) hold their level. An edge that comes in the cycle of a write that clears `CLCxIF` leaves the flag set (30.2 p.374).
* `[A177]` CWG1 of the PIC16F171xx (DS40002343F ch.26 p.299-324), 180x6 (DS40002325C ch.23), 153xx (DS40001889E ch.30, DS40001897C ch.30) and 183xx (DS40001839E, DS40001799F ch.20), and CWG2 of the 18324, 18325, 18326, 18344, 18345 and 18346. The same model as on the Q10 and Q41 (`periph/cwg.rs`, `[A73]`-`[A75]`, `[A77]`, `[A78]`). The clock and input registers are `CWGxCLK`/`CWGxISM`, on the 153xx and 183xx `CWGxCLKCON`/`CWGxDAT`. CWGxA-D are RxyPPS codes 05h-08h; on the 183xx 08h-0Bh and for CWG2 10h-13h.

  | Data input | 171xx (p.319) | 180x6 (p.252) | 153xx (Register 30-9 p.357) | 183xx (Register 20-4 p.215) |
  | --- | --- | --- | --- | --- |
  | CWGxPPS pin | 0 | 0 | 0 | 0 |
  | CCP | 1, 2 | 1, 2: not modelled on these parts | 1, 2 | 3-6 CCP1-4 |
  | PWM | 3-6 PWM1S1P1..PWM2S1P2 | 3-5 PWM3-5 | 3-6 PWM3-6 | 7, 8 PWM5, PWM6 |
  | C1, C2 | 12, 13 | 7: not modelled | 8, 9 | 1, 2: not modelled |
  | CLC1-CLC4 | 14-17 | 8-11 | 10-13 | 10-13 |
  | NCO1, not modelled | 11 | 6 | 7 | 9 |

  An input that is not modelled reads low and adds a note.
* `[A178]` Auto-shutdown (DS40002343F 26.10, 26.11 p.312-314). All sources are active low and level sensitive: an enabled source that is low sets SHUTDOWN and `CWGxIF`, and SHUTDOWN cannot be cleared by software while it stays low. (The sheet of the 15324 also says that restart needs the inputs "to be low", DS40001889E 30.12.2 p.349; 30.10.2 p.347 and the other sheets say active low, which the model follows.) With REN = 1 the bit clears itself when all enabled sources are high. The outputs come back at the first rising edge of the input after that; an edge in the same cycle counts. Sources modelled: AS0E the CWGxPPS pin; 171xx AS4E C1, AS5E C2, AS6E CLC2, AS7E CLC4 (p.322); 180x6 AS5E-AS7E CLC1-CLC3 (p.255); 153xx AS2E C1, AS3E C2, AS4E CLC2 (Register 30-6 p.355); 183xx AS3E CLC2, AS4E CLC4 (Register 20-7 p.218). The Timer2/4/6 postscaled sources, and C1/C2 where the comparators are not modelled, never shut the CWG down (note). A CWG with EN = 0 does not look at its sources (not documented).
* `[A179]` Timing. While a CWG is on it is evaluated once a cycle, as the CLC is (`[A175]`), so the edges of the input are seen to a cycle. Dead bands are counted in Fosc clocks and end at the next whole cycle, so DBx = 1 to 4 all give one cycle. A register write does not end a dead band that is running, unless it switches that output off. A shutdown does: the override levels come at once (26.10.3 p.313). An output that waits for its dead band is inactive, also when a shutdown had left it high or tri-state. The CWG and the CLC can feed each other: the CWG settles together with the cells without a state (`[A175]`), and what it passes through on the way counts nowhere; then the shutdown sources are looked at, and a source that a new output itself makes active shuts the CWG down before that output shows. A loop that does not settle is noted. `IN` follows the data input whatever EN is. In Sleep the CWG goes on (26.12 p.314): with CS = 1 the dead bands run, with CS = 0 they stand still until the part wakes (26.3 p.309). `CWGxMD` = 1 acts as EN = 0. Any Reset turns the CWG off. It clears `CWGxAS1`; `CWGxDBR` and `CWGxDBF` stand through a Reset that is not a power-on, except on the 183xx, where they go to 0 (the register descriptions; the device files are corrected to match). The power-on value of CWGxDBR and CWGxDBF (unknown in the sheets) is 0.
* Tests: `crates/picsim/tests/pic16_cwg.rs`.
