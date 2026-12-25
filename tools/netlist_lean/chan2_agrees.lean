-- SPDX-License-Identifier: Apache-2.0
-- The netlist of the channel between two units, as Yosys reads it from
-- the Verilog the writer prints, and the model of the channel agree on
-- every state and input, with the data 2 bits wide (issue 2112).
-- This file holds the statement of one edge. Lean elaborates it as one
-- file with the model (lib/lean/chan2.lean), the netlist's function of
-- one edge (tools/netlist_lean's output) and, at word level, the
-- statement about the start (chan2_init.lean) that follows it.
namespace «Chan2»

/-- The state and the input the statement is about, as the structures. -/
def st (h t : BitVec 2) (hv tv : BitVec 1) : State :=
  { «head» := h, «tail» := t, «head_v» := hv, «tail_v» := tv }

def inp (d : BitVec 2) (v r : BitVec 1) (rs : Bool) : Inputs :=
  { «tx_data» := d, «tx_valid» := v, «rx_ready» := r, «rst» := rs }

/-- The same statement for every state, offer, take and reset, by the kernel. -/
theorem net_agrees_all :
    ∀ (h t : BitVec 2) (hv tv : BitVec 1) (d : BitVec 2) (v r : BitVec 1) (rs : Bool),
      Net.edge (st h t hv tv) (inp d v r rs)
        = (next (st h t hv tv) (inp d v r rs), out (st h t hv tv)) := by
  decide

end «Chan2»
