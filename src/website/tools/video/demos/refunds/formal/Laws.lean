namespace Refunds

/-- The rule in Refunds.cs. -/
def refund (paid requested : Nat) : Nat :=
  if requested > paid then paid else requested

/-- A refund is never more than the customer paid. -/
theorem never_more_than_paid (paid requested : Nat) :
    refund paid requested <= paid := by
  unfold refund
  split <;> omega

end Refunds
