// SPDX-License-Identifier: Apache-2.0
// The bit error test of the two SFP cages of the Alinx AX7A200B.
//
// Written by hand, since it holds what a lowered unit cannot say: the
// reference clock's input buffer, the PLL that both lanes share, the clock
// generator and the scan register's primitive. A lane's transceiver is in
// `bit_errors_lane.v`, and the logic in `sfp/src`. The page numbers are
// those of the transceivers' guide, UG482 (v1.9).
//
// One bitstream serves every board: each lane sends the pattern and checks
// what comes in, whoever sends it. So the same one tests a board alone, with
// the loopback inside its transceivers, and two boards with cables between
// them.
//
// The clocks come from the board's 125 MHz oscillator for the transceivers,
// through its input buffer and not from a transceiver, so they run whatever
// happens to the PLL, to a lane or to a cable. One generator makes both, 125
// MHz for the logic and 250 MHz for the words sent.
//
// That buffer is part of a transceiver's tile, so its clock may begin only
// after the configuration, or break off while the generator locks. The
// clocking guide, UG472 (v1.14), has the generator lock by itself after
// power on (p. 83), but asks for a reset when its input clock changes (p. 78)
// or comes back (p. 91). So the board's other oscillator, of 200 MHz, watches
// the lock, and resets the generator for as long as there is none.
//
// The reset is the generator's lock, brought to the board's clock. The
// registers on the lanes' clocks have none: they start with the
// configuration.
//
// The LEDs are lit when driven low: LED1 the first cage's lane is good, LED2
// the second one's, LED3 an error since the counts began, which stays, LED4
// the PLL is up. The same and the counts are read through the JTAG cable, at
// USER4; `sfp/src/readout.rs` says how.
//
// The cages' transmitters are switched on, which an optical module needs and
// a passive cable does not look at.
`default_nettype none

module sfp_bit_errors_top (
    // The transceivers' reference clock, 125 MHz.
    input  wire refclk_p,
    input  wire refclk_n,
    // The board's 200 MHz.
    input  wire sys_clk_p,
    input  wire sys_clk_n,
    // The first cage, lane 0.
    input  wire sfp1_rx_p,
    input  wire sfp1_rx_n,
    output wire sfp1_tx_p,
    output wire sfp1_tx_n,
    output wire sfp1_tx_dis,
    input  wire sfp1_loss,
    // The second cage, lane 1.
    input  wire sfp2_rx_p,
    input  wire sfp2_rx_n,
    output wire sfp2_tx_p,
    output wire sfp2_tx_n,
    output wire sfp2_tx_dis,
    input  wire sfp2_loss,
    output wire led1,
    output wire led2,
    output wire led3,
    output wire led4
);
  assign sfp1_tx_dis = 1'b0;
  assign sfp2_tx_dis = 1'b0;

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

  // The generator's reset: 80 ns in each 328 us without a lock. It locks
  // within 100 us (DS181, MMCM_TLOCKMAX).
  wire sys, clk_sys, locked;
  IBUFDS sys_in (
      .I(sys_clk_p),
      .IB(sys_clk_n),
      .O(sys)
  );
  BUFG sys_bufg (
      .I(sys),
      .O(clk_sys)
  );
  (* ASYNC_REG = "TRUE" *) reg [1:0] locked_sync = 2'b00;
  reg [15:0] unlocked = 16'd0;
  reg mmcm_rst = 1'b0;
  always @(posedge clk_sys) begin
    locked_sync <= {locked_sync[0], locked};
    unlocked <= locked_sync[1] ? 16'd0 : unlocked + 16'd1;
    mmcm_rst <= !locked_sync[1] && &unlocked[15:4];
  end

  // 125 MHz times 8 is 1 GHz, over 8 and over 4.
  wire fb, fb_buf, board, line;
  wire clk_board, clk_line;
  MMCME2_BASE #(
      .CLKIN1_PERIOD(8.0),
      .DIVCLK_DIVIDE(1),
      .CLKFBOUT_MULT_F(8.0),
      .CLKOUT0_DIVIDE_F(8.0),
      .CLKOUT1_DIVIDE(4)
  ) mmcm (
      .CLKIN1(refclk_buf),
      .CLKFBIN(fb_buf),
      .CLKFBOUT(fb),
      .CLKFBOUTB(),
      .CLKOUT0(board),
      .CLKOUT0B(),
      .CLKOUT1(line),
      .CLKOUT1B(),
      .CLKOUT2(),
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
  BUFG line_bufg (
      .I(line),
      .O(clk_line)
  );

  // The reset does not wait for the clock, which may stand still without the
  // lock. It ends two clocks after the lock.
  (* ASYNC_REG = "TRUE" *) reg [1:0] rst_sync = 2'b11;
  always @(posedge clk_board or negedge locked)
    if (!locked) rst_sync <= 2'b11;
    else rst_sync <= {rst_sync[0], 1'b0};
  wire rst = rst_sync[1];

  // The PLL for both lanes: 125 MHz times 4 and times 5 (p. 37).
  wire pll_down, pll_reset_out, pll_up, pll_lock;
  wire pll0_clk, pll0_refclk, pll1_clk, pll1_refclk;
  pll_reset pll_start (
      .clk(clk_board),
      .rst(rst),
      .steady(locked),
      .lock(pll_lock),
      .down(pll_down),
      .reset(pll_reset_out),
      .up(pll_up)
  );

  // The clock that watches the PLL's lock must come neither from the PLL's
  // reference nor from the PLL (p. 36). The watch is off, as nothing here
  // looks at it, and the lock itself does not need it.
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
      .PLL0RESET(pll_reset_out),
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

  // The two lanes, and between them and the cable the register.
  wire [2:0] pattern_0, pattern_1;
  wire [3:0] swing_0, swing_1;
  wire invert_tx_0, invert_tx_1, invert_rx_0, invert_rx_1;
  wire near_0, near_1, hold_0, hold_1;
  wire spoil_0, spoil_1, start_0, start_1, clear_0, clear_1;
  wire good_0, good_1, seen_0, seen_1;
  wire [47:0] blocks_0, blocks_1, wrongs_0, wrongs_1;
  wire [15:0] state_0, state_1;

  bit_errors_lane lane0 (
      .clk_board(clk_board),
      .clk_line(clk_line),
      .rst(rst),
      .pll0_clk(pll0_clk),
      .pll0_refclk(pll0_refclk),
      .pll1_clk(pll1_clk),
      .pll1_refclk(pll1_refclk),
      .pll_down(pll_down),
      .pll_up(pll_up),
      .loss(sfp1_loss),
      .pattern(pattern_0),
      .invert_tx(invert_tx_0),
      .invert_rx(invert_rx_0),
      .near(near_0),
      .swing(swing_0),
      .hold(hold_0),
      .spoil(spoil_0),
      .start(start_0),
      .clear(clear_0),
      .good(good_0),
      .seen(seen_0),
      .blocks(blocks_0),
      .wrongs(wrongs_0),
      .state(state_0),
      .rx_p(sfp1_rx_p),
      .rx_n(sfp1_rx_n),
      .tx_p(sfp1_tx_p),
      .tx_n(sfp1_tx_n)
  );

  bit_errors_lane lane1 (
      .clk_board(clk_board),
      .clk_line(clk_line),
      .rst(rst),
      .pll0_clk(pll0_clk),
      .pll0_refclk(pll0_refclk),
      .pll1_clk(pll1_clk),
      .pll1_refclk(pll1_refclk),
      .pll_down(pll_down),
      .pll_up(pll_up),
      .loss(sfp2_loss),
      .pattern(pattern_1),
      .invert_tx(invert_tx_1),
      .invert_rx(invert_rx_1),
      .near(near_1),
      .swing(swing_1),
      .hold(hold_1),
      .spoil(spoil_1),
      .start(start_1),
      .clear(clear_1),
      .good(good_1),
      .seen(seen_1),
      .blocks(blocks_1),
      .wrongs(wrongs_1),
      .state(state_1),
      .rx_p(sfp2_rx_p),
      .rx_n(sfp2_rx_n),
      .tx_p(sfp2_tx_p),
      .tx_n(sfp2_tx_n)
  );

  // The instance's name is the one that the constraints look for.
  wire tck, sel, shift, capture, update, tdi, tdo;
  bscan_user4 dbg_bscan (
      .tck(tck),
      .sel(sel),
      .shift(shift),
      .capture(capture),
      .update(update),
      .tdi(tdi),
      .reset(),
      .tdo(tdo)
  );
  sfp_readout readout (
      .tck(tck),
      .clk_board(clk_board),
      .rst(rst),
      .sel(sel),
      .shift(shift),
      .capture(capture),
      .update(update),
      .tdi(tdi),
      .up(pll_up),
      .blocks_0(blocks_0),
      .blocks_1(blocks_1),
      .wrongs_0(wrongs_0),
      .wrongs_1(wrongs_1),
      .states_0(state_0),
      .states_1(state_1),
      .tdo(tdo),
      .pattern_0(pattern_0),
      .pattern_1(pattern_1),
      .invert_tx_0(invert_tx_0),
      .invert_tx_1(invert_tx_1),
      .invert_rx_0(invert_rx_0),
      .invert_rx_1(invert_rx_1),
      .near_0(near_0),
      .near_1(near_1),
      .swing_0(swing_0),
      .swing_1(swing_1),
      .hold_0(hold_0),
      .hold_1(hold_1),
      .spoil_0(spoil_0),
      .spoil_1(spoil_1),
      .start_0(start_0),
      .start_1(start_1),
      .clear_0(clear_0),
      .clear_1(clear_1)
  );

  assign led1 = ~good_0;
  assign led2 = ~good_1;
  assign led3 = ~(seen_0 | seen_1);
  assign led4 = ~pll_up;
endmodule

`default_nettype wire
