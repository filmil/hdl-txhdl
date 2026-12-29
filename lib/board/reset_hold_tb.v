// SPDX-License-Identifier: Apache-2.0
// reset_hold (issue 2281): high from the start, for the whole of an ask and
// CYCLES cycles in all for an ask of one, begun again by an ask in the middle;
// and an ask of one cycle is seen through two flip-flops of the slowest clock
// that a board top crosses to.
`timescale 1ps / 1ps
module reset_hold_tb;
  reg clk = 0, pix = 0;
  always #5000 clk = ~clk;    // 100 MHz, as the core's clock
  always #19841 pix = ~pix;   // 25.2 MHz, as the pixel clock
  reg ask = 0;
  wire rst;
  reset_hold dut (.clk(clk), .ask(ask), .rst(rst));
  reg [1:0] seen = 0;
  integer pix_high = 0, pix_before;
  always @(posedge pix) begin
    seen <= {seen[0], rst};
    if (seen[1]) pix_high <= pix_high + 1;
  end

  // `n` cycles of the ask, then the cycles that `rst` stays high in all.
  integer high;
  task pulse(input integer n, input integer want);
    begin
      @(negedge clk);
      if (rst) $fatal(1, "in reset before the ask");
      ask = 1;
      high = 0;
      repeat (n) begin
        @(negedge clk);
        if (!rst) $fatal(1, "not in reset during the ask");
        high = high + 1;
      end
      ask = 0;
      @(negedge clk);
      while (rst) begin
        high = high + 1;
        @(negedge clk);
      end
      if (high != want) $fatal(1, "an ask of %0d: %0d cycles", n, high);
    end
  endtask

  integer i;
  initial begin
    // From the start, with nobody asking.
    high = 0;
    @(negedge clk);
    while (rst) begin
      high = high + 1;
      @(negedge clk);
    end
    if (high != 15) $fatal(1, "%0d cycles from the start", high);
    pulse(1, 16);
    pulse(2, 17);
    pulse(100, 115);
    // An ask while the last is held begins the count again.
    @(negedge clk) ask = 1;
    @(negedge clk) ask = 0;
    repeat (10) @(negedge clk);
    ask = 1;
    @(negedge clk) ask = 0;
    repeat (16) begin
      if (!rst) $fatal(1, "let go early after a second ask");
      @(negedge clk);
    end
    if (rst) $fatal(1, "held too long after a second ask");
    // An ask of one cycle at each place against the slower clock.
    for (i = 0; i < 50; i = i + 1) begin
      repeat (20 + i) @(negedge clk);
      pix_before = pix_high;
      pulse(1, 16);
      repeat (20) @(negedge clk);
      if (pix_high - pix_before < 3)
        $fatal(1, "%0d cycles of the slower clock", pix_high - pix_before);
    end
    $display("reset_hold: ok");
    $finish;
  end
endmodule
