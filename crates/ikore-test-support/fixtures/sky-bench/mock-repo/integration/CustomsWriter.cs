using System.Globalization;
using System.Xml.Linq;
namespace Parcel;

public partial class BorderGateway
{
    public string Write(Declaration filing)
    {
        var items = filing.Lines.Select((line, index) =>
            new XElement("item",
                new XAttribute("line", index + 1),
                new XAttribute("code", line.Code),
                new XAttribute("origin", line.Country),
                (line.Cents / 100m).ToString("F2", CultureInfo.InvariantCulture)));
        var document = new XElement("declaration", new XAttribute("reference", filing.Reference), items);
        return document.ToString(SaveOptions.DisableFormatting);
    }
}
