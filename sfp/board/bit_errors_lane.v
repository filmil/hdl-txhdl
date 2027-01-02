// SPDX-License-Identifier: Apache-2.0
// One lane of the bit error test: the transceiver, and the lowered units
// that start it, set it up and count its errors.
//
// Written by hand, since it holds what a lowered unit cannot say: the
// transceiver itself, with its ports and its attributes. The logic is in
// `sfp/src` and in `lib/parts/src/gtp.rs`. The page numbers are those of the
// transceivers' guide, UG482 (v1.9).
//
// The lane sends 5 Gb/s, 20 bits with each edge of a 250 MHz clock, and
// both the pattern and its check are the transceiver's own (p. 103 and 159),
// so there is no coding, no alignment and no data from the logic.
//
// The clocks: `clk_board` runs the resets, the counts and the transceiver's
// register port; `clk_line`, from the same source, the words sent; and
// `clk_recovered` the words received. What crosses from one of them to the
// other is bounded in `ax7a200_sfp.xdc`, and `crossings.bzl` checks after the
// routing that each bound meets its registers.
`default_nettype none

module bit_errors_lane (
    input  wire        clk_board,
    input  wire        clk_line,
    input  wire        rst,
    // The PLLs' clocks, and PLL 0's state from its reset.
    input  wire        pll0_clk,
    input  wire        pll0_refclk,
    input  wire        pll1_clk,
    input  wire        pll1_refclk,
    input  wire        pll_down,
    input  wire        pll_up,
    // The cage says that no signal comes in.
    input  wire        loss,
    // The settings, from the host.
    input  wire [ 2:0] pattern,
    input  wire        invert_tx,
    input  wire        invert_rx,
    input  wire        near,
    input  wire [ 3:0] swing,
    input  wire        hold,
    input  wire        spoil,
    input  wire        start,
    input  wire        clear,
    // The counts, for the host.
    output wire        good,
    output wire        seen,
    output wire [47:0] blocks,
    output wire [47:0] wrongs,
    output wire [15:0] state,
    // The cage's pairs.
    input  wire        rx_p,
    input  wire        rx_n,
    output wire        tx_p,
    output wire        tx_n
);
  // The transmitter's reset.
  wire tx_done, tx_gtreset, tx_ready, tx_runs;
  tx_reset tx_start (
      .clk(clk_board),
      .rst(rst),
      .down(pll_down),
      .up(pll_up),
      .ask(1'b0),
      .done(tx_done),
      .reset(tx_gtreset),
      .ready(tx_ready),
      .runs(tx_runs)
  );

  // The receiver's, which also turns the bit of register 0x011 that each of
  // its resets needs on this transceiver (p. 55). Nothing here needs the
  // clock gated, so `gate` is open.
  wire ask, turn, late;
  wire rx_pma_done, rx_done, rx_gtreset, rx_ready, rx_runs;
  wire drp_enable, drp_write, drp_answered;
  wire [15:0] drp_written, drp_read;
  rx_reset rx_start (
      .clk(clk_board),
      .rst(rst),
      .down(pll_down),
      .up(pll_up),
      .ask(ask),
      .pma(rx_pma_done),
      .done(rx_done),
      .turn(turn),
      .answered(drp_answered),
      .read(drp_read),
      .gate(),
      .reset(rx_gtreset),
      .ready(rx_ready),
      .runs(rx_runs),
      .restart(),
      .late(late),
      .enable(drp_enable),
      .write(drp_write),
      .written(drp_written)
  );

  // What the transmitter sends.
  wire [2:0] tx_prbs;
  wire tx_polarity, tx_spoil;
  sfp_sending sending (
      .clk_line(clk_line),
      .rst(1'b0),
      .pattern(pattern),
      .invert(invert_tx),
      .fault(spoil),
      .prbs(tx_prbs),
      .polarity(tx_polarity),
      .spoil(tx_spoil)
  );

  // The receiver's clock, and the errors it finds, 64 words at a time.
  wire recovered, clk_recovered;
  BUFG recovered_buf (
      .I(recovered),
      .O(clk_recovered)
  );
  wire [31:0] rx_data;
  wire [ 2:0] rx_prbs;
  wire [ 6:0] wrong;
  wire rx_error, rx_polarity, moves;
  sfp_checking checking (
      .clk_recovered(clk_recovered),
      .rst(1'b0),
      .err(rx_error),
      .data(rx_data[15:0]),
      .pattern(pattern),
      .invert(invert_rx),
      .prbs(rx_prbs),
      .polarity(rx_polarity),
      .wrong(wrong),
      .moves(moves),
      .turn(turn)
  );

  sfp_counting counting (
      .clk_board(clk_board),
      .rst(rst),
      .runs(rx_runs),
      .sends(tx_runs),
      .late(late),
      .loss(loss),
      .turn(turn),
      .wrong(wrong),
      .moves(moves),
      .clear(clear),
      .start(start),
      .hold(hold),
      .ask(ask),
      .good(good),
      .seen(seen),
      .blocks(blocks),
      .wrongs(wrongs),
      .state(state)
  );

  // The guide leaves many attributes to the vendor's wizard. Where the wizard
  // has another value than the primitive, for 5 Gb/s from 125 MHz, its value
  // is here, also for some parts that are off. Those that are not named are
  // the same in both, or are only the characters and the lengths of commas,
  // clock correction, bonded lanes and SATA, all of which are off.
  GTPE2_CHANNEL #(
      // 5 Gb/s from a PLL at 2.5 GHz, which gives two bits a period (p. 37).
      .RXOUT_DIV(1),
      .TXOUT_DIV(1),
      // The reference clock over this is 25 MHz, for the timers inside.
      .RX_CLK25_DIV(5),
      .TX_CLK25_DIV(5),
      // 20 bits a word, all of them the line's (p. 76 and 77).
      .RX_DATA_WIDTH(20),
      .TX_DATA_WIDTH(20),
      // Through both buffers, whose far side runs on the transceiver's own
      // clocks (p. 98 and 176).
      .RXBUF_EN("TRUE"),
      .TXBUF_EN("TRUE"),
      .RX_XCLK_SEL("RXREC"),
      .TX_XCLK_SEL("TXOUT"),
      .CLK_CORRECT_USE("FALSE"),
      // No clock correction in the receiver's buffer (p. 188), whose first
      // filling is the smaller one of these two even so (p. 190 and 193).
      .RXBUF_ADDR_MODE("FAST"),
      .CLK_COR_MIN_LAT(7),
      .CLK_COR_MAX_LAT(9),
      // The only source that there is without 8b/10b (p. 192).
      .CBCC_DATA_SOURCE_SEL("ENCODED"),
      .TXBUF_RESET_ON_RATE_CHANGE("TRUE"),
      // The clock recovery for a scrambled line at this divider, without a
      // spread spectrum (p. 144, table 4-13).
      .RXCDR_CFG(83'h0_0011_07FE_2060_2104_1010),
      // The input's termination for a line coupled by capacitors, with a bias
      // that the receiver makes itself (p. 129 and 130, mode 3).
      .RX_CM_SEL(2'b11),
      .RX_CM_TRIM(4'b1010),
      .RXLPM_INCM_CFG(1'b1),
      .RXLPM_IPCM_CFG(1'b0),
      // The analog part's, all from the wizard; the guide has a page for the
      // receiver's offset (p. 144) and for the transmitter's interpolator,
      // where 0 is not valid (p. 112).
      .PMA_RSV2(32'h0000_2040),
      .RX_OS_CFG(13'h0080),
      .RXPI_CFG1(1'b1),
      .RXPI_CFG2(1'b1),
      .TXPI_SYNFREQ_PPM(3'b001),
      // For a lane without the buffers and for the power states of PCIe, and
      // from the wizard too (p. 62, 97 and 177).
      .RXDLY_CFG(16'h001F),
      .RXDLY_LCFG(9'h030),
      .RXPHDLY_CFG(24'h084020),
      .TXDLY_CFG(16'h001F),
      .TXDLY_LCFG(9'h030),
      .TXPHDLY_CFG(24'h084020),
      .TXPH_CFG(16'h0780),
      .PD_TRANS_TIME_NONE_P2(8'h3C),
      // How long the receiver's analog part stays in reset, which the write
      // of register 0x011 has to fit into (p. 55).
      .RXPMARESET_TIME(5'h03),
      // The errors are not fed back into the transmitter (p. 159).
      .RXPRBS_ERR_LOOPBACK(1'b0),
      .PCS_PCIE_EN("FALSE"),
      // The simulator takes the resets at their full length.
      .SIM_RESET_SPEEDUP("FALSE"),
      .SIM_VERSION("2.0")
  ) gtp (
      // The line.
      .GTPRXP(rx_p),
      .GTPRXN(rx_n),
      .GTPTXP(tx_p),
      .GTPTXN(tx_n),

      // Both directions from PLL 0.
      .PLL0CLK(pll0_clk),
      .PLL0REFCLK(pll0_refclk),
      .PLL1CLK(pll1_clk),
      .PLL1REFCLK(pll1_refclk),
      .RXSYSCLKSEL(2'b00),
      .TXSYSCLKSEL(2'b00),
      .RXRATE(3'b000),
      .TXRATE(3'b000),
      .RXRATEMODE(1'b0),
      .TXRATEMODE(1'b0),
      .RXRATEDONE(),
      .TXRATEDONE(),

      // The user's clocks: one frequency on both sides of the 20 bits. The
      // receiver's comes out of its analog part (p. 146), and the
      // transmitter's own output is not used.
      .RXOUTCLKSEL(3'b010),
      .RXOUTCLK(recovered),
      .RXOUTCLKFABRIC(),
      .RXOUTCLKPCS(),
      .RXUSRCLK(clk_recovered),
      .RXUSRCLK2(clk_recovered),
      .TXOUTCLKSEL(3'b000),
      .TXOUTCLK(),
      .TXOUTCLKFABRIC(),
      .TXOUTCLKPCS(),
      .TXUSRCLK(clk_line),
      .TXUSRCLK2(clk_line),

      // The resets, each in sequence and whole (p. 40 and 51).
      .GTRXRESET(rx_gtreset),
      .GTTXRESET(tx_gtreset),
      .RXUSERRDY(rx_ready),
      .TXUSERRDY(tx_ready),
      .RXRESETDONE(rx_done),
      .TXRESETDONE(tx_done),
      .RXPMARESETDONE(rx_pma_done),
      .TXPMARESETDONE(),
      .GTRESETSEL(1'b0),
      .RESETOVRD(1'b0),
      .CFGRESET(1'b0),
      .RXPMARESET(1'b0),
      .TXPMARESET(1'b0),
      .RXPCSRESET(1'b0),
      .TXPCSRESET(1'b0),
      .RXPD(2'b00),
      .TXPD(2'b00),

      // The register port, at the one address that the reset writes.
      .DRPCLK(clk_board),
      .DRPADDR(9'h011),
      .DRPEN(drp_enable),
      .DRPWE(drp_write),
      .DRPDI(drp_written),
      .DRPDO(drp_read),
      .DRPRDY(drp_answered),

      // The pattern, sent and checked. The transceiver's own count of errors
      // can only be read at the register port, so it is left alone.
      .TXPRBSSEL(tx_prbs),
      .TXPRBSFORCEERR(tx_spoil),
      .TXPOLARITY(tx_polarity),
      .RXPRBSSEL(rx_prbs),
      .RXPRBSERR(rx_error),
      .RXPRBSCNTRESET(1'b0),
      .RXPOLARITY(rx_polarity),
      .LOOPBACK({1'b0, near, 1'b0}),

      // The driver: the host's swing, and no emphasis (p. 114 to 118).
      .TXDIFFCTRL(swing),
      .TXBUFDIFFCTRL(3'b100),
      .TXPOSTCURSOR(5'b00000),
      .TXPOSTCURSORINV(1'b0),
      .TXPRECURSOR(5'b00000),
      .TXPRECURSORINV(1'b0),
      .TXMAINCURSOR(7'b0000000),
      .TXMARGIN(3'b000),
      .TXSWING(1'b0),
      .TXDEEMPH(1'b0),
      .TXDIFFPD(1'b0),
      .TXELECIDLE(1'b0),
      .TXINHIBIT(1'b0),
      .TXPDELECIDLEMODE(1'b0),
      .TXPISOPD(1'b0),

      // The equalizer adapts by itself (p. 139), and so does the offset.
      .RXLPMRESET(1'b0),
      .RXLPMHFHOLD(1'b0),
      .RXLPMHFOVRDEN(1'b0),
      .RXLPMLFHOLD(1'b0),
      .RXLPMLFOVRDEN(1'b0),
      .RXLPMOSINTNTRLEN(1'b0),
      .RXDFEXYDEN(1'b0),
      .RXOSHOLD(1'b0),
      .RXOSOVRDEN(1'b0),
      .RXOSCALRESET(1'b0),

      // Not in the guide, or there without a value: these are what the
      // vendor's wizard is known to write.
      .RXOSINTCFG(4'b0010),
      .RXOSINTEN(1'b1),
      .RXOSINTHOLD(1'b0),
      .RXOSINTID0(4'b0000),
      .RXOSINTNTRLEN(1'b0),
      .RXOSINTOVRDEN(1'b0),
      .RXOSINTPD(1'b0),
      .RXOSINTSTROBE(1'b0),
      .RXOSINTTESTOVRDEN(1'b0),
      .RXOSINTDONE(),
      .RXOSINTSTARTED(),
      .RXOSINTSTROBEDONE(),
      .RXOSINTSTROBESTARTED(),
      .RXADAPTSELTEST(14'b0),
      .TSTIN(20'hfffff),
      .GTRSVD(16'h0000),
      .PCSRSVDIN(16'h0000),
      .PCSRSVDOUT(),
      .PMARSVDIN0(1'b0),
      .PMARSVDIN1(1'b0),
      .PMARSVDIN2(1'b0),
      .PMARSVDIN3(1'b0),
      .PMARSVDIN4(1'b0),
      .PMARSVDOUT0(),
      .PMARSVDOUT1(),
      .CLKRSVD0(1'b0),
      .CLKRSVD1(1'b0),
      .SETERRSTATUS(1'b0),
      .SIGVALIDCLK(1'b0),

      // The clock recovery runs free of the logic (p. 143).
      .RXCDRFREQRESET(1'b0),
      .RXCDRHOLD(1'b0),
      .RXCDROVRDEN(1'b0),
      .RXCDRRESET(1'b0),
      .RXCDRRESETRSV(1'b0),
      .RXCDRLOCK(),

      // The buffers are in use, so the ways around them are off (p. 94 and
      // 173). The two power downs, `RXPHDLYPD` and `TXPHDLYPD`, are where the
      // vendor's two sources differ: the guide has them high without a way
      // around a buffer (p. 96 and 175), the vendor's wizard has them low for
      // the same buffers. They are low here, as the vendor's model of the
      // transceiver gives words with both low and only x with both high. The
      // model doesn't say what a device does with them high.
      //
      // Nor are the clocks' phases aligned. The guide asks for it where the two
      // ends have an oscillator each and the receiver corrects no clock
      // (p. 214), which is read here as meant for a receiver without its
      // buffer, where the way to do it stands (p. 176). The vendor's wizard
      // was told of two ends 100 ppm apart, with the buffer and no encoding,
      // and it aligns nothing either.
      .RXBUFRESET(1'b0),
      .RXBUFSTATUS(),
      .TXBUFSTATUS(),
      .RXDDIEN(1'b0),
      .RXDLYBYPASS(1'b1),
      .RXDLYEN(1'b0),
      .RXDLYOVRDEN(1'b0),
      .RXDLYSRESET(1'b0),
      .RXDLYSRESETDONE(),
      .RXPHALIGN(1'b0),
      .RXPHALIGNDONE(),
      .RXPHALIGNEN(1'b0),
      .RXPHDLYPD(1'b0),
      .RXPHDLYRESET(1'b0),
      .RXPHMONITOR(),
      .RXPHOVRDEN(1'b0),
      .RXPHSLIPMONITOR(),
      .RXSYNCALLIN(1'b0),
      .RXSYNCDONE(),
      .RXSYNCIN(1'b0),
      .RXSYNCMODE(1'b0),
      .RXSYNCOUT(),
      .TXDLYBYPASS(1'b1),
      .TXDLYEN(1'b0),
      .TXDLYHOLD(1'b0),
      .TXDLYOVRDEN(1'b0),
      .TXDLYSRESET(1'b0),
      .TXDLYSRESETDONE(),
      .TXDLYUPDOWN(1'b0),
      .TXPHALIGN(1'b0),
      .TXPHALIGNDONE(),
      .TXPHALIGNEN(1'b0),
      .TXPHDLYPD(1'b0),
      .TXPHDLYRESET(1'b0),
      .TXPHDLYTSTCLK(1'b0),
      .TXPHINIT(1'b0),
      .TXPHINITDONE(),
      .TXPHOVRDEN(1'b0),
      .TXSYNCALLIN(1'b0),
      .TXSYNCDONE(),
      .TXSYNCIN(1'b0),
      .TXSYNCMODE(1'b0),
      .TXSYNCOUT(),
      .TXPIPPMEN(1'b0),
      .TXPIPPMOVRDEN(1'b0),
      .TXPIPPMPD(1'b0),
      .TXPIPPMSEL(1'b1),
      .TXPIPPMSTEPSIZE(5'b00000),

      // No coding, no commas, no channel of several lanes, no gearbox. Of
      // the word received only the line's movement is looked at.
      .RXDATA(rx_data),
      .TXDATA(32'h0000_0000),
      .RX8B10BEN(1'b0),
      .RXCHARISCOMMA(),
      .RXCHARISK(),
      .RXDISPERR(),
      .RXNOTINTABLE(),
      .RXBYTEISALIGNED(),
      .RXBYTEREALIGN(),
      .RXCOMMADET(),
      .RXCOMMADETEN(1'b0),
      .RXMCOMMAALIGNEN(1'b0),
      .RXPCOMMAALIGNEN(1'b0),
      .RXSLIDE(1'b0),
      .RXCLKCORCNT(),
      .RXCHANBONDSEQ(),
      .RXCHANISALIGNED(),
      .RXCHANREALIGN(),
      .RXCHBONDEN(1'b0),
      .RXCHBONDI(4'b0000),
      .RXCHBONDLEVEL(3'b000),
      .RXCHBONDMASTER(1'b0),
      .RXCHBONDO(),
      .RXCHBONDSLAVE(1'b0),
      .RXDATAVALID(),
      .RXGEARBOXSLIP(1'b0),
      .RXHEADER(),
      .RXHEADERVALID(),
      .RXSTARTOFSEQ(),
      .TX8B10BEN(1'b0),
      .TX8B10BBYPASS(4'b0000),
      .TXCHARDISPMODE(4'b0000),
      .TXCHARDISPVAL(4'b0000),
      .TXCHARISK(4'b0000),
      .TXGEARBOXREADY(),
      .TXHEADER(3'b000),
      .TXSEQUENCE(7'b0000000),
      .TXSTARTSEQ(1'b0),

      // Neither PCIe nor SATA, no eye scan, no monitor.
      .PHYSTATUS(),
      .RXSTATUS(),
      .RXVALID(),
      .RXELECIDLE(),
      .RXELECIDLEMODE(2'b11),
      .RXOOBRESET(1'b0),
      .RXCOMINITDET(),
      .RXCOMSASDET(),
      .RXCOMWAKEDET(),
      .TXCOMFINISH(),
      .TXCOMINIT(1'b0),
      .TXCOMSAS(1'b0),
      .TXCOMWAKE(1'b0),
      .TXDETECTRX(1'b0),
      .EYESCANDATAERROR(),
      .EYESCANMODE(1'b0),
      .EYESCANRESET(1'b0),
      .EYESCANTRIGGER(1'b0),
      .DMONFIFORESET(1'b0),
      .DMONITORCLK(1'b0),
      .DMONITOROUT()
  );
endmodule

`default_nettype wire
