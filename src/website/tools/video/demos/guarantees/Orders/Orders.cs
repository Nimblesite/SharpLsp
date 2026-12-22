namespace Shop;

public sealed record OrderLine(string Sku, uint Quantity, ulong Price);

public static class Orders
{
    /// <summary>How many items an order holds.</summary>
    public static ulong Count(IEnumerable<OrderLine> lines) =>
        lines.Aggregate(0UL, (total, line) => total + line.Quantity);
}
