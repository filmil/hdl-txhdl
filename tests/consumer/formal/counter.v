// SPDX-License-Identifier: Apache-2.0
//
// A decimal counter, for a proof from a workspace that depends on TxHDL
// (issue 2087): it counts 0 to 9 and wraps, and states that it never
// leaves that range.
module counter (
    input  wire       clk,
    input  wire       rst,
    output reg  [3:0] q
);
  initial q = 4'd0;
  always @(posedge clk) begin
    if (rst || q == 4'd9) q <= 4'd0;
    else q <= q + 4'd1;
`ifdef FORMAL
    assert (q <= 4'd9);
`endif
  end
endmodule
