# SPDX-License-Identifier: Apache-2.0
# The run, and the verdict read from the testbench's `ok`, which is set
# only at its end and only if it saw no fault.
run -all
set ok [get_value /line_clock_gate_tb/ok]
puts "verdict: $ok"
if {$ok != 1} { exit 1 }
exit 0
