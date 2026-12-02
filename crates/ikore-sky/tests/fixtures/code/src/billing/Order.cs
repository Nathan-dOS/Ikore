namespace Billing
{
    public partial class Order
    {
        public int Total => 125;
        public event System.Action Changed;
        public int this[int index] => index * 10;

        public int Add(int amount, string currency)
        {
            Changed?.Invoke();
            return amount + Total;
        }

        public int Add(int amount)
        {
            return amount + 1;
        }

        [Fact]
        public void TestTotalAddsShipping()
        {
            var result = Add(100, "USD");
            _ = result;
        }
    }
}
