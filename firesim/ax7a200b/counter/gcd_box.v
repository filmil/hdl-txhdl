// SPDX-License-Identifier: Apache-2.0
// The black box in FireSim's circuit (issue 2229), by the names FIRRTL gives
// the ports of GCDDUT, around a unit by the names TxHDL gives its own. It has
// no logic, so the clock that Golden Gate gates reaches the unit as it is.
module gcd_box(
  input clock,
  input reset,
  input [15:0] io_a,
  input [15:0] io_b,
  input io_e,
  output [15:0] io_z,
  output io_v
);
  counter dut (
    .clk(clock),
    .rst(reset),
    .a(io_a),
    .b(io_b),
    .e(io_e),
    .z(io_z),
    .v(io_v)
  );
endmodule
