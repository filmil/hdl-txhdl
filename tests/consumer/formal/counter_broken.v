// SPDX-License-Identifier: Apache-2.0
//
// A broken decimal counter, for a failing proof from a workspace that
// depends on TxHDL (issue 2087): it wraps at 10, one too late, and
// states that it never leaves 0 to 9.
module counter_broken (
    input  wire       clk,
    input  wire       rst,
    output reg  [3:0] q
);
  initial q = 4'd0;
  always @(posedge clk) begin
    if (rst || q == 4'd10) q <= 4'd0;
    else q <= q + 4'd1;
`ifdef FORMAL
    assert (q <= 4'd9);
`endif
  end
endmodule
