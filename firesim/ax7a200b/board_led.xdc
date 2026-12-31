# SPDX-License-Identifier: Apache-2.0
# LED 4 and the status line behind it (issue 2258), for both FireSim tops.
set_property -dict { PACKAGE_PIN K13 IOSTANDARD LVCMOS33 } [get_ports { led4 }]

# What the line tells comes from every clock of the design, each signal into
# two flip-flops on the board's own. The first of them is timed from nothing.
set_false_path \
  -to [get_cells -hierarchical -filter {NAME =~ leds/*sig_a_reg*}]
# The receiver's counts leave registers on the PHY's clock, in Gray code. One
# bit changes at a time, but for the receiver's reset, where many do. The unit
# takes a count only from two samples that are equal, so a mixture must not show
# in two of them: the bits have to arrive within less than the 5 ns between two
# samples. A maximum delay would not hold them to it: //eth's eth_pins.xdc has
# the two clocks as asynchronous groups, and those go before it. A bus skew is
# between the bits and no exception of a path, so they leave it in force.
set_bus_skew \
  -from [get_cells -hierarchical -filter {NAME =~ mac_rx/counts_reg*}] \
  -to [get_cells -hierarchical -filter {NAME =~ leds/*counts_a_reg*}] 4.0
