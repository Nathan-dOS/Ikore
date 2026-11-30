using System.Globalization;
using System.Xml.Linq;

namespace Parcel;

public sealed record Commodity(string Code, long Cents, string Country);
public sealed record Declaration(string Reference, IReadOnlyList<Commodity> Lines);

public partial class BorderGateway
{
    public Declaration Read(string document)
    {
        using var input = new StringReader(document);
        return Read(input);
    }

    public Declaration Read(TextReader input)
    {
        var root = XDocument.Load(input).Root ?? throw new FormatException("missing declaration");
        if (root.Name != "declaration") throw new FormatException("unexpected root");
        var reference = ((string?)root.Attribute("reference"))?.Trim();
        if (string.IsNullOrEmpty(reference)) throw new FormatException("missing reference");
        var lines = new List<Commodity>();
        var seen = new HashSet<int>();
        foreach (var element in root.Elements())
        {
            if (element.Name != "item") throw new FormatException("unknown element");
            var ordinal = (int?)element.Attribute("line") ?? 0;
            if (ordinal <= 0 || !seen.Add(ordinal)) throw new FormatException("duplicate or absent line");
            var amount = decimal.Parse(element.Value, CultureInfo.InvariantCulture);
            if (amount < 0 || decimal.Round(amount, 2) != amount) throw new FormatException("invalid money");
            var code = (string?)element.Attribute("code") ?? "";
            var origin = (string?)element.Attribute("origin") ?? "";
            if (code.Length != 6 || !code.All(char.IsAsciiDigit)) throw new FormatException("commodity code");
            if (origin.Length != 2 || !origin.All(char.IsAsciiLetterUpper)) throw new FormatException("origin country");
            lines.Add(new Commodity(code, checked((long)(amount * 100)), origin));
        }
        if (lines.Count == 0) throw new FormatException("empty declaration");
        return new Declaration(reference, lines);
    }
}
