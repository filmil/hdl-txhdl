-- SPDX-License-Identifier: Apache-2.0
-- Proofs about `Digit` (issue 2105), read after its generated model,
-- `lib/lean/ex_formal.lean`. Lean's core library only. Every case is
-- checked by `decide`, which evaluates it in Lean's kernel, over all
-- 16 counts, 4 steps and both resets; the theorems for runs of any
-- length are inductions closed by `omega`. No `bv_decide` and no
-- `native_decide`, so nothing here trusts Lean's compiler.
--
-- The premises are the model's own assumption, along the run: an edge
-- may be taken where the model's `assumes` holds at the state the run
-- is in. `assumption_admits` shows that this admits every input the
-- digit is meant to take, a step of at most two with the reset either
-- way, so the theorems below hold for every such run: a model whose
-- assumption had narrowed would fail it, and one that had dropped its
-- assumption would fail `step_asserts`.
--
-- The proofs are about the model's `asserts` as the generator printed
-- them. That both of the digit's `check!` statements are in the model at
-- all is guarded by the golden test of `lib/lean/ex_formal.lean`, not by
-- these proofs: a model with a check left out would pass them.
namespace «Digit»

/-- The invariant: the count is a digit. -/
def Inv (s : State) : Prop := s.«count».toNat ≤ 9

instance (s : State) : Decidable (Inv s) := by
  unfold Inv; exact inferInstance

theorem init_inv : Inv init := by decide

/-- The model's assumption admits every step of at most two, with the
    reset either way, whatever the state. -/
theorem assumption_admits : ∀ (c : BitVec 4) (st : BitVec 2) (r : Bool),
    st.toNat ≤ 2 →
    (step { «count» := c } { «step» := st, «rst» := r }).assumes = true := by
  decide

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

/-- One edge out of reset adds its step to the count, modulo ten. -/
theorem step_count : ∀ (c : BitVec 4) (st : BitVec 2),
    c.toNat ≤ 9 →
    (step { «count» := c }
      { «step» := st, «rst» := false }).assumes = true →
    ((step { «count» := c }
      { «step» := st, «rst» := false }).state.«count»).toNat
      = (c.toNat + st.toNat) % 10 := by
  decide

/-- The state after a run. -/
def after : State → List Inputs → State
  | s, [] => s
  | s, i :: is => after (step s i).state is

/-- The model's assumption holds on every edge of a run, at the state
    the run is in when it takes the edge. -/
def RunOk : State → List Inputs → Prop
  | _, [] => True
  | s, i :: is => (step s i).assumes = true ∧ RunOk (step s i).state is

/-- A run whose steps are all at most two meets the assumption, from
    any state. -/
theorem runOk_of_steps (is : List Inputs)
    (h : ∀ i ∈ is, i.«step».toNat ≤ 2) : ∀ s, RunOk s is := by
  induction is with
  | nil => intro s; exact trivial
  | cons i is ih =>
    intro s
    refine ⟨?_, ih (fun j hj => h j (List.mem_cons_of_mem _ hj)) _⟩
    have := assumption_admits s.«count» i.«step» i.«rst»
      (h i (List.mem_cons_self ..))
    cases s; cases i; exact this

theorem after_inv (is : List Inputs) :
    ∀ s, Inv s → RunOk s is → Inv (after s is) := by
  induction is with
  | nil => intro s hs _; exact hs
  | cons i is ih =>
    intro s hs ⟨ha, hr⟩
    apply ih _ _ hr
    have := step_inv s.«count» i.«step» i.«rst» hs
      (by cases s; cases i; exact ha)
    cases s; cases i; exact this

/-- Both checks hold on the last edge of every run that meets the
    assumption, from `init`: in every reachable state. -/
theorem checks_hold (is : List Inputs) (i : Inputs)
    (h : RunOk init (is ++ [i])) :
    (step (after init is) i).asserts = true := by
  suffices ∀ s, Inv s → RunOk s (is ++ [i]) →
      (step (after s is) i).asserts = true from this init init_inv h
  clear h
  induction is with
  | nil =>
    intro s hs ⟨ha, _⟩
    have := step_asserts s.«count» i.«step» i.«rst» hs
      (by cases s; cases i; exact ha)
    cases s; cases i; exact this
  | cons j is ih =>
    intro s hs ⟨ha, hr⟩
    apply ih _ _ hr
    have := step_inv s.«count» j.«step» j.«rst» hs
      (by cases s; cases j; exact ha)
    cases s; cases j; exact this

/-- Both checks hold on every edge of every run whose steps are all at
    most two, from `init`. -/
theorem checks_hold_steps (is : List Inputs) (i : Inputs)
    (h : ∀ j ∈ is ++ [i], j.«step».toNat ≤ 2) :
    (step (after init is) i).asserts = true :=
  checks_hold is i (runOk_of_steps _ h init)

/-- The count is the sum of the steps modulo ten, for a run of any
    length that meets the assumption and never resets. -/
theorem count_is_sum_mod_ten (is : List Inputs) (ok : RunOk init is)
    (h : ∀ i ∈ is, i.«rst» = false) :
    (after init is).«count».toNat
      = (is.map (·.«step».toNat)).sum % 10 := by
  suffices ∀ s, Inv s → RunOk s is →
      (after s is).«count».toNat
        = (s.«count».toNat + (is.map (·.«step».toNat)).sum) % 10 by
    have := this init init_inv ok
    simpa [init] using this
  clear ok
  induction is with
  | nil => intro s hs _; simp [after, Inv] at *; omega
  | cons i is ih =>
    intro s hs ⟨ha, hr⟩
    have h0 := h i (List.mem_cons_self ..)
    have hs' : Inv (step s i).state := by
      have := step_inv s.«count» i.«step» i.«rst» hs
        (by cases s; cases i; exact ha)
      cases s; cases i; exact this
    have e : (step s i).state.«count».toNat
        = (s.«count».toNat + i.«step».toNat) % 10 := by
      cases s; cases i; subst h0
      exact step_count _ _ hs ha
    rw [after, ih (fun j hj => h j (List.mem_cons_of_mem _ hj)) _ hs' hr,
      e]
    simp [List.map_cons, List.sum_cons]
    omega

/-- The same for a run whose steps are all at most two. -/
theorem count_is_sum_mod_ten_steps (is : List Inputs)
    (h : ∀ i ∈ is, i.«step».toNat ≤ 2 ∧ i.«rst» = false) :
    (after init is).«count».toNat
      = (is.map (·.«step».toNat)).sum % 10 :=
  count_is_sum_mod_ten is
    (runOk_of_steps _ (fun i hi => (h i hi).1) init)
    (fun i hi => (h i hi).2)

end «Digit»
