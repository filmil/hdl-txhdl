// SPDX-License-Identifier: Apache-2.0
//
// One lane of a serial link at 5 Gb/s: a GTP transceiver of the seven series,
// the buffer of the clock it recovers, and that clock's gate (issue 2333).
//
// Written by hand, since it holds what a lowered unit cannot say: the
// transceiver itself, with its ports and its attributes. The only logic here
// joins and parts the words. The resets come from the units of
// `lib/parts/src/gtp.rs`, and the order of the characters from `lineorder.rs`;
// `gtp_ends.v` joins them. The page numbers are those of the transceivers'
// guide, UG482 (v1.9).
//
// Four characters go each way with each edge of a 125 MHz clock, coded as
// 8b/10b in the transceiver. Character 0, bits 7 to 0, is the first on the
// line. What is sent is in that order. What is received has the comma on any
// of the four, and which one it is may change from one start to the next.
//
// The clocks: `clk_board`, 125 MHz, runs the sending side and the register
// port; `clk_250`, from the same source, the inside of the transmitter.
// `clk_line` is every second pulse of the clock recovered from the line,
// behind its gate: it stands still, low, while `rx_gate` or the PLL's lock is
// low, and everything on it keeps its value then. The recovered clock itself
// does not leave the lane; `beat` does, which says that it runs.
//
// The transceiver has two characters a clock at its ports, and one clock for
// each side: the recovered one behind its buffer for the receiver's inputs,
// and `clk_250` for the transmitter's. So it runs in the bit error test of the
// two cages too. `clk_line` is for the fabric alone. Here two clocks' worth
// are joined to a word, and a word is taken apart.
//
// With `WIDTH` at 40 the transceiver has the four characters itself. Then
// RXUSRCLK2 is `clk_line` and TXUSRCLK2 is `clk_board`, each at half the rate
// of the other clock (p. 214, table 4-45). The guide wants the receiver's two
// with their rising edges together and as little skew as can be. `clk_line` is
// high for a quarter of its period only, and the guide says nothing on that.
//
// `rx_pma` and the lock belong to no clock. `tx_done` is on TXUSRCLK2 (p. 43),
// and `rx_done` on RXUSRCLK2 (p. 51).
// The reset units take all four over two flip-flops.
//
// The same transceiver is set in the bit error test of the two cages, and
// `gtp_lists_test` compares the two: a difference has to be listed there.
`default_nettype none
`timescale 1ps / 1ps

module gtp_lane #(
    // The bits of the line in a clock of the transceiver's ports: 20, or 40.
    parameter integer WIDTH = 20,
    // `OTHER` of the clock's gate.
    parameter GATE_OTHER = 1'b1,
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
    // What a look at the line wants to know, on `clk_line`: the two parts of
    // `rx_bad`, not in the table and the wrong disparity; that the receiver
    // saw a comma; that it takes itself for aligned, at 20 bits as of the
    // later half of the word; and the state of its buffer, which is 5 at an
    // underflow and 6 at an overflow (p. 187).
    output wire [ 3:0] rx_table,
    output wire [ 3:0] rx_disparity,
    output wire        rx_comma,
    output wire        rx_aligned,
    output wire [ 2:0] rx_buffer,
    // The recovered clock over 32, before the gate, so it changes as long as
    // that clock runs. It belongs to no clock outside.
    output wire        beat,
    // What is sent, on `clk_board`. At 20 bits the lane takes it on `clk_250`,
    // so it has 4 ns to get here and not 8.
    input  wire [31:0] sent_data,
    input  wire [ 3:0] sent_k,
    // The line's pairs.
    input  wire        rx_p,
    input  wire        rx_n,
    output wire        tx_p,
    output wire        tx_n
);
  // The recovered clock: through a buffer of its own for the receiver's
  // inside, and for its ports too at 20 bits; and through the gate, which
  // halves it, for the words. The two rise together, and Vivado times the
  // ways between them, `search` and the halves of a word.
  wire recovered, clk_recovered;
  BUFG recovered_buf (
      .I(recovered),
      .O(clk_recovered)
  );
  line_clock_gate #(
      .OTHER(GATE_OTHER)
  ) line_gate (
      .clk_board(clk_board),
      .gate(rx_gate),
      .lock(pll_lock),
      .clk_recovered(recovered),
      .clk_250(clk_recovered),
      .clk_half(clk_line)
  );

  reg [4:0] beats = 5'd0;
  always @(posedge clk_recovered) beats <= beats + 5'd1;
  assign beat = beats[4];

  // The transceiver's ports, of which the upper half has nothing at 20 bits,
  // and their clocks.
  wire [31:0] got_data, give_data;
  wire [3:0] got_k, got_table, got_disparity, give_k;
  wire got_comma, got_aligned;
  wire [2:0] got_buffer;
  wire clk_got, clk_give;
  generate
    if (WIDTH == 20) begin : halves
      assign clk_got  = clk_recovered;
      assign clk_give = clk_250;

      // Received: the earlier two characters are the lower ones. Which two
      // make a word is as it comes, so a comma may be in either of them. The
      // earlier half waits in `last` for the edge of `clk_line`, which is the
      // recovered clock's next one. An underflow or an overflow of the buffer
      // in either half is told.
      reg [15:0] last_data = 16'd0;
      reg [1:0] last_k = 2'd0, last_table = 2'd0, last_disparity = 2'd0;
      reg last_comma = 1'b0;
      reg [2:0] last_buffer = 3'd0;
      always @(posedge clk_recovered) begin
        last_data <= got_data[15:0];
        last_k <= got_k[1:0];
        last_table <= got_table[1:0];
        last_disparity <= got_disparity[1:0];
        last_comma <= got_comma;
        last_buffer <= got_buffer;
      end
      reg [31:0] word = 32'd0;
      reg [3:0] word_k = 4'd0, word_table = 4'd0, word_disparity = 4'd0;
      reg word_comma = 1'b0, word_aligned = 1'b0;
      reg [2:0] word_buffer = 3'd0;
      always @(posedge clk_line) begin
        word <= {got_data[15:0], last_data};
        word_k <= {got_k[1:0], last_k};
        word_table <= {got_table[1:0], last_table};
        word_disparity <= {got_disparity[1:0], last_disparity};
        word_comma <= got_comma | last_comma;
        word_aligned <= got_aligned;
        word_buffer <= last_buffer[2] ? last_buffer : got_buffer;
      end
      assign rx_data = word;
      assign rx_k = word_k;
      assign rx_table = word_table;
      assign rx_disparity = word_disparity;
      assign rx_comma = word_comma;
      assign rx_aligned = word_aligned;
      assign rx_buffer = word_buffer;

      // Sent: `turn` changes with each word, so the clock of `clk_250` in
      // which it differs from `turned` is the first of the word's two. Both
      // clocks are of one generator.
      reg turn = 1'b0;
      always @(posedge clk_board) turn <= !turn;
      reg turned = 1'b0;
      reg [15:0] half = 16'd0;
      reg [1:0] half_k = 2'd0;
      always @(posedge clk_250) begin
        turned <= turn;
        half <= turn != turned ? sent_data[15:0] : sent_data[31:16];
        half_k <= turn != turned ? sent_k[1:0] : sent_k[3:2];
      end
      assign give_data = {16'h0000, half};
      assign give_k = {2'b00, half_k};
    end else begin : whole
      assign clk_got = clk_line;
      assign clk_give = clk_board;
      assign rx_data = got_data;
      assign rx_k = got_k;
      assign rx_table = got_table;
      assign rx_disparity = got_disparity;
      assign rx_comma = got_comma;
      assign rx_aligned = got_aligned;
      assign rx_buffer = got_buffer;
      assign give_data = sent_data;
      assign give_k = sent_k;
    end
  endgenerate

  // A character that is not in the table, or that has the wrong disparity.
  assign rx_bad = rx_table | rx_disparity;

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
      // The bits of the line in a clock of the ports.
      .RX_DATA_WIDTH(WIDTH),
      .TX_DATA_WIDTH(WIDTH),
      // The comma of either disparity that is looked for, all ten bits of it,
      // as K28.5 is the only one sent. It may go to any character: for a clock
      // correction sequence of one character, which is the primitive's own
      // value and is not used here, the guide allows nothing else (p. 197,
      // table 4-38).
      .ALIGN_COMMA_DOUBLE("FALSE"),
      .ALIGN_COMMA_ENABLE(10'b1111111111),
      .ALIGN_COMMA_WORD(1),
      .CLK_COR_SEQ_LEN(1),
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
      // Both are the wizard's for each width.
      .RXBUF_ADDR_MODE("FAST"),
      .CLK_COR_MIN_LAT(WIDTH == 20 ? 7 : 8),
      .CLK_COR_MAX_LAT(WIDTH == 20 ? 9 : 10),
      // The characters as they are decoded (p. 192).
      .CBCC_DATA_SOURCE_SEL("DECODED"),
      .TXBUF_RESET_ON_RATE_CHANGE("TRUE"),
      // The clock recovery as in the bit error test, where it has followed a
      // scrambled line on the boards. The guide has another value for 8b/10b
      // (p. 145, table 4-15), which no board has shown.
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

      // The user's clocks: 20 bits with each edge inside, and `WIDTH` at the
      // ports. The receiver's comes out of its analog part (p. 146), and the
      // transmitter's own output is not used.
      .RXOUTCLKSEL(3'b010),
      .RXOUTCLK(recovered),
      .RXOUTCLKFABRIC(),
      .RXOUTCLKPCS(),
      .RXUSRCLK(clk_recovered),
      .RXUSRCLK2(clk_got),
      .TXOUTCLKSEL(3'b000),
      .TXOUTCLK(),
      .TXOUTCLKFABRIC(),
      .TXOUTCLKPCS(),
      .TXUSRCLK(clk_250),
      .TXUSRCLK2(clk_give),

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
      .RXBUFSTATUS(got_buffer),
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
      .RXDATA(got_data),
      .TXDATA(give_data),
      .RX8B10BEN(1'b1),
      .RXCHARISCOMMA(),
      .RXCHARISK(got_k),
      .RXDISPERR(got_disparity),
      .RXNOTINTABLE(got_table),
      .RXBYTEISALIGNED(got_aligned),
      .RXBYTEREALIGN(),
      .RXCOMMADET(got_comma),
      .RXCOMMADETEN(1'b1),
      .RXMCOMMAALIGNEN(search),
      .RXPCOMMAALIGNEN(search),
      .RXSLIDE(1'b0),
      .TX8B10BEN(1'b1),
      .TX8B10BBYPASS(4'b0000),
      .TXCHARDISPMODE(4'b0000),
      .TXCHARDISPVAL(4'b0000),
      .TXCHARISK(give_k),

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
