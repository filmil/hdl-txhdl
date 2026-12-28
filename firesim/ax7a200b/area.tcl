# SPDX-License-Identifier: Apache-2.0
#
# What there is to know of a routed simulator before it goes onto the board,
# read off its checkpoint and written on standard output (issue 2229): what
# each module takes, the clocks, the pins with their banks and voltages, and
# how near the timing is. The rule's own reports have the whole design's sums
# and its worst paths alone.
#
# From the checkpoint of synthesis there is the area alone: nothing is placed
# yet, so the rest would say little. It needs no place and route.
#
# Synthesis optimizes across the hierarchy and writes it back after, so the
# split by module is close and not exact. The sums are exact.
#
#   bazel run //firesim/ax7a200b:counter_eth_area
#   bazel run //firesim/ax7a200b:rocket_eth_area
#   bazel run //firesim/ax7a200b:counter_eth_synth_area
#   bazel run //firesim/ax7a200b:rocket_eth_synth_area

# The rule starts Vivado at its prompt and not in batch mode, where an error in
# a script leaves the prompt open and the status 0. So the script ends Vivado
# itself, with the status, and a run that wrote everything ends in "done".
if {[catch {
  # The one checkpoint, wherever the runfiles put it.
  set dcps [glob -nocomplain firesim/ax7a200b/*.dcp *.dcp]
  if {[llength $dcps] != 1} { error "not one checkpoint: '$dcps'" }
  set dcp [lindex $dcps 0]
  # The rules name them so. Any other name is an error, since a routed design
  # taken for the other kind would pass with most of the report left out.
  switch -glob $dcp {
    *.pnr.dcp { set routed 1 }
    *_synth.dcp { set routed 0 }
    default { error "neither routed nor synthesized, by its name: '$dcp'" }
  }
  puts "#### from $dcp, [expr {$routed ? "routed" : "synthesized alone"}]"
  open_checkpoint $dcp

  # A report that fails is named, and the others are still written.
  set failed {}
  proc part {what script} {
    global failed
    puts "\n#### $what"
    if {[catch {uplevel #0 $script} said]} {
      puts "FAILED: $said"
      lappend failed $what
    }
  }

  part "area by module" {
    puts [report_utilization -hierarchical -hierarchical_depth 6 -return_string]
  }
  # A module that is not in the checkpoint counts as nothing in the table. After
  # synthesis that can be; in a routed design it is an error.
  part "black boxes" {
    set boxes [get_cells -quiet -hier -filter {IS_BLACKBOX}]
    foreach box $boxes {
      puts "black box: $box, a [get_property REF_NAME $box]"
    }
    if {[llength $boxes] == 0} { puts "black box: none" }
    if {$routed && [llength $boxes] > 0} { error "a black box, though routed" }
  }
  if {$routed} {
    part "clocks" { puts [report_clock_utilization -return_string] }
    part "pins" { puts [report_io -return_string] }
    # To read, here and across the clock gate below, and not judged: the rule
    # that routed the design (//tools/vivado) fails if its worst setup or hold
    # slack is negative, and there is then no checkpoint to report on.
    part "timing" { puts [report_timing_summary -max_paths 1 -return_string] }

    # The host's bytes cross between the simulator's clock and the PHY's. The
    # first report says whether the constraints set the two apart; the second
    # looks at each path between clocks. To Vivado, each path out of the memory
    # of chan_cdc is critical, CDC-1 or CDC-13, as it does not see that the
    # reader waits for the pointer, which crosses through two registers. Those
    # are counted and let by, if they end on the reader's clock. So is one path
    # on the Rocket board: the MIG puts its own lock and ready signals into its
    # reset, in logic before its synchronizer, and that is critical whatever
    # drives it. It is let by from the register that drives it there, and from
    # nothing else, so logic of ours put back in front of it is found. Another
    # critical entry is a crossing to look at. The rows are held to the sums in
    # the report's own table, so rows that are left out, or written in another
    # form, do not pass for none.
    part "clocks against each other" {
      puts [report_clock_interaction -return_string]
    }
    part "clock crossings" {
      set crossings [report_cdc -details -return_string]
      puts $crossings
      # Each chan_cdc of the two tops, and the clock that reads it.
      array set reader {rx_cross mmcm50 tx_cross mmcm125}
      set clock ""
      set known 0
      set mig 0
      set others {}
      set table 0
      set sum 0
      foreach line [split $crossings "\n"] {
        # The table: kind, severity, count and description.
        if {[regexp {^ID\s+Severity\s+Count\s} $line]} { set table 1 }
        if {[regexp {^CDC-\d+\s+Critical\s+(\d+)\s} $line -> count]} {
          incr sum $count
        }
        # The rows come under the clocks they go between, the source first. A
        # part that names no destination has none, and not the last part's.
        if {[regexp {^Source Clock:} $line]} { set clock "" }
        regexp {^Destination Clock:\s+(\S+)} $line -> clock
        # A row of the details: number, kind, severity, and at the end the
        # source and the destination.
        if {![regexp {^\s*\d+\s+CDC-\d+\s+Critical\s} $line]} continue
        set kind [lindex $line 1]
        lassign [lrange $line end-1 end] from to
        set cross [lindex [split $from /] 0]
        if {$kind in {CDC-1 CDC-13} && [info exists reader($cross)] \
            && [string match "$cross/mem_reg*" $from] \
            && $clock eq $reader($cross)} {
          incr known
        } elseif {$kind eq "CDC-10" \
            && $from eq "resets/mig_sys_rst_reg/C" \
            && [string match "mig/*_infrastructure/rstdiv0_sync_r_reg*/PRE" \
              $to]} {
          incr mig
        } else {
          lappend others [string trim $line]
        }
      }
      puts "$known critical from the memory of a chan_cdc,\
        $mig into the MIG's own reset logic, [llength $others] others"
      if {!$table} { error "no table of the crossings by kind" }
      set rows [expr {$known + $mig + [llength $others]}]
      if {$rows != $sum} { error "$rows critical rows, the table has $sum" }
      # Each of these designs has a chan_cdc either way.
      if {$known == 0} { error "nothing from the memory of a chan_cdc" }
      if {$mig > 1} { error "$mig paths into the MIG's reset, not one" }
      if {[llength $others] > 0} { error "critical: [lindex $others 0]" }
    }

    # FireSim's clock gate is a buffer, so the gated clock has the name of the
    # simulator's own, and a slack for each clock does not tell them apart.
    # These are the worst paths between the registers behind a gate and those
    # that are not, setup and hold, each with its skew. Vivado may have made a
    # BUFGCTRL of a gate; one whose enables are all constant is another buffer
    # and no gate.
    part "across the clock gate" {
      array set gated {}
      set gates 0
      foreach gate [get_cells -hier -filter \
          {REF_NAME == BUFGCE || REF_NAME == BUFGCTRL}] {
        set by {}
        foreach pin [get_pins -of_objects $gate -filter {REF_PIN_NAME =~ CE*}] {
          set net [get_nets -quiet -of_objects $pin]
          if {$net eq "" || [get_property TYPE $net] in {POWER GROUND}} continue
          lappend by $net
        }
        puts "$gate: [get_property REF_NAME $gate], enabled by '$by'"
        if {[llength $by] == 0} continue
        incr gates
        set behind [all_fanout -flat -endpoints_only -only_cells \
          [get_pins -of_objects $gate -filter {REF_PIN_NAME == O}]]
        puts "  [llength $behind] cells behind it"
        foreach cell $behind { set gated($cell) 1 }
      }
      if {$gates == 0} { error "no clock gate in the design" }
      set in {}
      set out {}
      foreach cell [all_registers] {
        if {[info exists gated($cell)]} {
          lappend in $cell
        } else {
          lappend out $cell
        }
      }
      puts "[llength $in] registers behind a gate, [llength $out] others"
      # An empty side would have the report take every path there is.
      if {$in eq "" || $out eq ""} { error "no registers on one side" }
      foreach {way from to} [list "into the gated part" $out $in \
                                  "out of the gated part" $in $out] {
        foreach kind {max min} {
          puts "\n== $way, $kind"
          puts [report_timing -from $from -to $to \
            -delay_type $kind -max_paths 1 -return_string]
        }
      }
    }
  }

  if {[llength $failed] > 0} { error "not written: [join $failed {, }]" }
} said]} {
  puts "FAILED: $said"
  exit 1
}
puts "\n#### done"
exit 0
