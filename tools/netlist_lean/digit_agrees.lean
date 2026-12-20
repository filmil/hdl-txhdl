-- SPDX-License-Identifier: Apache-2.0
-- The netlist of Digit, as Yosys reads it from the Verilog the writer
-- prints, and the model of Digit agree on every state and input
-- (issue 2106). This file is the last of three that Lean elaborates as
-- one: the model (lib/lean/ex_formal.lean), the netlist's function of one
-- edge (tools/netlist_lean's output) and this theorem.
namespace «Digit»

/-- The same statement for every pair of count and step and both values of the reset, by the kernel. -/
theorem net_agrees_all :
    ∀ (c : BitVec 4) (st : BitVec 2) (r : Bool),
      Net.edge { «count» := c } { «step» := st, «rst» := r }
        = ((step { «count» := c } { «step» := st, «rst» := r }).state,
           (step { «count» := c } { «step» := st, «rst» := r }).out) := by
  decide

/-- Every state and input, as the structures. -/
theorem net_agrees (s : State) (i : Inputs) :
    Net.edge s i = ((step s i).state, (step s i).out) := by
  cases s
  cases i
  exact net_agrees_all _ _ _

end «Digit»
