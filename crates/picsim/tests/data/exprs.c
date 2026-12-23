/* What an expression of the debugger must read as the program does (tests of tools/picsim/src/dap.rs). Built for each core:
   xc8-cc -mcpu=18F27Q10 (or 16F17146) -mdfp=<pack>/xc8 -g -O0 exprs.c -o exprs.elf
   xc-dsc-gcc -mcpu=33CK64MC105 -mdfp=<pack>/xc16 -std=gnu99 -g -O0 exprs.c -o exprs.elf -Wl,--script=p33CK64MC105.gld */
#include <stdint.h>
typedef enum { OK, ERR = -1, BAD = -2 } state;
volatile state st;
volatile int m[3][4];
volatile float f;
union { struct { unsigned a:1; unsigned b:7; }; uint8_t byte; } fl;
volatile char ch;
volatile uint8_t cycles;
volatile int total;
volatile uint8_t g;
void leaf(uint8_t q) {
    g = q; g = q + 1;
}
void done(void) { total++; }
void work(void) {
    for (int i = 0; i < 3; i++)
        total += i;
    for (int i = 10; i < 13; i++)
        total += i;
}
int main(void) {
    st = ERR; f = 0.1f; fl.a = 1; fl.b = 3; cycles = 10; ch = (char)-1;
    for (int r = 0; r < 3; r++)
        for (int c = 0; c < 4; c++)
            m[r][c] = 10 * r + c;
    work();
    done();
    leaf(3);
    leaf(4);
    while (1) ;
}
