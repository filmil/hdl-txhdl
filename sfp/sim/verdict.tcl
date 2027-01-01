# SPDX-License-Identifier: Apache-2.0
# The run, and the verdict read from the file that the testbench writes at
# the end of a case: 1 if every reading was as it should be. A run that ends
# before that, by the vendor's model or by an error, leaves no file.
file delete verdict.txt
run -all
set ok 0
if {[file exists verdict.txt]} {
  set told [open verdict.txt]
  set ok [string trim [read $told]]
  close $told
}
puts "verdict: $ok"
if {$ok ne "1"} { exit 1 }
exit 0
