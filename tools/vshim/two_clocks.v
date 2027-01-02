// SPDX-License-Identifier: Apache-2.0
// For model_test.rs: two counters, each on a clock of its own, and pins of 5,
// 32, 40, 64 and 70 bits that come back as they went in.
module two_clocks (
  input clk_a,
  input clk_b,  // the other input, of a clock
  input rst,
  input [4:0] few,
  input [31:0] word,
  input [39:0] more,
  input [63:0] full,
  input [69:0] wide,
  output [31:0] count_a,
  output [31:0] count_b,
  output any,
  output [4:0] few_out,
  output [31:0] word_out,
  output [39:0] more_out,
  output [63:0] full_out,
  output [69:0] wide_out
);
  reg [31:0] a = 0, b = 0;
  wire [31:0] next_a, next_b;
  add_one one (.a(a), .y(next_a));
  add_one two (.a(b), .y(next_b));
  always @(posedge clk_a) a <= rst ? 32'd0 : next_a;
  always @(posedge clk_b) b <= rst ? 32'd0 : next_b;
  assign count_a = a;
  assign count_b = b;
  assign any = |{few, word, more, full, wide};
  assign few_out = few;
  assign word_out = word;
  assign more_out = more;
  assign full_out = full;
  assign wide_out = wide;
endmodule
