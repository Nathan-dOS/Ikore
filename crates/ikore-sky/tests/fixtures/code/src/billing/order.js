export class Cart {
  constructor(subtotal) {
    this.subtotal = subtotal;
  }
}

export const total = (subtotal, shipping) => {
  return subtotal + shipping;
};

export default total;
