// SPDX-License-Identifier: Apache-2.0
// The bit error test's top with the vendor's model of the transceivers.
//
// One top stands for both boards: what the first cage sends goes into the
// second cage, and the other way round, as two cables between two boards
// would have it. The testbench reads and writes the registers through the
// scan chain only, as a host does.
//
// The cases, chosen by +CASE=:
//
//   cable     Straight cables. No word is wrong. Then each lane in turn
//             sends one wrong word, and the other lane alone counts it.
//             Then the cables are cut, and every word counts as wrong.
//   near      The cables are cut, and each transceiver listens to its own
//             transmitter. The settings are written while the receivers
//             run, so they start anew on the way that the board has. Here
//             the reference begins late, after the clock generator has been
//             given its first reset.
//   swapped   The two wires of the pair into the second cage are exchanged:
//             lane 1 counts wrong words, lane 0 none.
//   inverted  The same, with lane 1 told to invert what it receives: no
//             word is wrong again.
//
// What this can't tell is all that is analog: the loss of a real cable, the
// eye, the equalizer and the swing, jitter, and how long a real PLL and a
// real receiver take to lock. It can't tell whether the pins are right
// either. And two things take longer than a simulation can: `good`, which
// wants 134 ms of clean blocks, and the new start that a lane makes by
// itself after a second. The tests of the units have those.

`timescale 1ns / 1ps

module bit_errors_tb;
  localparam [63:0] IDENTITY = 64'h5346_5031_0000_0001;
  // Blocks to wait for before a count of none says something.
  localparam ENOUGH = 40;
  // How long a receiver may take to run, in ns.
  localparam PATIENCE = 3_000_000;

  // Set at the end of a case that went well, and told to the script in a
  // file: the simulator shows its Tcl no signal without `--debug`, which
  // makes it slower.
  reg ok = 1'b0;
  integer told;
  integer faults = 0;
  reg [8*16-1:0] name;

  // The transceivers' reference, 125 MHz, and the board's 200 MHz.
  reg refclk = 1'b0;
  reg begun = 1'b0;
  always #4 refclk = begun & ~refclk;
  reg sys_clk = 1'b0;
  always #2.5 sys_clk = ~sys_clk;

  // The cables.
  reg cut = 1'b0;
  reg swapped = 1'b0;
  wire tx1_p, tx1_n, tx2_p, tx2_n;
  wire rx1_p = cut ? 1'b0 : tx2_p;
  wire rx1_n = cut ? 1'b1 : tx2_n;
  wire rx2_p = cut ? 1'b0 : swapped ? tx1_n : tx1_p;
  wire rx2_n = cut ? 1'b1 : swapped ? tx1_p : tx1_n;
  wire dis1, dis2, led1, led2, led3, led4;

  sfp_bit_errors_top dut (
      .refclk_p(refclk),
      .refclk_n(~refclk),
      .sys_clk_p(sys_clk),
      .sys_clk_n(~sys_clk),
      .sfp1_rx_p(rx1_p),
      .sfp1_rx_n(rx1_n),
      .sfp1_tx_p(tx1_p),
      .sfp1_tx_n(tx1_n),
      .sfp1_tx_dis(dis1),
      .sfp1_loss(cut),
      .sfp2_rx_p(rx2_p),
      .sfp2_rx_n(rx2_n),
      .sfp2_tx_p(tx2_p),
      .sfp2_tx_n(tx2_n),
      .sfp2_tx_dis(dis2),
      .sfp2_loss(cut),
      .led1(led1),
      .led2(led2),
      .led3(led3),
      .led4(led4)
  );

  // The scan chain. In a simulation `bscan_user4` holds its outputs low, so
  // they are driven here, at 30 MHz. The inputs change at the falling edge.
  reg tck = 1'b0;
  reg sel = 1'b0;
  reg shift = 1'b0;
  reg capture = 1'b0;
  reg update = 1'b0;
  reg tdi = 1'b0;
  always #16.667 tck = ~tck;
  initial begin
    force dut.tck = tck;
    force dut.sel = sel;
    force dut.shift = shift;
    force dut.capture = capture;
    force dut.update = update;
    force dut.tdi = tdi;
  end

  // The recovered clocks' edges, to say whether one stood.
  integer edges_0 = 0;
  integer edges_1 = 0;
  always @(posedge dut.lane0.clk_recovered) edges_0 = edges_0 + 1;
  always @(posedge dut.lane1.clk_recovered) edges_1 = edges_1 + 1;

  // The clock generator's resets.
  integer resets = 0;
  always @(posedge dut.mmcm.RST) resets = resets + 1;

  // One scan: the word goes in and the last request's answer comes out, the
  // lowest bit first.
  reg [63:0] answer;
  task scan(input [63:0] request);
    integer i;
    begin
      @(negedge tck);
      sel = 1'b1;
      capture = 1'b1;
      @(negedge tck);
      capture = 1'b0;
      shift = 1'b1;
      for (i = 0; i < 64; i = i + 1) begin
        answer[i] = dut.tdo;
        tdi = request[i];
        @(negedge tck);
      end
      shift = 1'b0;
      update = 1'b1;
      @(negedge tck);
      update = 1'b0;
      sel = 1'b0;
      @(negedge tck);
    end
  endtask

  task fetch(input [3:0] address);
    begin
      scan({28'd0, address, 32'd0});
      scan(64'd0);
    end
  endtask

  task store(input [3:0] address, input [31:0] value);
    begin
      scan({27'd0, 1'b1, address, value});
      scan(64'd0);
    end
  endtask

  // Both lanes' readings, in the order that the registers want.
  reg [15:0] state_0, state_1;
  reg [47:0] blocks_0, blocks_1;
  reg [47:0] wrongs_0, wrongs_1;
  task look;
    begin
      fetch(4'd6);
      state_0 = answer[15:0];
      fetch(4'd4);
      blocks_0 = answer[47:0];
      fetch(4'd5);
      wrongs_0 = answer[47:0];
      fetch(4'd10);
      state_1 = answer[15:0];
      fetch(4'd8);
      blocks_1 = answer[47:0];
      fetch(4'd9);
      wrongs_1 = answer[47:0];
    end
  endtask

  task report(input [8*32-1:0] what);
    begin
      $display("%0d ns %0s: lane 0 state %h, %0d blocks, %0d wrong", $time,
               what, state_0, blocks_0, wrongs_0);
      $display("%0d ns %0s: lane 1 state %h, %0d blocks, %0d wrong", $time,
               what, state_1, blocks_1, wrongs_1);
    end
  endtask

  task check(input holds, input [8*64-1:0] what);
    begin
      if (holds !== 1'b1) begin
        faults = faults + 1;
        $display("%0d ns FAULT: %0s", $time, what);
      end
    end
  endtask

  task finish;
    begin
      ok = faults == 0;
      $display("%0d ns %0s: %0d faults", $time, name, faults);
      told = $fopen("verdict.txt", "w");
      $fdisplay(told, "%0d", ok);
      $fclose(told);
      $finish;
      // `$finish` lets the rest of this instant run, and no more.
      #1;
    end
  endtask

  // Waits until both ends of both lanes run, then begins the counts. That
  // is before the 256 blocks that a receiver may settle in are over, so no
  // block that counts is thrown away.
  time since;
  task begin_counts;
    begin
      since = $time;
      look;
      while ((state_0[1:0] & state_1[1:0]) !== 2'b11
             && $time - since < PATIENCE)
        look;
      report("runs");
      check((state_0[1:0] & state_1[1:0]) === 2'b11, "a lane doesn't run");
      store(4'd3, 32'h300);
      fetch(4'd1);
      check(answer[33] === 1'b1, "the mark of the clear");
    end
  endtask

  // Waits until both lanes have counted `more` blocks beyond the last look.
  reg [47:0] from_0, from_1;
  task wait_blocks(input integer more);
    begin
      from_0 = blocks_0;
      from_1 = blocks_1;
      since = $time;
      look;
      while (!(blocks_0 >= from_0 + more && blocks_1 >= from_1 + more)
             && $time - since < PATIENCE)
        look;
      check(blocks_0 >= from_0 + more && blocks_1 >= from_1 + more,
            "the blocks don't go on");
    end
  endtask

  task clean_lanes(input zero, input one);
    begin
      if (zero) begin
        check(wrongs_0 == 0 && !state_0[3], "wrong words, lane 0");
        check(!state_0[5], "lane 0 stands still");
      end
      if (one) begin
        check(wrongs_1 == 0 && !state_1[3], "wrong words, lane 1");
        check(!state_1[5], "lane 1 stands still");
      end
    end
  endtask

  // The first counts after a start. They are none at the clear, so a wait
  // from zero.
  task first_counts;
    begin
      begin_counts;
      blocks_0 = 0;
      blocks_1 = 0;
      wait_blocks(ENOUGH);
      report("counts");
    end
  endtask

  reg [47:0] old_blocks_0, old_blocks_1, old_wrongs_0, old_wrongs_1;
  integer old_edges_0, old_edges_1;
  task keep;
    begin
      old_blocks_0 = blocks_0;
      old_blocks_1 = blocks_1;
      old_wrongs_0 = wrongs_0;
      old_wrongs_1 = wrongs_1;
      old_edges_0 = edges_0;
      old_edges_1 = edges_1;
    end
  endtask

  // Whether each block since `keep` was wrong in all of its 64 words. The
  // wrong words are read two scans after the blocks, some 17 blocks later.
  // That is so now and at `keep`, so the two differences are of spans of one
  // length, and a block or two may end in one of them only.
  function all_wrong(input [47:0] blocks, input [47:0] wrongs);
    all_wrong = wrongs + 128 >= 64 * blocks;
  endfunction

  task cable_case;
    begin
      first_counts;
      clean_lanes(1'b1, 1'b1);
      check(led3, "LED 3 is on without an error");
      check(!led4, "LED 4 is off with the PLL up");

      // Lane 0 sends a wrong word, which lane 1 receives.
      store(4'd3, 32'h1);
      wait_blocks(8);
      report("lane 0 spoils");
      clean_lanes(1'b1, 1'b0);
      check(wrongs_1 >= 1 && wrongs_1 <= 64, "lane 1 has to count it");
      check(state_1[3], "lane 1 has to have seen it");
      check(!led3, "LED 3 is off after an error");
      store(4'd3, 32'h300);

      store(4'd3, 32'h2);
      blocks_0 = 0;
      blocks_1 = 0;
      wait_blocks(8);
      report("lane 1 spoils");
      clean_lanes(1'b0, 1'b1);
      check(wrongs_0 >= 1 && wrongs_0 <= 64, "lane 0 has to count it");
      check(state_0[3], "lane 0 has to have seen it");

      cut = 1'b1;
      #5000;
      look;
      report("cut");
      keep;
      #20000;
      look;
      report("still cut");
      $display("edges of the recovered clocks: %0d and %0d",
               edges_0 - old_edges_0, edges_1 - old_edges_1);
      check(all_wrong(blocks_0 - old_blocks_0, wrongs_0 - old_wrongs_0),
            "a cut line reads as good, lane 0");
      check(all_wrong(blocks_1 - old_blocks_1, wrongs_1 - old_wrongs_1),
            "a cut line reads as good, lane 1");
      check(state_0[7] && state_1[7], "the cages' signals");
      check(!state_0[2] && !state_1[2], "a cut line is good");
      check(blocks_0 == old_blocks_0 || state_0[5], "not still, lane 0");
      check(blocks_1 == old_blocks_1 || state_1[5], "not still, lane 1");
    end
  endtask

  // New settings, which start both receivers anew.
  task settle(input [31:0] settings);
    begin
      store(4'd2, settings);
      fetch(4'd1);
      check(answer[31:0] == settings, "the settings");
      check(answer[32], "the PLL");
      // Away with what the receivers counted before they started anew.
      store(4'd3, 32'h300);
    end
  endtask

  initial begin
    if (!$value$plusargs("CASE=%s", name)) name = "none";
    $display("case %0s", name);
    swapped = name == "swapped" || name == "inverted";
    if (name == "near") begin
      #340_000;
      check(resets == 1, "the clock generator has to have been reset");
    end
    begun = 1'b1;
    // The registers answer once the clocks have come up.
    since = $time;
    fetch(4'd0);
    while (answer !== IDENTITY && $time - since < PATIENCE) fetch(4'd0);
    check(answer === IDENTITY, "the identity");
    fetch(4'd1);
    check(answer[33] === 1'b0, "no mark before the first clear");
    case (name)
      "cable": cable_case;
      "near": begin
        begin_counts;
        cut = 1'b1;
        settle(32'h0224_0224);
        first_counts;
        clean_lanes(1'b1, 1'b1);
      end
      "swapped": begin
        first_counts;
        clean_lanes(1'b1, 1'b0);
        check(wrongs_1 >= 32 * blocks_1, "lane 1 has to count them");
        check(state_1[3], "lane 1 has to have seen them");
      end
      "inverted": begin
        begin_counts;
        settle(32'h0214_0204);
        first_counts;
        clean_lanes(1'b1, 1'b1);
      end
      default: check(1'b0, "no such case");
    endcase
    check(!dis1 && !dis2, "a transmitter is off");
    // In `near` the lock may need one more after the reference has begun.
    $display("resets of the clock generator: %0d", resets);
    check(resets <= (name == "near" ? 2 : 0), "a reset without need");
    finish;
  end

  // The model is slow, and a receiver waits 460 us for its clock: the time
  // now and then, for whoever reads the log of a case that runs.
  always #5_000 begin
    $display("%0d us", $time / 1000);
    $fflush;
  end

  // Nothing here takes this long.
  initial begin
    #12_000_000;
    check(1'b0, "it takes too long");
    finish;
  end
endmodule
