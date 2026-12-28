// SPDX-License-Identifier: Apache-2.0
// rocket_resets.v with a model of the MIG: at power-on, after a reset
// frame, after three of them close together and three further apart, and
// when the MMCM loses its lock.
//
// The model does what the MIG does with its reset: `ui_rst` rises at once,
// `ui_clk` stops, and `calib` keeps the value it had, since nothing
// clocks it. The clock comes back later, `ui_rst` falls some cycles after
// that, and `calib` rises much later.
`timescale 1ps / 1ps
module rocket_resets_tb;
  reg clk200 = 0, clk50 = 0, ui_clk = 0;
  reg locked = 0, link_reset = 0;
  reg ui_rst = 1, calib = 0;
  wire mig_sys_rst, sim_rst;
  rocket_resets dut (
    .clk200(clk200), .clk50(clk50), .locked(locked),
    .link_reset(link_reset),
    .ui_clk(ui_clk), .ui_rst(ui_rst), .calib(calib),
    .mig_sys_rst(mig_sys_rst), .sim_rst(sim_rst)
  );

  always #2500 clk200 = ~clk200;
  // The simulator's clock stops with the lock.
  always #10000 if (locked) clk50 = ~clk50;

  // The MIG. `since` counts clk200 cycles since its reset fell.
  integer since = 0;
  wire ui_on = !mig_sys_rst && since > 40;
  always @(posedge clk200)
    if (mig_sys_rst) since <= 0;
    else since <= since + 1;
  always #4999 if (ui_on) ui_clk = ~ui_clk;
  reg [7:0] up = 0;
  always @(posedge ui_clk or posedge mig_sys_rst)
    if (mig_sys_rst) begin
      up <= 0;
      ui_rst <= 1;
    end else begin
      if (up != 8'hff) up <= up + 1;
      ui_rst <= up < 12;
    end
  // Its calibration is cleared by its clock alone.
  always @(posedge ui_clk) calib <= !ui_rst && up > 200;

  // The memory's reset lasts, and does not fall for a moment within it.
  integer high = 0, pulses = 0;
  always @(posedge clk200)
    if (mig_sys_rst) high <= high + 1;
    else begin
      if (high != 0) begin
        pulses <= pulses + 1;
        if (high < 250) $fatal(1, "a memory reset of %0d cycles", high);
      end
      high <= 0;
    end

  // The simulator runs only with the memory calibrated and the lock held.
  // Its reset may come two of its cycles after the memory's, as it
  // crosses.
  integer lost = 0;
  always @(posedge clk50) begin
    if (ui_rst || !calib) lost <= lost + 1;
    else lost <= 0;
    if (lost > 3 && !sim_rst) $fatal(1, "running without its memory");
  end

  // Set while the memory is started again and again: the simulator must not
  // run for a moment in between.
  reg starting = 0;
  always @(posedge clk50)
    if (starting && !sim_rst) $fatal(1, "running between two frames");

  // Wait for the simulator to run, and say how many resets the memory saw.
  task runs(input integer want);
    integer n;
    begin
      n = 0;
      while (sim_rst) begin
        @(posedge clk50);
        n = n + 1;
        if (n > 2000) $fatal(1, "the simulator stays in reset");
      end
      if (!calib || ui_rst) $fatal(1, "released before the memory is ready");
      if (pulses != want)
        $fatal(1, "%0d resets of the memory, expected %0d", pulses, want);
      repeat (50) begin
        @(posedge clk50);
        #1 if (sim_rst) $fatal(1, "a second reset of the simulator");
      end
    end
  endtask

  task frame;
    begin
      @(posedge clk50);
      #1 link_reset = 1;
      @(posedge clk50);
      #1 link_reset = 0;
    end
  endtask

  // The memory's reset, a few cycles after a frame.
  task again;
    integer n;
    begin
      n = 0;
      while (!mig_sys_rst) begin
        @(posedge clk200);
        n = n + 1;
        if (n > 40) $fatal(1, "a frame did not reset the memory");
      end
    end
  endtask

  // The simulator is in reset while the memory's clock stands still, with
  // `calib` as it was.
  task held;
    integer n;
    begin
      n = 0;
      while (!sim_rst) begin
        @(posedge clk50);
        n = n + 1;
        if (n > 40) $fatal(1, "no reset of the simulator");
      end
      if (ui_on) $fatal(1, "the model's clock did not stop");
      if (!calib) $fatal(1, "the model cleared its calibration too early");
    end
  endtask

  integer edges;
  initial begin
    #1 if (!mig_sys_rst || !sim_rst) $fatal(1, "not in reset at power-on");
    #100000 locked = 1;
    runs(1);
    $display("power-on: released after the calibration");

    frame;
    held;
    runs(2);
    $display("a reset frame: held with the memory's clock stopped");

    // The driver sends the frame three times. Here all three come within one
    // reset of the memory: `held`, and 0.4 us between them.
    frame;
    held;
    repeat (20) @(posedge clk50);
    frame;
    repeat (20) @(posedge clk50);
    frame;
    runs(3);
    $display("three reset frames: one reset of the memory");

    // And 3 us apart, with `held` once more, each while the memory is on its
    // way up from the last.
    frame;
    held;
    starting = 1;
    repeat (2) begin
      repeat (150) @(posedge clk50);
      if (mig_sys_rst || !ui_on || calib)
        $fatal(1, "the memory was not on its way up");
      frame;
      again;
    end
    @(posedge clk50);
    #1 starting = 0;
    runs(6);
    $display("three further apart: three resets, and one start");

    // The lock is lost, and the simulator's clock with it.
    @(negedge clk50);
    #1 locked = 0;
    #1 if (!sim_rst) $fatal(1, "no reset without the lock");
    #200000 locked = 1;
    edges = 0;
    while (sim_rst) begin
      @(posedge clk50);
      #1 edges = edges + 1;
      if (edges > 10) $fatal(1, "the simulator stays in reset");
    end
    if (edges != 2) $fatal(1, "released after %0d edges, not 2", edges);
    if (pulses != 6) $fatal(1, "the lock reset the memory");
    $display("the lock lost: reset at once, released by its own clock");
    $display("PASS");
    $finish;
  end
endmodule
