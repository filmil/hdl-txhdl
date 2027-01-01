// SPDX-License-Identifier: Apache-2.0
// One half of a design that FireAxe has cut, as Golden Gate makes it, and all
// that its board has beside it (issue 2387): cut_side.rs, joined to the half
// by wires. It is the same in a simulation and on a board, whose own top has
// the clocks, the host's Ethernet and the transceiver.
//
// FPGATop's `ready` for an address looks at the address and the id in the same
// clock, and so the id is a constant here. Its `valid` for an answer, and the
// two streams' signals, come from its registers, the reset and `channel_up`.
//
// The half is in reset until the host starts it, and again when it holds it.
// That resets FireSim's own parts alone. The design's registers keep what they
// have, and a program that is not the first since the board was loaded has to
// reset the design itself. cut_gate.rs says what that means for a memory.
// `qsfp_0_channel_up` is high always. FireSim only stops its two streams with
// it, and here the gate does that: when the link falls it takes no word and
// gives none, so the half stands still, and its registers can be read.
//
// The AXI-Lite channels are each packed as their struct, the first field in
// the high bits: LiteAw and LiteAr {addr[32], prot[3]}, LiteW {data[32],
// strb[4]}, LiteB {resp[2]}, LiteR {data[32], resp[2]}.
module cut_half (
  input clk,
  input rst,
  // The board's own clock, and the one that comes with the line.
  input clk_board,
  input clk_line,
  // From the host.
  input [34:0] bus_aw_data,
  input bus_aw_valid,
  output bus_aw_ready,
  input [35:0] bus_w_data,
  input bus_w_valid,
  output bus_w_ready,
  output [1:0] bus_b_data,
  output bus_b_valid,
  input bus_b_ready,
  input [34:0] bus_ar_data,
  input bus_ar_valid,
  output bus_ar_ready,
  output [33:0] bus_r_data,
  output bus_r_valid,
  input bus_r_ready,
  // For the board's own registers.
  input [47:0] counts,
  input locked,
  // From the transceiver and to it.
  input [31:0] line_data,
  input [3:0] line_k,
  input line_bad,
  input line_valid,
  output [31:0] sent_data,
  output [3:0] sent_k
);
  wire half_reset;
  wire [255:0] from_half, to_half;
  wire from_half_valid, from_half_ready, to_half_valid, to_half_ready;
  wire [34:0] aw_data, ar_data;
  wire [35:0] w_data;
  wire [1:0] b_resp, r_resp;
  wire [31:0] r_word;
  wire aw_valid, aw_ready, ar_valid, ar_ready, w_valid, w_ready;
  wire b_valid, b_ready, r_valid, r_ready;

  cut_side side (
    .clk(clk), .rst(rst), .clk_board(clk_board), .clk_line(clk_line),
    .bus_aw_data(bus_aw_data), .bus_aw_valid(bus_aw_valid),
    .bus_aw_ready(bus_aw_ready),
    .bus_w_data(bus_w_data), .bus_w_valid(bus_w_valid),
    .bus_w_ready(bus_w_ready),
    .bus_b_data(bus_b_data), .bus_b_valid(bus_b_valid),
    .bus_b_ready(bus_b_ready),
    .bus_ar_data(bus_ar_data), .bus_ar_valid(bus_ar_valid),
    .bus_ar_ready(bus_ar_ready),
    .bus_r_data(bus_r_data), .bus_r_valid(bus_r_valid),
    .bus_r_ready(bus_r_ready),
    .counts(counts), .locked(locked),
    .from_half_data(from_half), .from_half_valid(from_half_valid),
    .from_half_ready(from_half_ready),
    .line_data(line_data), .line_k(line_k), .line_bad(line_bad),
    .line_valid(line_valid),
    .sim_aw_data(aw_data), .sim_aw_valid(aw_valid), .sim_aw_ready(aw_ready),
    .sim_w_data(w_data), .sim_w_valid(w_valid), .sim_w_ready(w_ready),
    .sim_b_data(b_resp), .sim_b_valid(b_valid), .sim_b_ready(b_ready),
    .sim_ar_data(ar_data), .sim_ar_valid(ar_valid), .sim_ar_ready(ar_ready),
    .sim_r_data({r_word, r_resp}), .sim_r_valid(r_valid),
    .sim_r_ready(r_ready),
    .to_half_data(to_half), .to_half_valid(to_half_valid),
    .to_half_ready(to_half_ready),
    .half_reset(half_reset),
    .sent_data(sent_data), .sent_k(sent_k)
  );

  FPGATop sim (
    .clock(clk),
    .reset(half_reset),
    .ctrl_aw_ready(aw_ready),
    .ctrl_aw_valid(aw_valid),
    .ctrl_aw_bits_addr(aw_data[27:3]),
    .ctrl_aw_bits_len(8'd0),
    .ctrl_aw_bits_size(3'd2),
    .ctrl_aw_bits_burst(2'd1),
    .ctrl_aw_bits_lock(1'b0),
    .ctrl_aw_bits_cache(4'd0),
    .ctrl_aw_bits_prot(aw_data[2:0]),
    .ctrl_aw_bits_qos(4'd0),
    .ctrl_aw_bits_region(4'd0),
    .ctrl_aw_bits_id(12'd0),
    .ctrl_aw_bits_user(1'b0),
    .ctrl_w_ready(w_ready),
    .ctrl_w_valid(w_valid),
    .ctrl_w_bits_data(w_data[35:4]),
    .ctrl_w_bits_last(1'b1),
    .ctrl_w_bits_id(12'd0),
    .ctrl_w_bits_strb(w_data[3:0]),
    .ctrl_w_bits_user(1'b0),
    .ctrl_b_ready(b_ready),
    .ctrl_b_valid(b_valid),
    .ctrl_b_bits_resp(b_resp),
    .ctrl_b_bits_id(),
    .ctrl_b_bits_user(),
    .ctrl_ar_ready(ar_ready),
    .ctrl_ar_valid(ar_valid),
    .ctrl_ar_bits_addr(ar_data[27:3]),
    .ctrl_ar_bits_len(8'd0),
    .ctrl_ar_bits_size(3'd2),
    .ctrl_ar_bits_burst(2'd1),
    .ctrl_ar_bits_lock(1'b0),
    .ctrl_ar_bits_cache(4'd0),
    .ctrl_ar_bits_prot(ar_data[2:0]),
    .ctrl_ar_bits_qos(4'd0),
    .ctrl_ar_bits_region(4'd0),
    .ctrl_ar_bits_id(12'd0),
    .ctrl_ar_bits_user(1'b0),
    .ctrl_r_ready(r_ready),
    .ctrl_r_valid(r_valid),
    .ctrl_r_bits_resp(r_resp),
    .ctrl_r_bits_data(r_word),
    .ctrl_r_bits_last(),
    .ctrl_r_bits_id(),
    .ctrl_r_bits_user(),
    .qsfp_0_channel_up(1'b1),
    .qsfp_0_tx_ready(from_half_ready),
    .qsfp_0_tx_valid(from_half_valid),
    .qsfp_0_tx_bits(from_half),
    .qsfp_0_rx_ready(to_half_ready),
    .qsfp_0_rx_valid(to_half_valid),
    .qsfp_0_rx_bits(to_half)
  );
endmodule
