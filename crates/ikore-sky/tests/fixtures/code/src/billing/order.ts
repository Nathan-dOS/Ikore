export class Order {
  add(amount: number): number;
  add(amount: number, label: string): number;
  add(amount: number, _label?: string): number {
    return amount + 10;
  }
}

export default function defaultShippingRate(): number {
  return 25;
}

describe("Order", () => {
  it("adds shipping", () => {
    const order = new Order();
    return order.add(100);
  });
});
