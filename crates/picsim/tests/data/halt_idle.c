/* Fixture for tests/stepline.rs: idle() lies at __halt and jumps to itself, like the end of a program. */
volatile unsigned char a;
void idle(void)
{
    while (1) {
    }
}
void main(void)
{
    while (1) {
        idle();
        a++;
        idle();
    }
}
