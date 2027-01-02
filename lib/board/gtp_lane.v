// SPDX-License-Identifier: Apache-2.0
//
// One lane of a serial link at 5 Gb/s: a GTP transceiver of the seven series,
// the buffer of the clock it recovers, and that clock's gate (issue 2333).
//
// Written by hand, since it holds what a lowered unit cannot say: the
// transceiver itself, with its ports and its attributes. There is no other
// logic here. The resets come from the units of `lib/parts/src/gtp.rs`, and
// the order of the characters from `lineorder.rs`; `gtp_ends.v` joins them.
// The page numbers are those of the transceivers' guide, UG482 (v1.9).
//
// Four characters go each way with each edge of a 125 MHz clock, coded as
// 8b/10b in the transceiver. Character 0, bits 7 to 0, is the first on the
// line. What is sent is in that order. What is received has the comma on
// character 0 or on character 2, which changes from one start to the next.
//
// The clocks: `clk_board`, 125 MHz, runs the sending side and the register
// port; `clk_250`, from the same source, the inside of the transmitter.
// `clk_line` is every second pulse of the clock recovered from the line,
// behind its gate: it stands still, low, while `rx_gate` or the PLL's lock is
// low, and everything on it keeps its value then. The recovered clock itself
// does not leave the lane.
//
// The receiver takes both: RXUSRCLK is the recovered clock behind its buffer,
// RXUSRCLK2 is `clk_line`, at half its rate (p. 214, table 4-45). The guide
// wants their rising edges together, with as little skew as can be, and so
// both from global buffers (p. 214). That is so by their place: two global
// buffers of one net, each of them straight to the transceiver. Nothing here
// shows how far apart they come. The timing report of the design has to: the
// transceiver's own paths between the two, and the skew it finds there.
// `clk_line` is high for a quarter of its period, as long as the recovered
// clock is, and not for half of it. The guide says nothing on that. The same
// report shows the width of its pulses against what the transceiver wants.
//
// `rx_pma` and the lock belong to no clock. `tx_done` is on TXUSRCLK2, which is
// `clk_board` (p. 43), and `rx_done` on RXUSRCLK2, which is `clk_line` (p. 51).
// The reset units take all four over two flip-flops.
//
// The same transceiver is set in the bit error test of the two cages, and
// `gtp_lists_test` compares the two: a difference has to be listed there.
`default_nettype none
`timescale 1ps / 1ps

module gtp_lane #(
    // The driver's swing, 743 mV (p. 115).
    parameter [3:0] SWING = 4'b1000,
    // A pair whose two wires are exchanged on the board.
    parameter INVERT_RX = 1'b0,
    parameter INVERT_TX = 1'b0
) (
    input  wire        clk_board,
    input  wire        clk_250,
    // The PLLs' clocks, and PLL 0's own lock, without a synchroniser.
    input  wire        pll0_clk,
    input  wire        pll0_refclk,
    input  wire        pll1_clk,
    input  wire        pll1_refclk,
    input  wire        pll_lock,
    // The transmitter's reset.
    input  wire        tx_reset,
    input  wire        tx_ready,
    output wire        tx_done,
    // The receiver's.
    input  wire        rx_gate,
    input  wire        rx_reset,
    input  wire        rx_ready,
    output wire        rx_pma,
    output wire        rx_done,
    // The register that each reset of the receiver turns a bit of.
    input  wire        drp_enable,
    input  wire        drp_write,
    input  wire [15:0] drp_written,
    output wire        drp_answered,
    output wire [15:0] drp_read,
    // What was received, on `clk_line`.
    output wire        clk_line,
    output wire [31:0] rx_data,
    output wire [ 3:0] rx_k,
    output wire [ 3:0] rx_bad,
    input  wire        search,
    // What is sent, on `clk_board`.
    input  wire [31:0] sent_data,
    input  wire [ 3:0] sent_k,
    // The line's pairs.
    input  wire        rx_p,
    input  wire        rx_n,
    output wire        tx_p,
    output wire        tx_n
);
  // The recovered clock: through a buffer of its own for the receiver's
  // inside, and through the gate, which halves it, for the words.
  wire recovered, clk_recovered;
  BUFG recovered_buf (
      .I(recovered),
      .O(clk_recovered)
  );
  line_clock_gate line_gate (
      .clk_board(clk_board),
      .gate(rx_gate),
      .lock(pll_lock),
      .clk_recovered(recovered),
      .clk_250(clk_recovered),
      .clk_half(clk_line)
  );

  // A character that is not in the table, or that has the wrong disparity.
  wire [3:0] not_in_table, disparity;
  assign rx_bad = not_in_table | disparity;

  // The guide leaves many attributes to the vendor's wizard. Where the wizard
  // has another value than the primitive, for 5 Gb/s from 125 MHz, its value
  // is here, also for some parts that are off. Those that are not named are
  // the same in both, or are only the characters and the lengths of clock
  // correction, bonded lanes and SATA, all of which are off.
  GTPE2_CHANNEL #(
      // 5 Gb/s from a PLL at 2.5 GHz, which gives two bits a period (p. 37).
      .RXOUT_DIV(1),
      .TXOUT_DIV(1),
      // The reference clock over this is 25 MHz, for the timers inside.
      .RX_CLK25_DIV(5),
      .TX_CLK25_DIV(5),
      // 40 bits of the line a word, which are four characters.
      .RX_DATA_WIDTH(40),
      .TX_DATA_WIDTH(40),
      // The comma of either disparity that is looked for, all ten bits of it,
      // as K28.5 is the only one sent. It goes to an even character, 0 or 2.
      .ALIGN_COMMA_DOUBLE("FALSE"),
      .ALIGN_COMMA_ENABLE(10'b1111111111),
      .ALIGN_COMMA_WORD(2),
      .ALIGN_MCOMMA_DET("TRUE"),
      .ALIGN_MCOMMA_VALUE(10'b1010000011),
      .ALIGN_PCOMMA_DET("TRUE"),
      .ALIGN_PCOMMA_VALUE(10'b0101111100),
      // The comma that moves the receiver comes out with the words after it
      // (p. 168). `LineOrder` doesn't need it: while it lets the receiver
      // move it has no order, and it counts eight good idle words anew.
      // The wizard has it so too, for this alignment.
      .SHOW_REALIGN_COMMA("TRUE"),
      // Only which commas raise `RXCHARISCOMMA` (p. 173), which is open.
      .DEC_VALID_COMMA_ONLY("TRUE"),
      // Through both buffers, whose far side runs on the transceiver's own
      // clocks (p. 98 and 176).
      .RXBUF_EN("TRUE"),
      .TXBUF_EN("TRUE"),
      .RX_XCLK_SEL("RXREC"),
      .TX_XCLK_SEL("TXOUT"),
      .CLK_CORRECT_USE("FALSE"),
      // No clock correction in the receiver's buffer (p. 188), whose first
      // filling is the smaller one of these two even so (p. 190 and 193).
      // Both are the wizard's for 8b/10b at 40 bits.
      .RXBUF_ADDR_MODE("FAST"),
      .CLK_COR_MIN_LAT(8),
      .CLK_COR_MAX_LAT(10),
      // The characters as they are decoded (p. 192).
      .CBCC_DATA_SOURCE_SEL("DECODED"),
      .TXBUF_RESET_ON_RATE_CHANGE("TRUE"),
      // The clock recovery for 8b/10b at this divider, for two ends that are
      // up to 200 ppm apart (p. 145, table 4-15).
      .RXCDR_CFG(83'h0_0001_07FE_4060_0104_1010),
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

      // The user's clocks: 20 bits with each edge inside, and 40 at the
      // ports, at half the frequency. The receiver's comes out of its analog
      // part (p. 146), and the transmitter's own output is not used.
      .RXOUTCLKSEL(3'b010),
      .RXOUTCLK(recovered),
      .RXOUTCLKFABRIC(),
      .RXOUTCLKPCS(),
      .RXUSRCLK(clk_recovered),
      .RXUSRCLK2(clk_line),
      .TXOUTCLKSEL(3'b000),
      .TXOUTCLK(),
      .TXOUTCLKFABRIC(),
      .TXOUTCLKPCS(),
      .TXUSRCLK(clk_250),
      .TXUSRCLK2(clk_board),

      // The resets, each in sequence and whole (p. 40 and 51).
      .GTRXRESET(rx_reset),
      .GTTXRESET(tx_reset),
      .RXUSERRDY(rx_ready),
      .TXUSERRDY(tx_ready),
      .RXRESETDONE(rx_done),
      .TXRESETDONE(tx_done),
      .RXPMARESETDONE(rx_pma),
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

      // No pattern, and no loopback.
      .TXPRBSSEL(3'b000),
      .TXPRBSFORCEERR(1'b0),
      .TXPOLARITY(INVERT_TX),
      .RXPRBSSEL(3'b000),
      .RXPRBSERR(),
      .RXPRBSCNTRESET(1'b0),
      .RXPOLARITY(INVERT_RX),
      .LOOPBACK(3'b000),

      // The driver: no emphasis (p. 114 to 118).
      .TXDIFFCTRL(SWING),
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
      // Nothing aligns the phases of the receiver's clocks. For two ends with
      // an oscillator each and no clock correction the guide asks for it
      // (p. 214), which is read here as meant for a receiver without its
      // buffer, where the way to do it stands (p. 176). The vendor's wizard
      // was told of two ends 100 ppm apart, with the buffer, 8b/10b and 40
      // bits, and it aligns nothing either: its pins are as the ones here.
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

      // The words. The receiver moves to a comma only while `search` is high.
      .RXDATA(rx_data),
      .TXDATA(sent_data),
      .RX8B10BEN(1'b1),
      .RXCHARISCOMMA(),
      .RXCHARISK(rx_k),
      .RXDISPERR(disparity),
      .RXNOTINTABLE(not_in_table),
      .RXBYTEISALIGNED(),
      .RXBYTEREALIGN(),
      .RXCOMMADET(),
      .RXCOMMADETEN(1'b1),
      .RXMCOMMAALIGNEN(search),
      .RXPCOMMAALIGNEN(search),
      .RXSLIDE(1'b0),
      .TX8B10BEN(1'b1),
      .TX8B10BBYPASS(4'b0000),
      .TXCHARDISPMODE(4'b0000),
      .TXCHARDISPVAL(4'b0000),
      .TXCHARISK(sent_k),

      // No channel of several lanes, no gearbox.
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
