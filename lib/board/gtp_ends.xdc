# SPDX-License-Identifier: Apache-2.0
# The constraints' frame of a design with `gtp_ends` on the Alinx AX7A200B
# (issue 2333), whose instance of it is `ends` and whose ports have the names
# below. What the design itself has beside it, its other clocks and the cages'
# slow pins, is its own.
#
# The pins are those of the base board's manual, rev B, p. 33, and the
# reference clock's of the core board's, p. 39. They take no I/O standard.
set_property PACKAGE_PIN F6 [get_ports {refclk_p}]
set_property PACKAGE_PIN E6 [get_ports {refclk_n}]

# Lane 0 is the cage SFP1, and lane 1 the cage SFP2.
set_property PACKAGE_PIN B8 [get_ports {sfp1_rx_p}]
set_property PACKAGE_PIN A8 [get_ports {sfp1_rx_n}]
set_property PACKAGE_PIN B4 [get_ports {sfp1_tx_p}]
set_property PACKAGE_PIN A4 [get_ports {sfp1_tx_n}]
set_property PACKAGE_PIN D11 [get_ports {sfp2_rx_p}]
set_property PACKAGE_PIN C11 [get_ports {sfp2_rx_n}]
set_property PACKAGE_PIN D5 [get_ports {sfp2_tx_p}]
set_property PACKAGE_PIN C5 [get_ports {sfp2_tx_n}]

# The reference. Vivado works out the generator's three clocks from it, 50, 125
# and 250 MHz, and times the paths between them as any other.
create_clock -name sfp_refclk -period 8.000 [get_ports {refclk_p}]

# Each receiver's recovered clock, 20 bits at 5 Gb/s, and the line's clock, each
# second pulse of it: it rises at the first edge, falls at the second, and rises
# again at the fifth.
create_clock -name recovered_0 -period 4.000 [get_pins ends/pair/lane0/gtp/RXOUTCLK]
create_clock -name recovered_1 -period 4.000 [get_pins ends/pair/lane1/gtp/RXOUTCLK]
create_generated_clock -name line_0 -source [get_pins ends/pair/lane0/line_gate/buffer/I0] \
  -edges {1 2 5} [get_pins ends/pair/lane0/line_gate/buffer/O]
create_generated_clock -name line_1 -source [get_pins ends/pair/lane1/line_gate/buffer/I0] \
  -edges {1 2 5} [get_pins ends/pair/lane1/line_gate/buffer/O]

# The link's crossings between the board's clock and a line's. Each is a Gray
# coded pointer or a single bit into two flip-flops, or a frame that stands still
# for the three clocks until the pointer behind it has come over. A pointer
# moves by one in a clock of its own at the most, so bits that arrive within one
# period of 8 ns are never torn. The host's clock has the same way to a line's
# for what it is told of the line. The recovered clock has it too: `beat` is
# on it, and at 20 bits the receiver says on it that its reset is done. Both are
# single bits, and more than one would need its period of 4 ns here.
set board_clocks [get_clocks -of_objects [get_pins {ends/pair/mmcm/CLKOUT0 ends/pair/mmcm/CLKOUT2}]]
set line_clocks [get_clocks {line_0 line_1 recovered_0 recovered_1}]
set_max_delay -datapath_only -from $board_clocks -to $line_clocks 8.000
set_max_delay -datapath_only -from $line_clocks -to $board_clocks 8.000

# Cleared without a clock: the gate of each line's clock, and the register that
# says on that clock that the receiver runs. Each rises through two flip-flops.
set_false_path -to [get_pins {ends/pair/lane0/line_gate/opens_reg[*]/CLR ends/pair/lane1/line_gate/opens_reg[*]/CLR}]
set_false_path -to [get_pins {ends/line_on0_reg/CLR ends/line_on1_reg/CLR}]

# The gate opens and closes by S0, which may change at any time: at worst one
# pulse more or less passes, and a whole one (UG472 v1.14, p. 39 and 45). CE0
# stays timed.
set_false_path -to [get_pins {ends/pair/lane0/line_gate/buffer/S0 ends/pair/lane1/line_gate/buffer/S0}]
