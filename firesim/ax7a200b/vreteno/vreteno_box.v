// SPDX-License-Identifier: Apache-2.0
// The black box in FireSim's circuit (issue 2229), by the name and the ports
// that the circuit has for it, around Vreteno with its program. `io_a` chooses
// what `io_z` shows, `io_v` says that the hart has halted, and the other two
// inputs go nowhere. It has no logic, so the clock that Golden Gate gates
// reaches the machine as it is.
`timescale 1ns / 1ps
module gcd_box(
  input clock,
  input reset,
  input [15:0] io_a,
  input [15:0] io_b,
  input io_e,
  output [15:0] io_z,
  output io_v
);
  machine dut (
    .clk(clock),
    .rst(reset),
    .a(io_a),
    .z(io_z),
    .v(io_v)
  );
endmodule
