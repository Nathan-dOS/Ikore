local function compute_order_total(subtotal, shipping)
  return subtotal + shipping
end

return compute_order_total
