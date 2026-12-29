// SPDX-License-Identifier: Apache-2.0
//
// The four LEDs of the Alinx AX7A200B as four serial lines a phone can
// film (issue 2247): `ledcam_board`, which `#[lower]` writes for
// `LedBoard`, and around it what a board needs and a lowered unit
// cannot say.
//
// The clock: the board's 200 MHz differential input into an MMCM,
// times five for a 1000 MHz oscillator, divided by twenty for 50 MHz,
// as eth/board/eth_echo.v takes its 125 MHz from the same input. At
// 50 MHz a symbol of 3 333 333 cycles is a fifteenth of a second, to
// one part in ten million, the symbol the reader takes by default.
//
// The reset: none from a button. The registers below start at zero,
// and the reset is high while the top bit of `hold` is low: from
// configuration until the MMCM has locked and then for sixteen cycles
// more. So the design starts by itself, and the calibration comes at
// once.
//
// The LEDs are lit when driven low, which the unit's polarity already
// says, so its four pins go to the LEDs as they are. Nothing else is
// driven: the design has no other output.
`timescale 1ps / 1ps
module ledcam_top (
  input sys_clk_p,
  input sys_clk_n,
  output led1,
  output led2,
  output led3,
  output led4
);
  wire clk200, fb, fb_buf, locked, mmcm50, clk;
  IBUFDS clkin (.I(sys_clk_p), .IB(sys_clk_n), .O(clk200));
  MMCME2_BASE #(
    .CLKIN1_PERIOD(5.0),
    .DIVCLK_DIVIDE(1),
    .CLKFBOUT_MULT_F(5.0),
    .CLKOUT0_DIVIDE_F(20.0)
  ) mmcm (
    .CLKIN1(clk200),
    .CLKFBIN(fb_buf),
    .CLKFBOUT(fb),
    .CLKOUT0(mmcm50),
    .CLKOUT1(),
    .CLKOUT0B(), .CLKOUT1B(), .CLKOUT2(), .CLKOUT2B(), .CLKOUT3(),
    .CLKOUT3B(), .CLKOUT4(), .CLKOUT5(), .CLKOUT6(), .CLKFBOUTB(),
    .LOCKED(locked),
    .PWRDWN(1'b0),
    .RST(1'b0)
  );
  BUFG fb_bufg (.I(fb), .O(fb_buf));
  BUFG clk_bufg (.I(mmcm50), .O(clk));

  // `hold` counts sixteen cycles of a lock; until then, the reset.
  (* ASYNC_REG = "TRUE" *) reg [1:0] lock_sync = 2'b00;
  reg [4:0] hold = 5'd0;
  always @(posedge clk) begin
    lock_sync <= {lock_sync[0], locked};
    if (!lock_sync[1])
      hold <= 5'd0;
    else if (!hold[4])
      hold <= hold + 5'd1;
  end
  wire rst = !hold[4];

  // LED 0 is led1, and so on: the order of the pins on the board.
  wire [3:0] pins;
  ledcam_board u (
    .clk(clk),
    .rst(rst),
    .own(4'b0000),
    .take(4'b1111),
    .pins(pins)
  );
  assign led1 = pins[0];
  assign led2 = pins[1];
  assign led3 = pins[2];
  assign led4 = pins[3];
endmodule
