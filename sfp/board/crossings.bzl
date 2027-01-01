# SPDX-License-Identifier: Apache-2.0
"""A check of the bit error test's clock crossings, on the routed design.

`ax7a200_sfp.xdc` bounds each way from one clock to another. A constraint
whose clocks or cells are not there is a warning in Vivado and no more, so
the build looks for itself: that each bound is on every path between its two
clocks, that the registers which the design means to be reached that way are,
and that the pairs of clocks with no bound have no path. A path that nobody
meant, between two clocks with a bound, has the bound too and fails nothing
here; the report of the crossings at the end is for reading.
"""

_PROCS = [
    # The paths between two clocks, the worst one to each endpoint.
    "proc sfp_paths {from to} {",
    "  return [get_timing_paths -quiet -delay_type max -from $from -to $to -max_paths 10000 -nworst 1]",
    "}",

    # Each path from clock to clock has the bound, and there are some.
    "proc sfp_bounded {from to bound} {",
    "  set paths [sfp_paths $from $to]",
    '  if {[llength $paths] == 0} { error "no path from $from to $to" }',
    "  set worst 0",
    "  foreach path $paths {",
    "    set need [get_property REQUIREMENT $path]",
    '    if {$need eq "" || abs($need - $bound) > 0.001} {',
    '      error "$path from $from to $to has $need ns, and not the $bound ns of the constraints"',
    "    }",
    "    set delay [get_property DATAPATH_DELAY $path]",
    "    if {$delay > $worst} { set worst $delay }",
    "  }",
    '  puts "crossing: $from to $to: [llength $paths] endpoints, $worst ns of $bound ns"',
    "}",

    # No path between two clocks, either way.
    "proc sfp_apart {one other} {",
    "  foreach {from to} [list $one $other $other $one] {",
    "    set paths [sfp_paths $from $to]",
    '    if {[llength $paths] > 0} { error "a path from $from to $to, which has no bound: [lindex $paths 0]" }',
    "  }",
    '  puts "crossing: none between $one and $other"',
    "}",

    # The registers of some names, each of which has to be there. They come
    # from one search, since lists of cells that Tcl joins may lose what they
    # are.
    "proc sfp_registers {patterns} {",
    "  set names {}",
    "  foreach pattern $patterns {",
    '    set cells [get_cells -quiet -hierarchical -filter "IS_SEQUENTIAL && NAME =~ $pattern"]',
    '    if {[llength $cells] == 0} { error "no register is $pattern" }',
    '    lappend names "NAME =~ $pattern"',
    "  }",
    '  return [get_cells -hierarchical -filter "IS_SEQUENTIAL && ([join $names { || }])"]',
    "}",

    # Each register `to` has a path from one of `from`. With `every` at 0 one
    # of them is enough, for a word some of whose bits are constant.
    "proc sfp_reaches {from to every} {",
    "  set sources [sfp_registers $from]",
    "  set targets [sfp_registers $to]",
    "  set reached {}",
    "  foreach path [sfp_paths $sources $targets] {",
    "    lappend reached [file dirname [get_property ENDPOINT_PIN $path]]",
    "  }",
    "  set missing {}",
    "  foreach cell $targets {",
    "    if {[lsearch -exact $reached $cell] < 0} { lappend missing $cell }",
    "  }",
    "  set count [llength $targets]",
    "  set met [expr {$count - [llength $missing]}]",
    '  if {$met == 0 || ($every && $met < $count)} { error "no path from $from to $missing" }',
    '  puts "crossing: $from to $to: $met of $count registers"',
    "}",
]

# From, to, and whether each bit of `to` has to have a path.
_REGISTERS = [
    (["{lane}/checking/held_reg*", "{lane}/checking/held_moves_reg*"], "{lane}/counting/amount_reg*", 1),
    (["{lane}/checking/held_moves_reg*"], "{lane}/counting/stood_reg*", 1),
    (["{lane}/checking/round_reg*"], "{lane}/counting/turn1_reg*", 1),
    (["{lane}/checking/round_reg*"], "{lane}/rx_start/turn1_reg*", 1),
    (["readout/settings_reg*"], "{lane}/checking/pattern1_reg*", 1),
    (["readout/settings_reg*"], "{lane}/checking/invert1_reg*", 1),
]

_READOUT = [
    (["readout/asked_reg*"], "readout/asked1_reg*", 1),
    (["readout/command_reg*"], "readout/settings_reg*", 1),
    (["readout/command_reg*"], "readout/spoils_reg*", 1),
    (["readout/command_reg*"], "readout/starts_reg*", 1),
    (["readout/command_reg*"], "readout/clears_reg*", 1),
    (["readout/command_reg*"], "readout/marked_reg*", 1),
    (["readout/command_reg*"], "readout/answer_reg*", 1),
    (["readout/answer_reg*"], "readout/sr_reg*", 0),
    (["rst_sync_reg*"], "readout/sr_reg*", 1),
    (["rst_sync_reg*"], "readout/command_reg*", 1),
    (["rst_sync_reg*"], "readout/asked_reg*", 1),
]

def _reaches(crossings, lane):
    return [
        "sfp_reaches {%s} {%s} %d" % (
            " ".join([name.replace("{lane}", lane) for name in from_]),
            to.replace("{lane}", lane),
            every,
        )
        for from_, to, every in crossings
    ]

CROSSINGS = _PROCS + [
    "set sfp_board [get_clocks -of_objects [get_pins mmcm/CLKOUT0]]",
    "set sfp_line [get_clocks -of_objects [get_pins mmcm/CLKOUT1]]",
    "set sfp_tck [get_clocks tck]",
    "set sfp_sys [get_clocks sys_clk]",
    "set sfp_recovered_0 [get_clocks clk_recovered_0]",
    "set sfp_recovered_1 [get_clocks clk_recovered_1]",
    "sfp_bounded $sfp_recovered_0 $sfp_board 5.0",
    "sfp_bounded $sfp_recovered_1 $sfp_board 5.0",
    "sfp_bounded $sfp_board $sfp_recovered_0 8.0",
    "sfp_bounded $sfp_board $sfp_recovered_1 8.0",
    "sfp_bounded $sfp_tck $sfp_board 8.0",
    "sfp_bounded $sfp_board $sfp_tck 8.0",
    "sfp_apart $sfp_recovered_0 $sfp_recovered_1",
    "sfp_apart $sfp_recovered_0 $sfp_line",
    "sfp_apart $sfp_recovered_1 $sfp_line",
    "sfp_apart $sfp_recovered_0 $sfp_tck",
    "sfp_apart $sfp_recovered_1 $sfp_tck",
    "sfp_apart $sfp_line $sfp_tck",
    "sfp_apart $sfp_sys $sfp_board",
    "sfp_apart $sfp_sys $sfp_line",
    "sfp_apart $sfp_sys $sfp_tck",
    "sfp_apart $sfp_sys $sfp_recovered_0",
    "sfp_apart $sfp_sys $sfp_recovered_1",
] + _reaches(_REGISTERS, "lane0") + _reaches(_REGISTERS, "lane1") + _reaches(_READOUT, "") + [
    "puts [report_cdc -details -return_string]",
]
