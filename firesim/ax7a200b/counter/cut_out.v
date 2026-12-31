// SPDX-License-Identifier: Apache-2.0
// Stand-ins for the boxes that FireAxe has cut out of a base half (issue
// 2245). Its Verilog still has the module that held the box, joined to
// nothing, and Verilator wants every module that is named. These have no
// logic, so a base that did use its box would give wrong values.
module gcd_box(
  input clock,
  input reset,
  input [15:0] io_a,
  input [15:0] io_b,
  input io_e,
  output [15:0] io_z,
  output io_v
);
  assign io_z = 16'h0;
  assign io_v = 1'b0;
endmodule

module far_box(
  input clock,
  input reset,
  input ask_valid,
  input [15:0] ask,
  output ask_ready,
  output answer_valid,
  output [15:0] answer,
  input answer_ready
);
  assign ask_ready = 1'b0;
  assign answer_valid = 1'b0;
  assign answer = 16'h0;
endmodule

module more_box(
  input clock,
  input reset,
  input [15:0] word,
  output [15:0] more
);
  assign more = 16'h0;
endmodule
