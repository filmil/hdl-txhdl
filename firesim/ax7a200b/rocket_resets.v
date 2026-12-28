// SPDX-License-Identifier: Apache-2.0
//
// The resets of rocket_eth_top.v that depend on each other: the memory
// controller's, and the simulator's, which waits for the memory. They are
// a module so that rocket_resets_tb.v can run them.
//
// Every signal that crosses to another clock here, or that resets
// something there, comes from a register or is the MMCM's own lock:
// logic in front of a crossing can show a value for a moment that it
// never settles on.
`timescale 1ps / 1ps
module rocket_resets (
  // The board's clock, which always runs.
  input clk200,
  // The simulator's, and the lock of the MMCM that makes it.
  input clk50,
  input locked,
  // The host's ask for a reset, high for one cycle of `clk50`.
  input link_reset,
  // The memory controller's clock, its reset and its calibration.
  input ui_clk,
  input ui_rst,
  input calib,
  // To the memory controller, on `clk200`.
  output reg mig_sys_rst,
  // To the simulator and its link, on `clk50`.
  output sim_rst
);
  // The memory controller's reset: a pulse at power-on, counted on the
  // board's clock, and again after each reset frame. `link_reset`, held
  // for sixteen cycles from a register, crosses to the board's clock in
  // two flip-flops, and its rising edge starts the count again.
  reg [3:0] hold = 4'd0;
  reg hold_on = 1'b0;
  always @(posedge clk50) begin
    hold <= link_reset ? 4'hf : (hold != 4'd0 ? hold - 4'd1 : 4'd0);
    hold_on <= link_reset | (hold != 4'd0);
  end
  (* ASYNC_REG = "TRUE" *) reg [1:0] hold_sync = 2'b00;
  reg hold_was = 1'b0;
  always @(posedge clk200) begin
    hold_sync <= {hold_sync[0], hold_on};
    hold_was <= hold_sync[1];
  end
  wire again = hold_sync[1] & ~hold_was;
  reg [7:0] por = 8'd0;
  initial mig_sys_rst = 1'b1;
  always @(posedge clk200) begin
    if (again) por <= 8'd0;
    else if (por != 8'hff) por <= por + 8'd1;
    mig_sys_rst <= again | (por != 8'hff);
  end

  // The memory is not ready: from the moment the controller is in reset
  // until it has calibrated. The set is asynchronous, since the
  // controller's reset stops `ui_clk`; and `ui_rst` is a register there.
  reg mem_wait = 1'b1;
  always @(posedge ui_clk or posedge ui_rst)
    if (ui_rst) mem_wait <= 1'b1;
    else mem_wait <= ~calib;

  // The simulator's reset: held while the memory is not ready, and at
  // once when the MMCM loses its lock, since `clk50` may stop with it.
  (* ASYNC_REG = "TRUE" *) reg [1:0] sim_rst_sync = 2'b11;
  always @(posedge clk50 or negedge locked)
    if (!locked) sim_rst_sync <= 2'b11;
    else sim_rst_sync <= {sim_rst_sync[0], mem_wait};
  assign sim_rst = sim_rst_sync[1];
endmodule
