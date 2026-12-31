# SPDX-License-Identifier: Apache-2.0
# The run, and the verdict read from the testbench's `ok`, which is set
# only at the end of a case in which every reading was as it should be.
run -all
set ok [get_value /bit_errors_tb/ok]
puts "verdict: $ok"
if {$ok != 1} { exit 1 }
exit 0
