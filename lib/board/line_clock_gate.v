// SPDX-License-Identifier: Apache-2.0
//
// The gate of a serial line's clock (issue 2369). The receiver recovers a
// clock from the line, 250 MHz at 5 Gb/s, and the link runs on every second
// pulse of it. While the line, the PLL or the receiver is not in order that
// clock may do anything, and the link must not see it: `RxReset` in
// //lib/parts says with `gate` when the clock may pass.
//
// The buffer is a `BUFGCTRL` with one clock. It passes a pulse only while
// `CE0` and `S0` are both high (UG472 v1.14, table 2-3):
//
// - `CE0` has a setup time before the rising edge, and a change that misses it
//   can cut a pulse (p. 39, 42). Only `half` is on it, a register whose path
//   to it is timed. That path begins behind the buffer of `clk_250` and ends
//   at a clock that has not passed one, so the buffer's delay comes off its
//   period: the constraints of the design around it have to cover it.
// - `S0` may change at any time (p. 45). The gate is on it. In the vendor's
//   model `S0` acts only while the clock is low.
//
// Only the closing belongs to no clock. When `gate` falls or the PLL loses its
// lock, `S0` falls at once, also if the recovered clock stands still. At most
// one more pulse then passes, a whole one. `S0` rises through two flip-flops
// on the recovered clock. `closed` is a register of the board's clock and the
// lock in one gate, so it has no glitch while one of the two changes. If one
// rises while the other falls it may be low for a moment, which `S0` does not
// see: it needs two edges of the clock.
//
// What it cannot do:
//
// - A pulse that is already cut when it arrives passes as it is, and a clock
//   that is faster than 250 MHz may miss the setup time of `CE0`. The PLL's
//   lock falls some time after the PLL has gone wrong, so both may come before
//   the gate closes.
// - If the clock stands still while it is high and its pulse passes, the output
//   stays high until the clock falls.
// - A loss of the lock that is shorter than a flip-flop's clear needs may not
//   close the gate.
//
// `clk_recovered` is the clock as the transceiver gives it, for the buffer's
// input alone, and `clk_250` is the same clock behind a buffer of its own, for
// registers. `lock` is the PLL's own, with no synchroniser. After a short loss
// of the lock the gate opens again by itself. Whether the receiver has to be
// reset is for the reset units to say, by `gate`.
`timescale 1ps / 1ps
module line_clock_gate #(
  // The level of the buffer's other input, which is never selected, and
  // whether the buffer ignores that it stands still. Both are high where the
  // guide makes a clock enable of this buffer (UG472, figure 2-7).
  parameter OTHER = 1'b1
) (
  input clk_board,
  input gate,
  input lock,
  input clk_recovered,
  input clk_250,
  output clk_half
);
  reg gate_board = 1'b0;
  always @(posedge clk_board) gate_board <= gate;

  wire closed = !(gate_board && lock);
  (* ASYNC_REG = "TRUE" *) reg [1:0] opens = 2'b00;
  always @(posedge clk_250 or posedge closed) begin
    if (closed) opens <= 2'b00;
    else opens <= {opens[0], 1'b1};
  end

  // Every second pulse.
  reg half = 1'b0;
  always @(posedge clk_250) half <= !half;

  BUFGCTRL #(
    .INIT_OUT(0),
    .PRESELECT_I0("FALSE"),
    .PRESELECT_I1("FALSE"),
    .SIM_DEVICE("7SERIES")
  ) buffer (
    .O(clk_half),
    .I0(clk_recovered),
    .CE0(half),
    .S0(opens[1]),
    .IGNORE0(1'b0),
    .I1(OTHER),
    .CE1(1'b0),
    .S1(1'b0),
    .IGNORE1(OTHER)
  );
endmodule
