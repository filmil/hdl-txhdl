// SPDX-License-Identifier: Apache-2.0
// The far one of the two, which FireAxe cuts out: `more` depends on `word`
// within the cycle (issue 2245). No logic, as in gcd_box.v.
module more_box(
  input clock,
  input reset,
  input [15:0] word,
  output [15:0] more
);
  more unit_more (
    .clk(clock),
    .rst(reset),
    .word(word),
    .more(more)
  );
endmodule
