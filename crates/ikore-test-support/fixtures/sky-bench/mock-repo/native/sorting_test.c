#include <assert.h>
#include <stddef.h>
int first_available(int, const unsigned char *, size_t);
int mark_exit(unsigned char *, size_t, int, int);
int main(void) {
    unsigned char closed[6] = { 0 };
    assert(mark_exit(closed, sizeof closed, 48, 1));
    assert(first_available(48, closed, 6) == 1);
    for (int chute = 1; chute < 48; ++chute) {
        assert(mark_exit(closed, 6, chute, 1));
    }
    assert(first_available(8, closed, 6) == 0);
    assert(mark_exit(closed, 6, 8, 0));
    assert(first_available(9, closed, 6) == 8);
    assert(first_available(49, closed, 6) == -1);
    return 0;
}
