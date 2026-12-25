-- SPDX-License-Identifier: Apache-2.0
-- The start of the channel (issue 2112): the registers of the netlist
-- before the first edge are the model's `init`, as the Verilog's `reg`
-- initial values give them. The gate-level file does not hold this, since
-- Yosys's synthesis does not keep the attribute.
namespace «Chan1»

/-- The registers before the first edge are the model's, as the Verilog gives them. -/
theorem net_init : Net.init = init := by
  decide

end «Chan1»
