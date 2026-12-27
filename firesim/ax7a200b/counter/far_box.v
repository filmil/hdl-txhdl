// SPDX-License-Identifier: Apache-2.0
// The far one of the two units with a loop (issue 2245), which FireAxe cuts
// out. No logic, as in gcd_box.v.
module far_box(
  input clock,
  input reset,
  input ask_valid,
  input [15:0] ask,
  output ask_ready,
  output answer_valid,
  output [15:0] answer,
  input answer_ready
);
  far unit_far (
    .clk(clock),
    .rst(reset),
    .ask_valid(ask_valid),
    .ask(ask),
    .answer_ready(answer_ready),
    .ask_ready(ask_ready),
    .answer_valid(answer_valid),
    .answer(answer)
  );
endmodule
