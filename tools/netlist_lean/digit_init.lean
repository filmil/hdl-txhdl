-- SPDX-License-Identifier: Apache-2.0
-- The start of the run (issue 2106, #2130): the registers of the netlist
-- before the first edge are the model's `init`, as the Verilog's `init`
-- attributes give them. The word-level file holds this after the theorem
-- of one edge; the gate-level file does not, since Yosys's synthesis
-- does not keep the attribute.
namespace «Digit»

/-- The registers before the first edge are the model's, as the Verilog gives them. -/
theorem net_init : Net.init = init := by
  decide

end «Digit»
