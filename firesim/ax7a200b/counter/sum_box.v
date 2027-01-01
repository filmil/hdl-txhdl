// SPDX-License-Identifier: Apache-2.0
// The near one of the two units with a path through the other within a cycle
// (issue 2245), by the names that FIRRTL gives the ports of its black box. No
// logic, as in gcd_box.v.
module sum_box(
  input clock,
  input reset,
  input [15:0] io_a,
  input [15:0] io_b,
  input io_e,
  output [15:0] io_z,
  output io_v,
  output [15:0] word,
  input [15:0] more
);
  sum unit_sum (
    .clk(clock),
    .rst(reset),
    .a(io_a),
    .b(io_b),
    .e(io_e),
    .more(more),
    .z(io_z),
    .v(io_v),
    .word(word)
  );
endmodule
