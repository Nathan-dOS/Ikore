#include <assert.h>
#include <stddef.h>
int decode_mass(const unsigned char *, size_t, int *);
int stable_plateau(const int *, size_t, size_t, int, int *);
int main(void) {
    unsigned char wire[] = { 1, 44, 45 };
    int measurement = -1;
    assert(decode_mass(wire, 3, &measurement));
    assert(measurement == 300);
    wire[2] ^= 1;
    assert(!decode_mass(wire, 3, &measurement));
    assert(measurement == 300);
    int series[] = { 1, 892, 998, 1001, 1000 };
    assert(stable_plateau(series, 5, 3, 4, &measurement));
    assert(measurement == 999);
    assert(!stable_plateau(series, 5, 3, 2, &measurement));
    return 0;
}
