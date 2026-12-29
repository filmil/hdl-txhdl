// SPDX-License-Identifier: Apache-2.0
// The lowered ChanCdc's resets (issue 2290), with a clock that can stand
// still, as a debug cable's does: words go over and are taken, the design is
// reset with either clock stopped or with none, and nothing of before the
// reset comes out after it, while what is sent after it comes once and in
// order. The netlist is ex_cdc's.
`timescale 1ps / 1ps
module cdc_reset_tb;
  reg clk_w = 0, clk_r = 0;
  reg run_w = 1, run_r = 1;
  always #2000 if (run_w) clk_w = ~clk_w;
  always #3100 if (run_r) clk_r = ~clk_r;
  reg rst = 1;
  reg [7:0] wdata = 0;
  reg wvalid = 0;
  wire wready, rvalid;
  wire [7:0] rdata;
  reg rready = 0;
  cdc dut (
    .clk_w(clk_w), .clk_r(clk_r), .rst(rst),
    .inp_data(wdata), .inp_valid(wvalid), .inp_ready(wready),
    .out_data(rdata), .out_valid(rvalid), .out_ready(rready)
  );

  // One word in, once there is room. The unit is ready only for a word that
  // is offered.
  task push(input [7:0] w);
    begin
      @(negedge clk_w);
      wdata = w;
      wvalid = 1;
      #1;
      while (!wready) begin
        @(negedge clk_w);
        #1;
      end
      @(posedge clk_w);
      #1 wvalid = 0;
    end
  endtask

  // One word out, which must be `w`. It is valid only while it is asked for.
  task pop(input [7:0] w);
    begin
      @(negedge clk_r);
      rready = 1;
      #1;
      while (!rvalid) begin
        @(negedge clk_r);
        #1;
      end
      if (rdata !== w) begin
        $display("read %0d, wanted %0d", rdata, w);
        $fatal(1, "a word that is not the next one");
      end
      @(posedge clk_r);
      #1 rready = 0;
    end
  endtask

  // `stop` 1 stops the reading clock through the reset, 2 the writing one.
  integer stop, words, i;
  initial begin
    repeat (4) @(negedge clk_w);
    rst = 0;
    for (stop = 0; stop < 3; stop = stop + 1) begin
      for (words = 0; words < 10; words = words + 1) begin
        for (i = 1; i <= words; i = i + 1) begin
          push(i[7:0]);
          pop(i[7:0]);
        end
        @(negedge clk_w);
        @(negedge clk_r);
        if (stop == 1) run_r = 0;
        if (stop == 2) run_w = 0;
        #100 rst = 1;
        #30000 rst = 0;
        // Still stopped, while the other side runs and could take words.
        rready = 1;
        for (i = 0; i < 40; i = i + 1) begin
          #1000 if (rvalid) $fatal(1, "an old word with a clock stopped");
        end
        run_w = 1;
        run_r = 1;
        for (i = 0; i < 400; i = i + 1) begin
          #1000 if (rvalid) $fatal(1, "an old word after a reset");
        end
        rready = 0;
        for (i = 0; i < 6; i = i + 1) begin
          push(8'd100 + i[7:0]);
          pop(8'd100 + i[7:0]);
        end
        // More than one word at a time as well.
        push(8'd201);
        push(8'd202);
        push(8'd203);
        pop(8'd201);
        pop(8'd202);
        pop(8'd203);
      end
    end
    $display("cdc_reset: ok");
    $finish;
  end

  initial begin
    #400000000 $fatal(1, "it stands still");
  end
endmodule
