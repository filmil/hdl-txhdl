// SPDX-License-Identifier: Apache-2.0
// line_clock_gate (issue 2369) with the vendor's model of the BUFGCTRL: each
// pulse of the halved clock is whole, at whatever moment the gate opens and
// closes. `closes_by_enable` below is the same gate with the closing on `CE0`,
// where the guide forbids it. It gets the same inputs and has to break a pulse
// in every sweep, or the sweep would say nothing. The gate is there with its
// buffer's other input at 1 and at 0, and both have to do the same.
//
// The model counts in picoseconds, and a `CE0` does harm in it only within the
// last one before a rising edge. So the moments are one picosecond apart, and
// the time here is in tenths of one, for two reasons:
//
// - At the half picoseconds no change of the gate meets an edge of the
//   recovered clock, and the simulator has no order to choose.
// - `clk_250` can come half a picosecond late, so that the changes of `half`
//   meet those of the gate.
`timescale 100fs / 100fs

// The copy that is wrong.
module closes_by_enable (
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
  reg [1:0] opens = 2'b00;
  always @(posedge clk_250 or posedge closed) begin
    if (closed) opens <= 2'b00;
    else opens <= {opens[0], 1'b1};
  end
  reg half = 1'b0;
  always @(posedge clk_250) half <= !half;
  BUFGCTRL #(.SIM_DEVICE("7SERIES")) buffer (
    .O(clk_half), .I0(clk_recovered), .CE0(half && opens[1]), .S0(1'b1),
    .IGNORE0(1'b0), .I1(1'b0), .CE1(1'b0), .S1(1'b0), .IGNORE1(1'b0)
  );
endmodule

// Counts the pulses of `out` and those that are not whole. A whole one rises
// with an edge of the recovered clock, falls with the next one, and never comes
// right after another. `gaps` counts the pulses that come later than the second
// edge after the one before.
module pulses (
  input clk_recovered,
  input out
);
  integer count = 0, broken = 0, gaps = 0, edges = 0, last = -2;
  time rose = 0, fell = 0;
  always @(posedge clk_recovered) begin
    rose = $time;
    edges = edges + 1;
  end
  always @(negedge clk_recovered) fell = $time;
  always @(out) begin
    // The recovered clock's own edge of this moment comes first.
    #0;
    if (out === 1'b1) begin
      count = count + 1;
      if ($time != rose || edges - last < 2) broken = broken + 1;
      if (edges - last > 2) gaps = gaps + 1;
      last = edges;
    end else if (out === 1'b0) begin
      if ($time != fell || edges != last) broken = broken + 1;
    end else begin
      broken = broken + 1;
    end
  end
endmodule

module line_clock_gate_tb;
  localparam UNIT = 10;            // a picosecond, the model's unit
  localparam PERIOD = 4000 * UNIT; // 250 MHz
  localparam STILL = 6000 * UNIT;  // how long the clock stands still
  localparam RUNS = 0, HIGH = 1, LOW = 2;

  reg clk_board = 0, gate = 0, lock = 0;
  reg clk_recovered = 0, clk_250 = 0;
  integer late = 5;     // how much `clk_250` comes after `clk_recovered`
  integer stops = RUNS; // where the clock stands still next, once
  always begin
    clk_recovered = 1;
    #(PERIOD / 2);
    if (stops == HIGH) begin
      stops = RUNS;
      #(STILL);
    end
    clk_recovered = 0;
    #(PERIOD / 2);
    if (stops == LOW) begin
      stops = RUNS;
      #(STILL);
    end
  end
  always @(clk_recovered) clk_250 <= #(late) clk_recovered;

  wire out, out_low, wrong;
  line_clock_gate dut (
    .clk_board(clk_board), .gate(gate), .lock(lock),
    .clk_recovered(clk_recovered), .clk_250(clk_250), .clk_half(out)
  );
  line_clock_gate #(
    .OTHER(1'b0)
  ) dut_low (
    .clk_board(clk_board), .gate(gate), .lock(lock),
    .clk_recovered(clk_recovered), .clk_250(clk_250), .clk_half(out_low)
  );
  closes_by_enable copy (
    .clk_board(clk_board), .gate(gate), .lock(lock),
    .clk_recovered(clk_recovered), .clk_250(clk_250), .clk_half(wrong)
  );
  pulses seen (.clk_recovered(clk_recovered), .out(out));
  pulses seen_low (.clk_recovered(clk_recovered), .out(out_low));
  pulses seen_wrong (.clk_recovered(clk_recovered), .out(wrong));

  reg ok = 0;
  integer faults = 0;
  task fault(input [8 * 40 - 1:0] what);
    begin
      faults = faults + 1;
      if (faults <= 20) $display("FAULT at %0t: %0s", $time, what);
    end
  endtask

  // How often the select pin fell in the very moment in which the enable
  // changed, and in how many of these trials a pulse was broken.
  time enabled = 0;
  reg meets = 0;
  integer met = 0, met_broken = 0;
  always @(dut.half) enabled = $time;

  // The rising edge of the board's clock comes where a trial wants it.
  task board_edge;
    begin
      clk_board = 1;
      #1;
      clk_board = 0;
    end
  endtask

  // An edge of the recovered clock, one that passes or the other by `level`.
  task align(input level);
    begin
      @(posedge clk_250);
      #1;
      while (dut.half !== level) begin
        @(posedge clk_250);
        #1;
      end
      // The next edge may be too near to `clk_250`, so it is the second.
      @(posedge clk_recovered);
      @(posedge clk_recovered);
    end
  endtask

  // One trial: the gate opens about `moment` after an edge, and later closes
  // exactly as long after another, in a clock that runs or that stops there. It
  // opens a tenth or three of a picosecond later than that, so that it never
  // meets `clk_250` and the number of flip-flops is certain. It closes by the
  // lock or by the board's register. With `flutter` the lock comes back that
  // much later, for none to six edges and `moment`, and is lost for good then.
  integer broken_then, low_then, wrong_then, gaps_then, at_close;
  task trial(input integer moment, input level, input by_board,
             input integer how, input integer flutter);
    begin
      broken_then = seen.broken;
      low_then = seen_low.broken;
      wrong_then = seen_wrong.broken;
      at_close = seen.count;
      align(level);
      #(moment);
      gate = 1;
      if (by_board) begin
        lock = 1;
        #(3);
        board_edge;
      end else begin
        board_edge;
        lock = 1;
      end
      @(posedge clk_250);
      #1;
      if (dut.buffer.S0 !== 1'b0) fault("it opens after one flip-flop");
      repeat (8) @(posedge clk_recovered);
      #(PERIOD / 4);
      if (seen.count - at_close < 3) fault("the gate does not open");
      gaps_then = seen.gaps;
      align(level);
      if (seen.gaps != gaps_then) fault("a pulse is missing");
      stops = how;
      #(moment);
      if (by_board) begin
        gate = 0;
        board_edge;
      end else begin
        lock = 0;
        #1;
      end
      if (dut.buffer.S0 !== 1'b0) fault("the select pin waits for a clock");
      meets = enabled == $time - 1;
      if (flutter != 0) begin
        #(flutter);
        lock = 1;
        repeat (moment / UNIT % 7) @(posedge clk_recovered);
        #(moment);
        lock = 0;
        #1;
      end
      // The pulse of the next edge may still pass.
      @(posedge clk_recovered);
      #(PERIOD / 4);
      at_close = seen.count;
      repeat (3) @(posedge clk_recovered);
      #(PERIOD / 4);
      if (seen.count != at_close) fault("a pulse behind a closed gate");
      if (out !== 1'b0) fault("the output does not rest low");
      if (seen.broken != broken_then) fault("a broken pulse");
      if (seen_low.broken != low_then)
        fault("a broken pulse with the other at 0");
      if (seen_low.count != seen.count || seen_low.gaps != seen.gaps
          || out_low !== out) fault("the other input is not without effect");
      if (meets) begin
        met = met + 1;
        if (seen.broken != broken_then) met_broken = met_broken + 1;
      end
      gate = 0;
      lock = 0;
      board_edge;
    end
  endtask

  // Every moment of a period, on the half picoseconds and on the whole ones,
  // with `half` high and low.
  integer tried, moment, level, place;
  integer sweep_broken, sweep_low, sweep_wrong, wrong_at;
  integer sweeps = 0;
  task sweep(input [8 * 30 - 1:0] name, input by_board, input integer how,
             input flutters);
    integer length;
    begin
      length = how == RUNS ? PERIOD : PERIOD + STILL;
      tried = 0;
      met = 0;
      met_broken = 0;
      sweep_broken = seen.broken;
      sweep_low = seen_low.broken;
      sweep_wrong = seen_wrong.broken;
      wrong_at = 0;
      for (place = 5; place >= 0; place = place - 5) begin
        for (level = 0; level < 2; level = level + 1) begin
          for (moment = place; moment < length; moment = moment + UNIT) begin
            trial(moment, level[0], by_board, how,
                  flutters ? 7 + moment * 37 % (3 * PERIOD) : 0);
            tried = tried + 1;
            if (seen_wrong.broken != wrong_then) wrong_at = wrong_at + 1;
          end
        end
      end
      if (seen_wrong.broken == sweep_wrong) fault("the wrong copy passes");
      if (met == 0) fault("enable and select never meet");
      sweeps = sweeps + 1;
      $display("sweep: %0s, clk_250 %0d.%0d ps late: %0d moments",
               name, late / 10, late % 10, tried);
      $display("  the gate: %0d broken; %0d moments with CE0, %0d broken",
               seen.broken - sweep_broken, met, met_broken);
      $display("  the gate: %0d broken with the other at 0",
               seen_low.broken - sweep_low);
      $display("  the copy: %0d broken, at %0d moments",
               seen_wrong.broken - sweep_wrong, wrong_at);
    end
  endtask

  task set_late(input integer value);
    begin
      repeat (2) @(posedge clk_recovered);
      // Between two edges of either clock, so that none is lost.
      #(PERIOD / 4);
      late = value;
      repeat (4) @(posedge clk_recovered);
    end
  endtask

  // `gate` counts only from the board's next clock.
  task waits_for_board;
    begin
      gate = 1;
      lock = 1;
      repeat (4) @(posedge clk_recovered);
      if (dut.buffer.S0 !== 1'b0) fault("it opens without the board's clock");
      board_edge;
      repeat (4) @(posedge clk_recovered);
      gate = 0;
      #1;
      if (dut.buffer.S0 !== 1'b1) fault("it closes without the board's clock");
      board_edge;
      lock = 0;
      repeat (4) @(posedge clk_recovered);
    end
  endtask

  initial begin
    // The model waits for the end of the configuration.
    wait (glbl.GSR === 1'b1);
    wait (glbl.GSR === 1'b0);
    repeat (8) @(posedge clk_recovered);
    if (seen.count != 0) fault("a pulse before the gate opens");
    waits_for_board;
    sweep("by the lock", 0, RUNS, 0);
    sweep("by the board", 1, RUNS, 0);
    sweep("the clock stops high", 1, HIGH, 0);
    sweep("the clock stops low", 1, LOW, 0);
    sweep("a lock that flutters", 0, RUNS, 1);
    // `half` changes elsewhere in the period: just before the falling edge,
    // just after it, and as late as the model takes it.
    set_late(19985);
    sweep("by the lock", 0, RUNS, 0);
    set_late(20005);
    sweep("by the lock", 0, RUNS, 0);
    set_late(39975);
    sweep("by the lock", 0, RUNS, 0);
    sweep("the clock stops low", 1, LOW, 0);
    if (sweeps != 9) fault("a sweep is missing");
    $display("line_clock_gate: %0d faults", faults);
    ok = faults == 0;
    $finish;
  end
endmodule
