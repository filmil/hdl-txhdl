// SPDX-License-Identifier: Apache-2.0
// The clock gate that Golden Gate writes, as the 7 series has it (UG953):
// the enable is taken while the clock is low, so no pulse is cut short.
// For simulation alone; Vivado has its own (issue 2229).
module BUFGCE(
  input I,
  input CE,
  output O
);
  reg en = 1'b0;
  /* verilator lint_off LATCH */
  always @* if (!I) en = CE;
  /* verilator lint_on LATCH */
  assign O = I & en;
endmodule
