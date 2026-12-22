module Shop.Pricing

/// The price, in cents, with `percent` taken off.
let discounted (price: uint64) (percent: uint64) =
    price - price * min percent 100UL / 100UL

/// What a whole basket costs at one discount.
let basketTotal percent prices =
    prices
    |> List.sumBy (fun price -> discounted price percent)
