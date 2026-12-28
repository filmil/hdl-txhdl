// SPDX-License-Identifier: Apache-2.0
// The near one of the two units with a loop (issue 2245), by the names that
// FIRRTL gives the ports of its black box. No logic, as in gcd_box.v.
module near_box(
  input clock,
  input reset,
  input [15:0] io_a,
  input [15:0] io_b,
  input io_e,
  output [15:0] io_z,
  output io_v,
  output ask_valid,
  output [15:0] ask,
  input ask_ready,
  input answer_valid,
  input [15:0] answer,
  output answer_ready
);
  near unit_near (
    .clk(clock),
    .rst(reset),
    .a(io_a),
    .b(io_b),
    .e(io_e),
    .ask_ready(ask_ready),
    .answer_valid(answer_valid),
    .answer(answer),
    .z(io_z),
    .v(io_v),
    .ask_valid(ask_valid),
    .ask(ask),
    .answer_ready(answer_ready)
  );
endmodule
