// SPDX-License-Identifier: Apache-2.0
//
// A reset that lasts. `rst` is high from the edge that sees `ask` until
// `CYCLES` edges after the last that does, however short the ask was: a key
// bounces as it is let go, and what comes through its synchroniser may be a
// single cycle long (issue 2281). That is too short for two things:
//
// - A part whose own reset comes a cycle later, as the flash window's does.
//   For that cycle it may still answer, and if the channel it answers on is
//   out of its reset by then, the answer goes to whoever asks next.
// - The other side of a clock crossing, whose clock may be slower than the
//   reset is long, and see nothing of it.
//
// `ask` is on `clk` already, through a synchroniser of the top's. `rst` is a
// register and begins high, so a design whose clock comes late is in reset
// until it does. It may go to another clock through that clock's own two
// flip-flops: with `CYCLES` cycles of `clk` longer than three of the other,
// the other sees it. `CYCLES` is two or more.
`timescale 1ps / 1ps
module reset_hold #(
  parameter CYCLES = 16
) (
  input clk,
  input ask,
  output reg rst = 1'b1
);
  localparam W = $clog2(CYCLES);
  localparam [W-1:0] LAST = CYCLES - 1;
  reg [W-1:0] left = LAST;
  always @(posedge clk) begin
    if (ask) begin
      rst <= 1'b1;
      left <= LAST;
    end else if (left != 0) begin
      left <= left - 1'b1;
    end else begin
      rst <= 1'b0;
    end
  end
endmodule
