// SPDX-License-Identifier: Apache-2.0
//
// Two lanes of 5 Gb/s on one quad of GTP transceivers of the seven series,
// with what they share (issue 2333): the reference clock's input, the clock
// generator and the PLL.
//
// Written by hand, since it holds what a lowered unit cannot say. There is no
// logic here: the resets and the order of the characters are lowered units,
// and `gtp_ends.v` joins them to this. The page numbers are those of the
// transceivers' guide, UG482 (v1.9).
//
// Lane 0 and lane 1 are two cages of one board. A cable between two boards
// goes from the one's first cage to the other's second, if both links run at
// once and the cables are crossed. So the design of one of the boards swaps
// the lanes in its top, and this is the same for both.
//
// The clocks come from the transceivers' reference, 125 MHz, through its
// input buffer and not from a transceiver. So they run whatever happens to the
// PLL, to a lane or to a cable. `clk_board` is 125 MHz, `clk_host` 50 MHz, and
// 250 MHz stays inside. All three are of one generator, and a path from one to
// another is timed as any other. Without a reference clock none of them runs.
//
// That input buffer is part of a transceiver's tile, so its clock may begin
// only after the configuration, or break off while the generator locks. The
// clocking guide, UG472 (v1.14), asks for a reset of the generator when its
// input clock changes (p. 78) or comes back (p. 91). So `mmcm_rst` has to come
// from a clock of the board's own that watches `locked`: high for 5 ns or
// more, and then low for the 100 us that the generator takes at the most.
`default_nettype none
`timescale 1ps / 1ps

module gtp_pair #(
    // `WIDTH` of each lane, and a bit for each lane's `GATE_OTHER`.
    parameter integer WIDTH0 = 20,
    parameter integer WIDTH1 = 20,
    parameter [1:0] GATE_OTHER = 2'b11,
    parameter [3:0] SWING = 4'b1000,
    // A bit for each lane whose pair has its wires exchanged on the board.
    parameter [1:0] INVERT_RX = 2'b00,
    parameter [1:0] INVERT_TX = 2'b00
) (
    input  wire        refclk_p,
    input  wire        refclk_n,
    input  wire        mmcm_rst,
    output wire        locked,
    output wire        clk_board,
    output wire        clk_host,
    // The PLL's reset.
    input  wire        pll_down,
    input  wire        pll_reset,
    output wire        pll_lock,
    // Lane 0.
    input  wire        tx_reset0,
    input  wire        tx_ready0,
    output wire        tx_done0,
    input  wire        rx_gate0,
    input  wire        rx_reset0,
    input  wire        rx_ready0,
    output wire        rx_pma0,
    output wire        rx_done0,
    input  wire        drp_enable0,
    input  wire        drp_write0,
    input  wire [15:0] drp_written0,
    output wire        drp_answered0,
    output wire [15:0] drp_read0,
    output wire        clk_line0,
    output wire [31:0] rx_data0,
    output wire [ 3:0] rx_k0,
    output wire [ 3:0] rx_bad0,
    input  wire        search0,
    output wire [ 3:0] rx_table0,
    output wire [ 3:0] rx_disparity0,
    output wire        rx_comma0,
    output wire        rx_aligned0,
    output wire [ 2:0] rx_buffer0,
    output wire        beat0,
    input  wire [31:0] sent_data0,
    input  wire [ 3:0] sent_k0,
    input  wire        rx_p0,
    input  wire        rx_n0,
    output wire        tx_p0,
    output wire        tx_n0,
    // Lane 1.
    input  wire        tx_reset1,
    input  wire        tx_ready1,
    output wire        tx_done1,
    input  wire        rx_gate1,
    input  wire        rx_reset1,
    input  wire        rx_ready1,
    output wire        rx_pma1,
    output wire        rx_done1,
    input  wire        drp_enable1,
    input  wire        drp_write1,
    input  wire [15:0] drp_written1,
    output wire        drp_answered1,
    output wire [15:0] drp_read1,
    output wire        clk_line1,
    output wire [31:0] rx_data1,
    output wire [ 3:0] rx_k1,
    output wire [ 3:0] rx_bad1,
    input  wire        search1,
    output wire [ 3:0] rx_table1,
    output wire [ 3:0] rx_disparity1,
    output wire        rx_comma1,
    output wire        rx_aligned1,
    output wire [ 2:0] rx_buffer1,
    output wire        beat1,
    input  wire [31:0] sent_data1,
    input  wire [ 3:0] sent_k1,
    input  wire        rx_p1,
    input  wire        rx_n1,
    output wire        tx_p1,
    output wire        tx_n1
);
  // The reference clock, to the PLL and to the clock generator.
  wire refclk, refclk_buf;
  IBUFDS_GTE2 refclk_in (
      .I(refclk_p),
      .IB(refclk_n),
      .CEB(1'b0),
      .O(refclk),
      .ODIV2()
  );
  BUFG refclk_bufg (
      .I(refclk),
      .O(refclk_buf)
  );

  // 125 MHz times 8 is 1 GHz, over 8, over 4 and over 20.
  wire fb, fb_buf, board, twice, host;
  wire clk_250;
  MMCME2_BASE #(
      .CLKIN1_PERIOD(8.0),
      .DIVCLK_DIVIDE(1),
      .CLKFBOUT_MULT_F(8.0),
      .CLKOUT0_DIVIDE_F(8.0),
      .CLKOUT1_DIVIDE(4),
      .CLKOUT2_DIVIDE(20)
  ) mmcm (
      .CLKIN1(refclk_buf),
      .CLKFBIN(fb_buf),
      .CLKFBOUT(fb),
      .CLKFBOUTB(),
      .CLKOUT0(board),
      .CLKOUT0B(),
      .CLKOUT1(twice),
      .CLKOUT1B(),
      .CLKOUT2(host),
      .CLKOUT2B(),
      .CLKOUT3(),
      .CLKOUT3B(),
      .CLKOUT4(),
      .CLKOUT5(),
      .CLKOUT6(),
      .LOCKED(locked),
      .PWRDWN(1'b0),
      .RST(mmcm_rst)
  );
  BUFG fb_bufg (
      .I(fb),
      .O(fb_buf)
  );
  BUFG board_bufg (
      .I(board),
      .O(clk_board)
  );
  BUFG twice_bufg (
      .I(twice),
      .O(clk_250)
  );
  BUFG host_bufg (
      .I(host),
      .O(clk_host)
  );

  // The PLL for both lanes: 125 MHz times 4 and times 5 (p. 37). The clock
  // that watches its lock must come neither from its reference nor from the
  // PLL (p. 36). The watch is off, as nothing here looks at it, and the lock
  // itself does not need it.
  wire pll0_clk, pll0_refclk, pll1_clk, pll1_refclk;
  GTPE2_COMMON #(
      .PLL0_FBDIV(4),
      .PLL0_FBDIV_45(5),
      .PLL0_REFCLK_DIV(1),
      // From the vendor's wizard; the guide has no page for it.
      .BIAS_CFG(64'h0000_0000_0005_0001),
      .SIM_RESET_SPEEDUP("FALSE"),
      .SIM_VERSION("2.0")
  ) common (
      .GTREFCLK0(refclk),
      .GTREFCLK1(1'b0),
      .GTEASTREFCLK0(1'b0),
      .GTEASTREFCLK1(1'b0),
      .GTWESTREFCLK0(1'b0),
      .GTWESTREFCLK1(1'b0),
      .GTGREFCLK0(1'b0),
      .GTGREFCLK1(1'b0),

      .PLL0REFCLKSEL(3'b001),
      .PLL0PD(pll_down),
      .PLL0RESET(pll_reset),
      .PLL0LOCK(pll_lock),
      .PLL0LOCKEN(1'b1),
      .PLL0LOCKDETCLK(1'b0),
      .PLL0FBCLKLOST(),
      .PLL0REFCLKLOST(),
      .PLL0OUTCLK(pll0_clk),
      .PLL0OUTREFCLK(pll0_refclk),

      // PLL 1 is not used.
      .PLL1REFCLKSEL(3'b001),
      .PLL1PD(1'b1),
      .PLL1RESET(1'b0),
      .PLL1LOCK(),
      .PLL1LOCKEN(1'b1),
      .PLL1LOCKDETCLK(1'b0),
      .PLL1FBCLKLOST(),
      .PLL1REFCLKLOST(),
      .PLL1OUTCLK(pll1_clk),
      .PLL1OUTREFCLK(pll1_refclk),

      // The band gap and the termination's calibration (p. 36).
      .BGBYPASSB(1'b1),
      .BGMONITORENB(1'b1),
      .BGPDB(1'b1),
      .BGRCALOVRD(5'b11111),
      .BGRCALOVRDENB(1'b1),
      .RCALENB(1'b1),

      .DRPCLK(1'b0),
      .DRPADDR(8'h00),
      .DRPEN(1'b0),
      .DRPWE(1'b0),
      .DRPDI(16'h0000),
      .DRPDO(),
      .DRPRDY(),
      .DMONITOROUT(),
      .REFCLKOUTMONITOR0(),
      .REFCLKOUTMONITOR1(),
      .PLLRSVD1(16'h0000),
      .PLLRSVD2(5'b00000),
      .PMARSVD(8'h00),
      .PMARSVDOUT()
  );

  gtp_lane #(
      .WIDTH(WIDTH0),
      .GATE_OTHER(GATE_OTHER[0]),
      .SWING(SWING),
      .INVERT_RX(INVERT_RX[0]),
      .INVERT_TX(INVERT_TX[0])
  ) lane0 (
      .clk_board(clk_board),
      .clk_250(clk_250),
      .pll0_clk(pll0_clk),
      .pll0_refclk(pll0_refclk),
      .pll1_clk(pll1_clk),
      .pll1_refclk(pll1_refclk),
      .pll_lock(pll_lock),
      .tx_reset(tx_reset0),
      .tx_ready(tx_ready0),
      .tx_done(tx_done0),
      .rx_gate(rx_gate0),
      .rx_reset(rx_reset0),
      .rx_ready(rx_ready0),
      .rx_pma(rx_pma0),
      .rx_done(rx_done0),
      .drp_enable(drp_enable0),
      .drp_write(drp_write0),
      .drp_written(drp_written0),
      .drp_answered(drp_answered0),
      .drp_read(drp_read0),
      .clk_line(clk_line0),
      .rx_data(rx_data0),
      .rx_k(rx_k0),
      .rx_bad(rx_bad0),
      .search(search0),
      .rx_table(rx_table0),
      .rx_disparity(rx_disparity0),
      .rx_comma(rx_comma0),
      .rx_aligned(rx_aligned0),
      .rx_buffer(rx_buffer0),
      .beat(beat0),
      .sent_data(sent_data0),
      .sent_k(sent_k0),
      .rx_p(rx_p0),
      .rx_n(rx_n0),
      .tx_p(tx_p0),
      .tx_n(tx_n0)
  );

  gtp_lane #(
      .WIDTH(WIDTH1),
      .GATE_OTHER(GATE_OTHER[1]),
      .SWING(SWING),
      .INVERT_RX(INVERT_RX[1]),
      .INVERT_TX(INVERT_TX[1])
  ) lane1 (
      .clk_board(clk_board),
      .clk_250(clk_250),
      .pll0_clk(pll0_clk),
      .pll0_refclk(pll0_refclk),
      .pll1_clk(pll1_clk),
      .pll1_refclk(pll1_refclk),
      .pll_lock(pll_lock),
      .tx_reset(tx_reset1),
      .tx_ready(tx_ready1),
      .tx_done(tx_done1),
      .rx_gate(rx_gate1),
      .rx_reset(rx_reset1),
      .rx_ready(rx_ready1),
      .rx_pma(rx_pma1),
      .rx_done(rx_done1),
      .drp_enable(drp_enable1),
      .drp_write(drp_write1),
      .drp_written(drp_written1),
      .drp_answered(drp_answered1),
      .drp_read(drp_read1),
      .clk_line(clk_line1),
      .rx_data(rx_data1),
      .rx_k(rx_k1),
      .rx_bad(rx_bad1),
      .search(search1),
      .rx_table(rx_table1),
      .rx_disparity(rx_disparity1),
      .rx_comma(rx_comma1),
      .rx_aligned(rx_aligned1),
      .rx_buffer(rx_buffer1),
      .beat(beat1),
      .sent_data(sent_data1),
      .sent_k(sent_k1),
      .rx_p(rx_p1),
      .rx_n(rx_n1),
      .tx_p(tx_p1),
      .tx_n(tx_n1)
  );
endmodule

`default_nettype wire
