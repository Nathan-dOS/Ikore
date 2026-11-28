#include <stddef.h>

/* The divert controller numbers physical outputs from one through forty-eight. */
static int in_range(int chute) {
    return chute > 0 && chute <= 48;
}

int first_available(int preferred, const unsigned char *blocked, size_t size) {
    if (!in_range(preferred) || !blocked || size != 6) return -1;
    for (unsigned int step = 0; step < 48; ++step) {
        unsigned int index = ((unsigned int)preferred - 1 + step) % 48;
        unsigned int mask = 1u << (index % 8);
        if ((blocked[index / 8] & mask) == 0) return (int)index + 1;
    }
    return 0;
}

int mark_exit(unsigned char *blocked, size_t size, int chute, int jammed) {
    if (!blocked || size != 6 || !in_range(chute)) return 0;
    unsigned int offset = (unsigned int)chute - 1;
    unsigned char mask = (unsigned char)(1u << (offset % 8));
    if (jammed) {
        blocked[offset / 8] |= mask;
    } else {
        blocked[offset / 8] &= (unsigned char)~mask;
    }
    return 1;
}
