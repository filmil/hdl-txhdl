# SPDX-License-Identifier: Apache-2.0
# The four LEDs as serial lines on the Alinx AX7A200B (xc7a200tfbg484-2),
# issue 2247. Six pins and no other: the 200 MHz differential clock and
# the four user LEDs, each with the pin and I/O standard that
# cpu/vreteno/board/ax7a200.xdc gives it (lines 5 to 7 and 11 to 14),
# which has run on this board. The LEDs are lit when driven low. The
# reset button is not used: the design resets itself.

create_clock -add -name sys_clk_p -period 5.0 -waveform {0 2.5} [get_ports {sys_clk_p}]
set_property -dict { PACKAGE_PIN R4 IOSTANDARD DIFF_SSTL15 } [get_ports { sys_clk_p }]
set_property -dict { PACKAGE_PIN T4 IOSTANDARD DIFF_SSTL15 } [get_ports { sys_clk_n }]
set_property -dict { PACKAGE_PIN L13 IOSTANDARD LVCMOS33 } [get_ports { led1 }]
set_property -dict { PACKAGE_PIN M13 IOSTANDARD LVCMOS33 } [get_ports { led2 }]
set_property -dict { PACKAGE_PIN K14 IOSTANDARD LVCMOS33 } [get_ports { led3 }]
set_property -dict { PACKAGE_PIN K13 IOSTANDARD LVCMOS33 } [get_ports { led4 }]

# The board's configuration, as cpu/vreteno/board/ax7a200.xdc states it
# (lines 21 and 22).
set_property CONFIG_VOLTAGE 3.3 [current_design]
set_property CFGBVS VCCO [current_design]

# Every other pin is unused and left floating, neither pulled up nor
# down: a 7 series bitstream pulls unused pins down by default, and
# eth/board/ax7a200_eth.xdc found that a pull on a pin the board uses
# for something else is a signal to whatever is there (issue 232).
set_property BITSTREAM.CONFIG.UNUSEDPIN PULLNONE [current_design]
