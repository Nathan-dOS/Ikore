namespace Parcel;
public static class CustomsChecks
{
    public static void Run()
    {
        var bridge = new BorderGateway();
        var filing = new Declaration("L&7", new[] {new Commodity("004200", 305, "NZ")});
        var decoded = bridge.Read(bridge.Write(filing));
        if (decoded.Reference != filing.Reference || decoded.Lines.Single() != filing.Lines.Single())
            throw new InvalidOperationException("declaration round trip");
        try
        {
            bridge.Read("<declaration reference='a'><item line='1' code='004200' origin='NZ'>1.256</item></declaration>");
            throw new InvalidOperationException("accepted a fractional cent");
        }
        catch (FormatException) { }
    }
}
