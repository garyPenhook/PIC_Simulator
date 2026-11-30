/* XC-DSC (dsPIC33CK64MC105) test program: globals, a structure, parameters and locals on the W14 frame, recursion.
   xc-dsc-gcc -mcpu=33CK64MC105 -mdfp=<pack>/xc16 -g -O0 xcdsc_frames.c -o xcdsc_frames.elf -Wl,--script=p33CK64MC105.gld
   xc-dsc-bin2hex -mdfp=<pack>/xc16 xcdsc_frames.elf */
volatile unsigned int total;
struct pt { int x, y; } p; const int squares[4] = {1, 4, 9, 16}; /* const: in the PSV window */

int add(int a, int b)
{
    int s = a + b;
    return s;
}

int fact(int n)
{
    int r;
    if (n <= 1)
        r = 1;
    else
        r = n * fact(n - 1);
    return r;
}

void done(void)
{
    while (1)
        ;
}

int main(void)
{
    unsigned int i;
    for (i = 0; i < 10; i++)
        total = add(total, i);
    p.x = 7;
    p.y = -300;
    total += fact(4) + squares[3];
    done();
    return 0;
}
