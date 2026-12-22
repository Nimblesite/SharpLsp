namespace Shop;

public static class Refunds
{
    /// <summary>What goes back to the customer: never more than they paid.</summary>
    public static ulong Refund(ulong paid, ulong requested) =>
        requested > paid ? paid : requested;
}
