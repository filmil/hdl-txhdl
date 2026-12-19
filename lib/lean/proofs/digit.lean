-- SPDX-License-Identifier: Apache-2.0
-- Proofs about `Digit` (issue 2105), read after its generated model,
-- `lib/lean/ex_formal.lean`. Lean's core library only. Every case is
-- checked by `decide`, which evaluates it in Lean's kernel, over all
-- 16 counts, 4 steps and both resets; the theorem for runs of any
-- length is an induction closed by `omega`. No `bv_decide` and no
-- `native_decide`, so nothing here trusts Lean's compiler.
--
-- The premises are the model's own: an input "meets the assumption"
-- when the model's `assumes` holds for it, which is what `assume!`
-- states, so a model that dropped its assumption fails these proofs.
namespace «Digit»

/-- The invariant: the count is a digit. -/
def Inv (s : State) : Prop := s.«count».toNat ≤ 9

instance (s : State) : Decidable (Inv s) := by
  unfold Inv; exact inferInstance

theorem init_inv : Inv init := by decide

/-- An input meets the model's assumption, whatever the state. -/
def Ok (i : Inputs) : Prop := ∀ s, (step s i).assumes = true

/-- Every edge whose assumption holds keeps the count a digit. -/
theorem step_inv : ∀ (c : BitVec 4) (st : BitVec 2) (r : Bool),
    c.toNat ≤ 9 →
    (step { «count» := c } { «step» := st, «rst» := r }).assumes = true →
    ((step { «count» := c }
      { «step» := st, «rst» := r }).state.«count»).toNat ≤ 9 := by
  decide

/-- Where the count is a digit and the assumption holds, both checks
    hold: the count is a digit, and a wrap lands on nought or one. -/
theorem step_asserts : ∀ (c : BitVec 4) (st : BitVec 2) (r : Bool),
    c.toNat ≤ 9 →
    (step { «count» := c } { «step» := st, «rst» := r }).assumes = true →
    (step { «count» := c } { «step» := st, «rst» := r }).asserts = true := by
  decide

/-- The state after a run. -/
def after : State → List Inputs → State
  | s, [] => s
  | s, i :: is => after (step s i).state is

theorem after_inv (is : List Inputs) (h : ∀ i ∈ is, Ok i) :
    ∀ s, Inv s → Inv (after s is) := by
  induction is with
  | nil => intro s hs; exact hs
  | cons i is ih =>
    intro s hs
    have hi := h i (List.mem_cons_self ..) s
    have := step_inv s.«count» i.«step» i.«rst» hs
      (by cases s; cases i; exact hi)
    exact ih (fun j hj => h j (List.mem_cons_of_mem _ hj)) _
      (by cases s; cases i; exact this)

/-- Both checks hold on every edge of every run whose inputs meet the
    assumption, from `init`: in every reachable state. -/
theorem checks_hold (is : List Inputs) (h : ∀ i ∈ is, Ok i)
    (i : Inputs) (hi : Ok i) :
    (step (after init is) i).asserts = true := by
  have hs := after_inv is h init init_inv
  have := step_asserts (after init is).«count» i.«step» i.«rst» hs
    (by
      have := hi (after init is)
      revert this; cases after init is; cases i; exact id)
  revert this; cases after init is; cases i; exact id

/-- One edge out of reset adds its step to the count, modulo ten. -/
theorem step_count : ∀ (c : BitVec 4) (st : BitVec 2),
    c.toNat ≤ 9 →
    (step { «count» := c }
      { «step» := st, «rst» := false }).assumes = true →
    ((step { «count» := c }
      { «step» := st, «rst» := false }).state.«count»).toNat
      = (c.toNat + st.toNat) % 10 := by
  decide

/-- The count is the sum of the steps modulo ten, for a run of any
    length that never resets and whose inputs meet the assumption. -/
theorem count_is_sum_mod_ten (is : List Inputs)
    (h : ∀ i ∈ is, Ok i ∧ i.«rst» = false) :
    (after init is).«count».toNat
      = (is.map (·.«step».toNat)).sum % 10 := by
  suffices ∀ s, Inv s →
      (after s is).«count».toNat
        = (s.«count».toNat + (is.map (·.«step».toNat)).sum) % 10 by
    have := this init init_inv
    simpa [init] using this
  induction is with
  | nil => intro s hs; simp [after, Inv] at *; omega
  | cons i is ih =>
    intro s hs
    have ⟨h3, hr⟩ := h i (List.mem_cons_self ..)
    have ha := h3 s
    have hs' : Inv (step s i).state := by
      have := step_inv s.«count» i.«step» i.«rst» hs
        (by cases s; cases i; exact ha)
      cases s; cases i; exact this
    have e : (step s i).state.«count».toNat
        = (s.«count».toNat + i.«step».toNat) % 10 := by
      cases s; cases i; subst hr
      exact step_count _ _ hs ha
    rw [after, ih (fun j hj => h j (List.mem_cons_of_mem _ hj)) _ hs', e]
    simp [List.map_cons, List.sum_cons]
    omega

end «Digit»
