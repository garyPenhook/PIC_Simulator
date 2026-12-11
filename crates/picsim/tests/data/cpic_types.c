// Source of the cpic_*.elf fixtures. Rebuild them in this folder:
//   cpic cpic_types.c --device 18F27Q10 --builtin-assembler -o cpic_pic18.hex
//   cpic cpic_types.c --device DSPIC33CK64MC105 -o cpic_dspic.hex
struct point { unsigned char x; int y; unsigned char flag : 1; };

volatile unsigned char input;
struct point origin;
volatile float ratio = 1.5f;
int numbers[3] = {10, -20, 30};
int *cursor;

static int twice(int value)
{
    int result = value * 2;
    return result;
}

int main(void)
{
    cursor = &numbers[1];
    origin.y = twice(*cursor + input);
    origin.flag = ratio > 1.0f;
    return 0;
}
