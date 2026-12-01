MAX_TOTAL = 10000


def trace_call(fn):
    return fn


class Order:
    def __init__(self, subtotal, shipping):
        self.subtotal = subtotal
        self.shipping = shipping

    @trace_call
    def total(self):
        subtotal = self.subtotal
        shipping = self.shipping
        return subtotal + shipping


def outer():
    def inner():
        return MAX_TOTAL

    return inner()


def test_total_includes_shipping():
    order = Order(100, 25)
    assert order.total() == 125


if __name__ == "__main__":
    print(outer())
