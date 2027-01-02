# SPDX-License-Identifier: Apache-2.0
# The bit error test on the Alinx AX7A200B (xc7a200tfbg484-2). The pins are
# the ones of the base board's manual, rev B, p. 33, and the reference
# clock's is of the core board's, p. 39. The transceivers' pins take no I/O
# standard.
set_property PACKAGE_PIN F6 [get_ports {refclk_p}]
set_property PACKAGE_PIN E6 [get_ports {refclk_n}]

# The board's 200 MHz, as the other designs for this board have it.
set_property -dict { PACKAGE_PIN R4 IOSTANDARD DIFF_SSTL15 } [get_ports { sys_clk_p }]
set_property -dict { PACKAGE_PIN T4 IOSTANDARD DIFF_SSTL15 } [get_ports { sys_clk_n }]

# Lane 0 is the cage SFP1.
set_property PACKAGE_PIN B8 [get_ports {sfp1_rx_p}]
set_property PACKAGE_PIN A8 [get_ports {sfp1_rx_n}]
set_property PACKAGE_PIN B4 [get_ports {sfp1_tx_p}]
set_property PACKAGE_PIN A4 [get_ports {sfp1_tx_n}]

# Lane 1 is the cage SFP2.
set_property PACKAGE_PIN D11 [get_ports {sfp2_rx_p}]
set_property PACKAGE_PIN C11 [get_ports {sfp2_rx_n}]
set_property PACKAGE_PIN D5 [get_ports {sfp2_tx_p}]
set_property PACKAGE_PIN C5 [get_ports {sfp2_tx_n}]

# The cages' two slow signals. The manual gives the pins and what a high
# level means, and the schematics the rest: bank 15 has 3.3 V (core board,
# pages 7 and 10), and TX_DIS goes straight from the FPGA to the cage (base
# board, page 3), so a low level means "send". A passive copper cable uses
# neither of them.
set_property -dict { PACKAGE_PIN J15 IOSTANDARD LVCMOS33 } [get_ports { sfp1_tx_dis }]
set_property -dict { PACKAGE_PIN H14 IOSTANDARD LVCMOS33 } [get_ports { sfp2_tx_dis }]
set_property -dict { PACKAGE_PIN H15 IOSTANDARD LVCMOS33 PULLUP true } [get_ports { sfp1_loss }]
set_property -dict { PACKAGE_PIN J14 IOSTANDARD LVCMOS33 PULLUP true } [get_ports { sfp2_loss }]
set_false_path -to [get_ports {sfp1_tx_dis sfp2_tx_dis}]
set_false_path -from [get_ports {sfp1_loss sfp2_loss}]

set_property -dict { PACKAGE_PIN L13 IOSTANDARD LVCMOS33 } [get_ports { led1 }]
set_property -dict { PACKAGE_PIN M13 IOSTANDARD LVCMOS33 } [get_ports { led2 }]
set_property -dict { PACKAGE_PIN K14 IOSTANDARD LVCMOS33 } [get_ports { led3 }]
set_property -dict { PACKAGE_PIN K13 IOSTANDARD LVCMOS33 } [get_ports { led4 }]
set_false_path -to [get_ports {led*}]

# The reference is 125 MHz. The board's clock of 125 MHz and the line's of
# 250 MHz come out of the MMCM, and Vivado works them out from this one.
create_clock -name sfp_refclk -period 8.000 [get_ports {refclk_p}]

# The board's 200 MHz only watches the MMCM's lock, which goes through two
# registers, and resets it. That reset waits for no clock, and for Vivado it
# is not the end of a path, so it has no constraint here.
create_clock -name sys_clk -period 5.000 [get_ports {sys_clk_p}]
set_false_path -to [get_pins {locked_sync_reg[0]/D}]

# Each receiver's recovered clock, a word of 20 bits at 5 Gb/s.
create_clock -name clk_recovered_0 -period 4.000 [get_pins lane0/gtp/RXOUTCLK]
create_clock -name clk_recovered_1 -period 4.000 [get_pins lane1/gtp/RXOUTCLK]

# The JTAG cable's clock, which OpenOCD runs at 1 MHz; 30 MHz bounds it.
# This is the clock of lib/board/bscan_user4.xdc, without that file's
# statement that the clock has nothing to do with any other: it would win
# over the bounds below, and the readout counts on them.
create_clock -name tck -period 33.333 [get_pins -hierarchical -filter {NAME =~ *dbg_bscan/bscan/TCK}]

# The board's clock has no known phase to the recovered ones and to the
# cable's, so each way between them has a bound of its own. crossings.bzl
# checks after the routing that they meet the registers that they are for.
set clk_board [get_clocks -of_objects [get_pins mmcm/CLKOUT0]]

# A block's result stands for 256 ns from the edge that turns `round` over,
# and the board's side takes it two to three clocks after it has seen that.
# Any bound well under 256 ns does; 5 ns is no period of these clocks, so a
# path that has it has it from here.
set_max_delay -datapath_only -from [get_clocks {clk_recovered_0 clk_recovered_1}] -to $clk_board 5.000

# The pattern and the inversion stand still for a whole run, and go through
# two registers.
set_max_delay -datapath_only -from $clk_board -to [get_clocks {clk_recovered_0 clk_recovered_1}] 8.000

# A request stands from one scan's end to the next one's. The answer to it
# is there 40 ns after the change has arrived, and is loaded two of the
# cable's clocks after the request at the soonest, which are 66 ns. With
# 8 ns each way that makes 56 ns. The board's reset goes the second way too.
# After the configuration it ends long before a host's scan. When the clock
# generator loses its lock later, the cable's clock may stand still all the
# while. `asked` can stay up then, and the last request is done once more. In
# a measurement that is a read, as sfp_clear reads the mark after its clear,
# so no second clear sets the mark that the reset has taken away.
set_max_delay -datapath_only -from [get_clocks tck] -to $clk_board 8.000
set_max_delay -datapath_only -from $clk_board -to [get_clocks tck] 8.000

# Nothing is said of the other pairs, such as the two recovered clocks: the
# design has no way between them, and crossings.bzl fails if one appears.

set_property CONFIG_VOLTAGE 3.3 [current_design]
set_property CFGBVS VCCO [current_design]
set_property BITSTREAM.CONFIG.SPI_BUSWIDTH 4 [current_design]
set_property BITSTREAM.CONFIG.UNUSEDPIN PULLNONE [current_design]
