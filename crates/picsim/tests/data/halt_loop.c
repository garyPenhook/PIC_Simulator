/* Fixture for tests/stepline.rs and the debug adapter: main never ends, so the compiler's label __halt lies on the first
   instruction of count(), and the loop there goes back to it. Built with cpic: -Os, for the 18F27Q10 and the 16F17146. */
volatile unsigned char n, done;
void count(void)
{
    do {
        n--;
    } while (n);
    done++;
}
void main(void)
{
    while (1) {
        n = 3;
        count();
        n = 5;
        count();
    }
}
