#define MAX_RETRIES 3

static int helper_count(void) {
    return 1;
}

int order_total_cents(int subtotal, int shipping) {
    return subtotal + shipping + helper_count();
}
