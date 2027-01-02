// SPDX-License-Identifier: Apache-2.0
//
// Two ends of serial links, one in each lane of `gtp_pair`, with all that
// starts them: what a design with a link over two cages needs around its
// `BoardLink` (issue 2333). The units are lowered from `lib/parts/src/gtp.rs`
// and `lineorder.rs`; here they are only joined. What goes into one of the
// reset units from another clock, or from none, has its flip-flops in there:
// `locked`, `pll_lock`, the transceivers' answers and `turn`. The receiver's
// `runs`, which goes to the line's clock, has them here.
//
// `rst` is the design's one reset, on `clk_host`. It is to go high at once
// when `locked` falls, and low 16 clocks of `clk_host` or more after `locked`
// is back (`reset_hold.v`). `clk_host` and `clk_board` are of one generator, so
// its end needs no synchroniser here, only a register. Its beginning can come
// at any moment, and to a clock that is about to stop. But it lasts until long
// after the clocks are good, and each edge of that time resets the units anew.
//
// A line's clock stands still while its receiver is being reset, and with
// the cable out nobody promises one at all. So nothing waits for an edge of
// it without a limit. What was on it keeps its value, `line_valid` too. When
// the clock goes on, `line_valid` may stay high for up to three beats more,
// until the line's side knows that the receiver doesn't run, and what they
// bring is no word. Nothing comes of them: `restart` is high from before, the
// link is quiet as long as it is, and its quiet time, which it counts in beats
// of the line, only begins after it. `search` and `turn` may change in these
// beats too. The receiver isn't done with its reset then, `RxReset` heeds no
// `turn` before it is, and the order is looked for anew.
//
// `restart` is high when the link has to begin anew: the lock was lost, or the
// receiver does not run. The second is there to be safe; no test shows a need.
//
// `rx_late` is `late` of `RxReset`. It says that the register of the width was
// written back after the receiver had looked at it, which may leave it with the
// wrong width. Then it finds no order in the line, `turn` stands still, and the
// watchdog begins the whole reset again after the `LATEST` of the unit. So it
// costs a start, and if it came each time, the lane would never come up. The
// bit error test shows the same output to its host.
//
// The ports of a lane from `rx_gate` to `beat` are for a look at a line that
// does not come. A design that wants none leaves them open.
//
// `gtp_ends.xdc` has the constraints that this needs: the pins, the clocks,
// among them the line's with its pulse of 2 ns, and the ways between them.
`default_nettype none
`timescale 1ps / 1ps

module gtp_ends #(
    // `WIDTH` of each lane, and a bit for each lane's `GATE_OTHER`.
    parameter integer WIDTH0 = 20,
    parameter integer WIDTH1 = 20,
    parameter [1:0] GATE_OTHER = 2'b11,
    parameter [3:0] SWING = 4'b1000,
    parameter [1:0] INVERT_RX = 2'b00,
    parameter [1:0] INVERT_TX = 2'b00
) (
    input  wire        refclk_p,
    input  wire        refclk_n,
    input  wire        mmcm_rst,
    output wire        locked,
    output wire        clk_board,
    output wire        clk_host,
    input  wire        rst,
    // The PLL is locked, on `clk_board`.
    output wire        pll_up,
    // Lane 0.
    // The wish for a new start of this receiver, on `clk_board`.
    input  wire        ask0,
    // For the link's own `restart`, on `clk_board`.
    output wire        restart0,
    // What was received, in order, on `clk_line0`.
    output wire        clk_line0,
    output wire [31:0] line_data0,
    output wire [ 3:0] line_k0,
    output wire        line_bad0,
    output wire        line_valid0,
    // The receiver's reset as its unit has it, on `clk_board`.
    output wire        rx_gate0,
    output wire        rx_hold0,
    output wire        rx_ready0,
    output wire        rx_runs0,
    output wire        rx_late0,
    // What the transceiver gives, before the order, on `clk_line0`; and
    // `search`, with which the order has it look for commas.
    output wire [31:0] rx_data0,
    output wire [ 3:0] rx_k0,
    output wire [ 3:0] rx_table0,
    output wire [ 3:0] rx_disparity0,
    output wire        rx_comma0,
    output wire        rx_aligned0,
    output wire [ 2:0] rx_buffer0,
    output wire        search0,
    // The recovered clock over 32, on no clock.
    output wire        beat0,
    // What is sent, on `clk_board`.
    input  wire [31:0] sent_data0,
    input  wire [ 3:0] sent_k0,
    // The pairs.
    input  wire        rx_p0,
    input  wire        rx_n0,
    output wire        tx_p0,
    output wire        tx_n0,
    // Lane 1.
    // The wish for a new start of this receiver, on `clk_board`.
    input  wire        ask1,
    // For the link's own `restart`, on `clk_board`.
    output wire        restart1,
    // What was received, in order, on `clk_line1`.
    output wire        clk_line1,
    output wire [31:0] line_data1,
    output wire [ 3:0] line_k1,
    output wire        line_bad1,
    output wire        line_valid1,
    // The receiver's reset as its unit has it, on `clk_board`.
    output wire        rx_gate1,
    output wire        rx_hold1,
    output wire        rx_ready1,
    output wire        rx_runs1,
    output wire        rx_late1,
    // What the transceiver gives, before the order, on `clk_line1`; and
    // `search`, with which the order has it look for commas.
    output wire [31:0] rx_data1,
    output wire [ 3:0] rx_k1,
    output wire [ 3:0] rx_table1,
    output wire [ 3:0] rx_disparity1,
    output wire        rx_comma1,
    output wire        rx_aligned1,
    output wire [ 2:0] rx_buffer1,
    output wire        search1,
    // The recovered clock over 32, on no clock.
    output wire        beat1,
    // What is sent, on `clk_board`.
    input  wire [31:0] sent_data1,
    input  wire [ 3:0] sent_k1,
    // The pairs.
    input  wire        rx_p1,
    input  wire        rx_n1,
    output wire        tx_p1,
    output wire        tx_n1
);
  reg rst_board = 1'b1;
  always @(posedge clk_board) rst_board <= rst;

  // The PLL's reset.
  wire pll_down, pll_hold, pll_lock;
  pll_reset pll_start (
      .clk(clk_board),
      .rst(rst_board),
      .steady(locked),
      .lock(pll_lock),
      .down(pll_down),
      .reset(pll_hold),
      .up(pll_up)
  );

  // Lane 0: the transmitter's reset. Nobody waits for its `runs`: what a link
  // sends before that is lost, and the link sends again what isn't answered.
  wire tx_done0, tx_hold0, tx_ready0;
  tx_reset tx_start0 (
      .clk(clk_board),
      .rst(rst_board),
      .down(pll_down),
      .up(pll_up),
      .ask(1'b0),
      .done(tx_done0),
      .reset(tx_hold0),
      .ready(tx_ready0),
      .runs()
  );

  // Lane 0: the receiver's reset, and the register it writes.
  wire rx_pma0, rx_done0;
  wire drp_enable0, drp_write0, drp_answered0;
  wire [15:0] drp_written0, drp_read0;
  wire lost0, turn0;
  rx_reset rx_start0 (
      .clk(clk_board),
      .rst(rst_board),
      .down(pll_down),
      .up(pll_up),
      .ask(ask0),
      .pma(rx_pma0),
      .done(rx_done0),
      .turn(turn0),
      .answered(drp_answered0),
      .read(drp_read0),
      .gate(rx_gate0),
      .reset(rx_hold0),
      .ready(rx_ready0),
      .runs(rx_runs0),
      .restart(lost0),
      .late(rx_late0),
      .enable(drp_enable0),
      .write(drp_write0),
      .written(drp_written0)
  );
  reg rx_off0 = 1'b1;
  reg again0 = 1'b1;
  always @(posedge clk_board) begin
    rx_off0 <= !rx_runs0;
    again0 <= lost0 | !rx_runs0;
  end
  assign restart0 = again0;

  // Lane 0: the order of the characters, on the line's clock.
  // `runs` is cleared by the receiver's own `runs` and not by `restart0`:
  // `restart0` ends only after the order has been found anew, for which
  // `runs` has to be high. Cleared by it, the lane would never start again.
  // The first flip-flop is cleared at once, so that a short fall isn't missed
  // either. The two behind it bring both changes over, as `order0` may see
  // none of them in the middle of an edge of its clock.
  (* ASYNC_REG = "TRUE" *) reg line_on0 = 1'b0;
  (* ASYNC_REG = "TRUE" *) reg [1:0] line_runs0 = 2'b00;
  always @(posedge clk_line0 or posedge rx_off0)
    if (rx_off0) line_on0 <= 1'b0;
    else line_on0 <= 1'b1;
  always @(posedge clk_line0) line_runs0 <= {line_runs0[0], line_on0};
  wire [3:0] rx_bad0;
  line_order order0 (
      .clk(clk_line0),
      .rst(1'b0),
      .data(rx_data0),
      .k(rx_k0),
      .bad(rx_bad0),
      .runs(line_runs0[1]),
      .line_data(line_data0),
      .line_k(line_k0),
      .line_bad(line_bad0),
      .line_valid(line_valid0),
      .search(search0),
      .turn(turn0)
  );

  // Lane 1: the transmitter's reset.
  wire tx_done1, tx_hold1, tx_ready1;
  tx_reset tx_start1 (
      .clk(clk_board),
      .rst(rst_board),
      .down(pll_down),
      .up(pll_up),
      .ask(1'b0),
      .done(tx_done1),
      .reset(tx_hold1),
      .ready(tx_ready1),
      .runs()
  );

  // Lane 1: the receiver's reset, and the register it writes.
  wire rx_pma1, rx_done1;
  wire drp_enable1, drp_write1, drp_answered1;
  wire [15:0] drp_written1, drp_read1;
  wire lost1, turn1;
  rx_reset rx_start1 (
      .clk(clk_board),
      .rst(rst_board),
      .down(pll_down),
      .up(pll_up),
      .ask(ask1),
      .pma(rx_pma1),
      .done(rx_done1),
      .turn(turn1),
      .answered(drp_answered1),
      .read(drp_read1),
      .gate(rx_gate1),
      .reset(rx_hold1),
      .ready(rx_ready1),
      .runs(rx_runs1),
      .restart(lost1),
      .late(rx_late1),
      .enable(drp_enable1),
      .write(drp_write1),
      .written(drp_written1)
  );
  reg rx_off1 = 1'b1;
  reg again1 = 1'b1;
  always @(posedge clk_board) begin
    rx_off1 <= !rx_runs1;
    again1 <= lost1 | !rx_runs1;
  end
  assign restart1 = again1;

  // Lane 1: the order of the characters, on the line's clock.
  // `runs` is as in lane 0, and for the same reason.
  (* ASYNC_REG = "TRUE" *) reg line_on1 = 1'b0;
  (* ASYNC_REG = "TRUE" *) reg [1:0] line_runs1 = 2'b00;
  always @(posedge clk_line1 or posedge rx_off1)
    if (rx_off1) line_on1 <= 1'b0;
    else line_on1 <= 1'b1;
  always @(posedge clk_line1) line_runs1 <= {line_runs1[0], line_on1};
  wire [3:0] rx_bad1;
  line_order order1 (
      .clk(clk_line1),
      .rst(1'b0),
      .data(rx_data1),
      .k(rx_k1),
      .bad(rx_bad1),
      .runs(line_runs1[1]),
      .line_data(line_data1),
      .line_k(line_k1),
      .line_bad(line_bad1),
      .line_valid(line_valid1),
      .search(search1),
      .turn(turn1)
  );

  gtp_pair #(
      .WIDTH0(WIDTH0),
      .WIDTH1(WIDTH1),
      .GATE_OTHER(GATE_OTHER),
      .SWING(SWING),
      .INVERT_RX(INVERT_RX),
      .INVERT_TX(INVERT_TX)
  ) pair (
      .refclk_p(refclk_p),
      .refclk_n(refclk_n),
      .mmcm_rst(mmcm_rst),
      .locked(locked),
      .clk_board(clk_board),
      .clk_host(clk_host),
      .pll_down(pll_down),
      .pll_reset(pll_hold),
      .pll_lock(pll_lock),
      .tx_reset0(tx_hold0),
      .tx_ready0(tx_ready0),
      .tx_done0(tx_done0),
      .rx_gate0(rx_gate0),
      .rx_reset0(rx_hold0),
      .rx_ready0(rx_ready0),
      .rx_pma0(rx_pma0),
      .rx_done0(rx_done0),
      .drp_enable0(drp_enable0),
      .drp_write0(drp_write0),
      .drp_written0(drp_written0),
      .drp_answered0(drp_answered0),
      .drp_read0(drp_read0),
      .clk_line0(clk_line0),
      .rx_data0(rx_data0),
      .rx_k0(rx_k0),
      .rx_bad0(rx_bad0),
      .search0(search0),
      .rx_table0(rx_table0),
      .rx_disparity0(rx_disparity0),
      .rx_comma0(rx_comma0),
      .rx_aligned0(rx_aligned0),
      .rx_buffer0(rx_buffer0),
      .beat0(beat0),
      .sent_data0(sent_data0),
      .sent_k0(sent_k0),
      .rx_p0(rx_p0),
      .rx_n0(rx_n0),
      .tx_p0(tx_p0),
      .tx_n0(tx_n0),
      .tx_reset1(tx_hold1),
      .tx_ready1(tx_ready1),
      .tx_done1(tx_done1),
      .rx_gate1(rx_gate1),
      .rx_reset1(rx_hold1),
      .rx_ready1(rx_ready1),
      .rx_pma1(rx_pma1),
      .rx_done1(rx_done1),
      .drp_enable1(drp_enable1),
      .drp_write1(drp_write1),
      .drp_written1(drp_written1),
      .drp_answered1(drp_answered1),
      .drp_read1(drp_read1),
      .clk_line1(clk_line1),
      .rx_data1(rx_data1),
      .rx_k1(rx_k1),
      .rx_bad1(rx_bad1),
      .search1(search1),
      .rx_table1(rx_table1),
      .rx_disparity1(rx_disparity1),
      .rx_comma1(rx_comma1),
      .rx_aligned1(rx_aligned1),
      .rx_buffer1(rx_buffer1),
      .beat1(beat1),
      .sent_data1(sent_data1),
      .sent_k1(sent_k1),
      .rx_p1(rx_p1),
      .rx_n1(rx_n1),
      .tx_p1(tx_p1),
      .tx_n1(tx_n1)
  );
endmodule

`default_nettype wire
