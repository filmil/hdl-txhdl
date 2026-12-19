-- A file Lean accepts with nothing to say: rejects_test needs it to
-- elaborate, so the test fails when Lean cannot run at all.
def two : Nat := 1 + 1

theorem two_eq : two = 2 := rfl
