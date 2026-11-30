#include <stdint.h>
#include <stddef.h>

/* The serial head sends two big-endian grams bytes and their XOR parity. */
static int in_range(int grams) {
    return grams >= 20 && grams <= 60000;
}

int decode_mass(const unsigned char *packet, size_t size, int *grams) {
    if (size != 3 || packet == NULL || grams == NULL) return 0;
    if ((packet[0] ^ packet[1]) != packet[2]) return 0;
    int value = ((int)packet[0] << 8) | packet[1];
    if (!in_range(value)) return 0;
    *grams = value;
    return 1;
}

int stable_plateau(const int *samples, size_t count, size_t required, int tolerance, int *settled) {
    if (!samples || !settled || required == 0 || required > count || tolerance < 0) return 0;
    for (size_t first = 0; first <= count - required; ++first) {
        int low = samples[first];
        int high = low;
        int64_t sum = 0;
        int valid = 1;
        for (size_t i = first; i < first + required; ++i) {
            int value = samples[i];
            if (!in_range(value)) { valid = 0; break; }
            if (value < low) low = value;
            if (value > high) high = value;
            if (high - low > tolerance) { valid = 0; break; }
            sum += value;
        }
        if (valid) {
            *settled = (int)(sum / (int64_t)required);
            return 1;
        }
    }
    return 0;
}
