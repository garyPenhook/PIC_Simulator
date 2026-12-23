/* Probe (PIC18(L)F2x/4xK22): CCP1 in the compare and capture modes and its pin RC2, on MDB and basil-sim.
 *
 *   xc8-cc -mcpu=18F25K22 -mdfp=<PIC18F-K_DFP>/xc8 -O1 -g -gdwarf-3 -o p.elf ccp_k22.c
 *   basil-sim p.elf --device 18F25K22 --until done --dump buf:1152,pins:16,cap:32
 *   MDB: break done, run, and x /1152xb of buf ...
 *
 * Each row of `buf` is 24 looks at PIR1, TMR1L and PORTC, two cycles apart, from a Timer1 started at 0 with CCPR1 = 30; NOPs
 * shift the looks by a cycle. The looks take six cycles, so six rows see every cycle. PIR1 is read two cycles before TMR1L and
 * PORTC two after it. */
#include <xc.h>
#pragma config WDTEN = OFF, FOSC = INTIO67
volatile unsigned char buf[16][72];
volatile unsigned char pins[16], cap[32];
void done(void) { while (1) { NOP(); } }
#define R4(x) x x x x
#define LOOK __asm("movff PIR1,POSTINC0"); __asm("movff TMR1L,POSTINC0"); __asm("movff PORTC,POSTINC0");
#define RUN R4(R4(LOOK)) R4(LOOK) R4(LOOK)
#define START(mode, lat) CCP1CON = 0; T1CON = 0; TMR1H = 0; TMR1L = 0; CCPR1H = 0; CCPR1L = 30; LATC = lat; PIR1 = 0; \
    FSR0 = (unsigned int)&buf[k++][0]; CCP1CON = mode; T1CON = 1;
#define PIN(mode) CCP1CON = mode; NOP(); NOP(); pins[k++] = PORTC;
#define EDGE(level) LATCbits.LATC2 = level; NOP(); NOP(); cap[k++] = CCPR1L; cap[k++] = PIR1; PIR1 = 0;
#define CAPTURE(mode) CCP1CON = 0; T1CON = 0; TMR1H = 0; TMR1L = 0; CCPR1H = 0xEE; CCPR1L = 0xEE; LATCbits.LATC2 = 0; NOP(); \
    CCP1CON = mode; PIR1 = 0; T1CON = 1; NOP();

void main(void) {
    unsigned char k = 0;
    ANSELA = 0; ANSELB = 0; ANSELC = 0; TRISA = 0; TRISB = 0; TRISC = 0;
    /* pins: the ports with the CCPs off, then RC2 in each mode with LATC2 = 1, then with LATC2 = 0 */
    LATA = 0x10; LATB = 0x21; LATC = 0x06; NOP(); NOP();
    pins[k++] = PORTA; pins[k++] = PORTB;
    PIN(0) PIN(0x0C) PIN(0) PIN(0x0A) PIN(0x0B) PIN(0x04) PIN(0x08) PIN(0x09) PIN(0x08)
    CCP1CON = 0; LATC = 0;
    PIN(0x09) PIN(0x0A)
    k = 0;
    START(0x0A, 0) RUN
    START(0x0A, 0) NOP(); RUN
    START(0x0A, 0) NOP(); NOP(); RUN
    START(0x0A, 0) NOP(); NOP(); NOP(); RUN
    START(0x0A, 0) NOP(); NOP(); NOP(); NOP(); RUN
    START(0x0A, 0) NOP(); NOP(); NOP(); NOP(); NOP(); RUN
    START(0x08, 0) RUN
    START(0x08, 0) NOP(); RUN
    START(0x08, 0) NOP(); NOP(); RUN
    START(0x08, 0) NOP(); NOP(); NOP(); RUN
    START(0x09, 0) NOP(); NOP(); NOP(); NOP(); RUN
    START(0x09, 0) NOP(); NOP(); NOP(); NOP(); NOP(); RUN
    START(0x0B, 4) RUN
    START(0x0B, 4) NOP(); RUN
    START(0x01, 0) RUN
    START(0x03, 4) RUN
    k = 0;
    CAPTURE(4) EDGE(1) EDGE(0)
    CAPTURE(5) EDGE(1) EDGE(0)
    CAPTURE(6) EDGE(1) EDGE(0) EDGE(1) EDGE(0) EDGE(1) EDGE(0) EDGE(1) EDGE(0)
    CAPTURE(3) EDGE(1) EDGE(0)
    done();
}
