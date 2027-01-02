# SPDX-License-Identifier: Apache-2.0
# The bit error test from the host's side: commands for OpenOCD that read
# and write the registers of sfp/src/readout.rs. ax7a200_sfp.cfg says how to
# start it. Every line that matters begins with `sfp:`, and OpenOCD exits
# with 1 on the first command that fails.
#
#   sfp_open                  connect, and see that the design is there
#   sfp_status                both lanes, whatever they do
#   sfp_wait SECONDS          until both lanes are good, or fail
#   sfp_set CAGE NAME VALUE.. a lane's settings; both receivers start anew
#   sfp_clear                 begin the counts of both lanes again; fail if
#                             the design doesn't say that it did
#   sfp_restart               start both receivers anew
#   sfp_spoil                 send one wrong word from each cage
#   sfp_spoilt                fail unless one came to each cage since the
#                             last sfp_clear; wait until both lanes are good
#                             again, and clear
#   sfp_measure SECONDS       count for so long; fail with any error; say
#                             so if it was the loopback and not the cable
#
# A cage is 1 or 2 for SFP1 or SFP2 of this board, or `both`. A cage's
# counts are of what comes into it.
#
# A count of zero shows something only if the same counter has shown an
# error before. So a measurement has three steps, and with a cable to the
# other board the second is the other board's:
#
#   this board:   sfp_open; sfp_wait 30; sfp_clear
#   the other:    sfp_open; sfp_spoil
#   this board:   sfp_open; sfp_spoilt; sfp_measure 600
#
# The blocks and the wrong words are read one after the other, so they are
# not from one moment, and a new start between the two leaves blocks out of
# one of them. The wrong words come last: none of them is none in all the
# blocks before, once the counts have begun. Until then a lane that gets good
# for the first time sets both to 0, which can be between the two. A rate of
# errors from a lane that is not good is not exact. sfp_measure takes no such
# rate, and it fails when the receiver has started anew.
#
# The design resets itself when its clock generator loses its lock, and then
# its settings are the defaults again and its counts begin at zero. A clear
# leaves a mark that a reset takes away, so sfp_measure, which clears first,
# looks for that mark after it has read each lane.

# Lane 0 is SFP1, lane 1 is SFP2.
set sfp_lanes {0 1}
# Blocks of 64 words of 20 bits in a millisecond, at 5 Gb/s.
set sfp_rate 3906.25
# Blocks without an error that make a lane good, GOOD of sfp/src/counting.rs.
set sfp_good [expr {1 << 19}]

proc sfp_scan {request} {
    irscan xc7.tap 0x23
    return [expr {"0x[drscan xc7.tap 64 [format 0x%x $request]]" + 0}]
}

# The second scan brings what the first one asked for.
proc sfp_read {address} {
    sfp_scan [expr {$address << 32}]
    return [sfp_scan 0]
}

proc sfp_write {address value} {
    sfp_scan [expr {1 << 36 | $address << 32 | $value}]
}

proc sfp_cages {cage} {
    switch -- $cage {
        1 { return {0} }
        2 { return {1} }
        both { return {0 1} }
    }
    error "sfp: a cage is 1, 2 or both, not $cage"
}

# A lane's registers: the state first, then the blocks, then the wrong
# words, so that these two cover at least what the state speaks of.
proc sfp_lane {lane} {
    set state [sfp_read [expr {6 + 4 * $lane}]]
    set at 0
    foreach name {sends runs good seen begun still late loss} {
        set l($name) [expr {$state >> $at & 1}]
        incr at
    }
    set l(starts) [expr {$state >> 8 & 0xff}]
    set l(blocks) [sfp_read [expr {4 + 4 * $lane}]]
    set l(wrongs) [sfp_read [expr {5 + 4 * $lane}]]
    return [array get l]
}

# What keeps a lane from being measured, or nothing. What the cage says of
# the signal is not among it: a passive cable may leave that pin open, and
# the loopback inside the transceiver needs no cable at all.
proc sfp_wrong_with {lane} {
    array set l $lane
    set all {}
    if {!$l(sends)} { lappend all "the transmitter does not run" }
    if {!$l(runs)} { lappend all "the receiver does not run" }
    if {$l(still)} { lappend all "the line stands still or is not checked" }
    if {!$l(good)} { lappend all "not good" }
    return [join $all ", "]
}

# Whether the counts were cleared since the design's last reset.
proc sfp_marked {} {
    return [expr {[sfp_read 1] >> 33 & 1}]
}

proc sfp_open {} {
    init
    set identity [sfp_read 0]
    if {$identity != 0x5346503100000001} {
        error "sfp: address 0 reads [format %016x $identity]: BAD,\
               is the bit error test loaded?"
    }
    if {!([sfp_read 1] >> 32 & 1)} {
        error "sfp: the transceivers' PLL is not up: BAD"
    }
    echo "sfp: the bit error test is there, its PLL is up"
}

proc sfp_status {} {
    global sfp_lanes
    set settings [sfp_read 1]
    foreach lane $sfp_lanes {
        array set l [set all [sfp_lane $lane]]
        set name "sfp: SFP[expr {$lane + 1}]"
        set what [sfp_wrong_with $all]
        if {$what eq ""} { set what "good" }
        if {$l(seen)} { append what ", an error was seen" }
        if {$l(late)} { append what ", its reset was late" }
        if {$l(loss)} { append what ", the cage says: no signal" }
        echo "$name: $what"
        echo "$name: $l(blocks) blocks, $l(wrongs) words with an error,\
              $l(starts) new starts"
        set s [expr {$settings >> (16 * $lane)}]
        echo "$name: pattern [lindex {off 7 15 23 31} [expr {$s & 7}]],\
              invert_tx [expr {$s >> 3 & 1}],\
              invert_rx [expr {$s >> 4 & 1}],\
              near [expr {$s >> 5 & 1}], swing [expr {$s >> 6 & 15}],\
              hold [expr {$s >> 10 & 1}]"
    }
    echo "sfp: the counts were [expr {[sfp_marked] ? {} : {not }}]cleared\
          since the design's last reset"
}

proc sfp_set {cage args} {
    set lanes [sfp_cages $cage]
    set settings [expr {[sfp_read 1] & 0xffffffff}]
    foreach {name value} $args {
        set most 1
        switch -- $name {
            pattern {
                # The four that the receiver can check.
                set code [lsearch -exact {- 7 15 23 31} $value]
                if {$code < 1} {
                    error "sfp: a pattern is 7, 15, 23 or 31, not $value"
                }
                set value $code
                set at 0
                set most 7
            }
            invert_tx { set at 3 }
            invert_rx { set at 4 }
            near { set at 5 }
            swing {
                set at 6
                set most 15
            }
            hold { set at 10 }
            default { error "sfp: there is no setting $name" }
        }
        if {![string is integer -strict $value] || $value < 0
            || $value > $most} {
            error "sfp: $name is 0 to $most, not $value"
        }
        foreach lane $lanes {
            set shift [expr {$at + 16 * $lane}]
            set settings [expr {$settings & ~($most << $shift)
                                | $value << $shift}]
        }
    }
    sfp_write 2 $settings
    set back [expr {[sfp_read 1] & 0xffffffff}]
    if {$back != $settings} {
        error "sfp: wrote [format %08x $settings],\
               read [format %08x $back]: BAD"
    }
    echo "sfp: the settings are [format %08x $settings]"
}

proc sfp_clear {} {
    sfp_write 3 [expr {3 << 8}]
    if {![sfp_marked]} {
        error "sfp: no mark of the clear: the design was reset just now, and\
               its settings are the defaults again, or it has no such mark:\
               BAD"
    }
}

proc sfp_restart {} { sfp_write 3 [expr {3 << 4}] }

proc sfp_spoil {} {
    sfp_write 3 3
    echo "sfp: sent a wrong word from each cage"
}

proc sfp_wait {seconds} {
    global sfp_lanes
    set end [expr {[clock milliseconds] + 1000 * $seconds}]
    while {1} {
        set late [expr {[clock milliseconds] >= $end}]
        set bad {}
        foreach lane $sfp_lanes {
            set what [sfp_wrong_with [sfp_lane $lane]]
            if {$what ne ""} {
                lappend bad "SFP[expr {$lane + 1}]: $what"
            }
        }
        if {[llength $bad] == 0} {
            echo "sfp: both lanes are good"
            return
        }
        if {$late} {
            error "sfp: after $seconds s, [join $bad {; }]: BAD"
        }
        sleep 100
    }
}

# One wrong word at the other end makes a few here, since the checker
# expects the next bits by the ones before. A line with errors of its own
# has many more by the time one looks, and a single block in which the line
# stood still has 64.
proc sfp_spoilt {} {
    global sfp_lanes
    foreach lane $sfp_lanes {
        array set l [sfp_lane $lane]
        set name "SFP[expr {$lane + 1}]"
        if {$l(still)} {
            error "sfp: $name stands still or is not checked: BAD"
        }
        if {!$l(seen) || $l(wrongs) < 1 || $l(wrongs) >= 64} {
            error "sfp: $name counts $l(wrongs) words with an error after\
                   a wrong one was sent to it: BAD"
        }
        echo "sfp: $name saw the wrong word, as $l(wrongs): ok"
    }
    # After the lanes were read, so that it holds for what was read. The
    # clear below would hide it.
    if {![sfp_marked]} {
        error "sfp: no sfp_clear since the design's last reset, so its\
               settings may be the defaults again: BAD"
    }
    # The wrong word has ended `good`, for 134 ms.
    sfp_wait 1
    sfp_clear
}

proc sfp_measure {seconds} {
    global sfp_lanes sfp_rate sfp_good
    if {$seconds < 1} {
        error "sfp: a measurement takes a second or more, not $seconds"
    }
    sfp_wait 1
    # The blocks have to fit the time. It is taken on both sides of the
    # clear and of the reading, so that a slow host fails nothing.
    set before [clock milliseconds]
    sfp_clear
    set after [clock milliseconds]
    set end [expr {$after + 1000 * $seconds}]
    # What was read before the clear may be of before a reset, which the
    # clear's own mark would hide.
    set settings [sfp_read 1]
    # Only a lane that is good keeps a break in `seen`. Each has to be good
    # here, after fewer blocks than it takes to get good. So nothing has
    # broken it since the clear, and what breaks it from now on is seen.
    foreach lane $sfp_lanes {
        array set l [set all [sfp_lane $lane]]
        set name "SFP[expr {$lane + 1}]"
        set what [sfp_wrong_with $all]
        if {$what ne ""} {
            error "sfp: $name just after the clear: $what: BAD"
        }
        if {$l(blocks) >= $sfp_good} {
            error "sfp: $name was read too long after the clear, $l(blocks)\
                   blocks: BAD"
        }
        set starts($lane) $l(starts)
    }
    while {[set left [expr {$end - [clock milliseconds]}]] > 0} {
        sleep [expr {$left < 1000 ? $left : 1000}]
    }
    set failed 0
    foreach lane $sfp_lanes {
        set least [expr {([clock milliseconds] - $after - 1) * $sfp_rate}]
        array set l [set all [sfp_lane $lane]]
        set most [expr {([clock milliseconds] - $before + 1) * $sfp_rate}]
        set what [sfp_wrong_with $all]
        set bad [expr {$what eq "" ? {} : [list $what]}]
        # After the lane was read, so that it holds for what was read.
        if {![sfp_marked]} {
            lappend bad "the design was reset, and its settings are the\
                         defaults again"
        }
        if {$l(starts) != $starts($lane)} {
            lappend bad "the receiver started anew"
        }
        # A thousandth is far more than the oscillators differ by.
        if {$l(blocks) < 0.999 * $least - 2 || $l(blocks) > 1.001 * $most + 2} {
            lappend bad "that is not what the time makes at 5 Gb/s"
        }
        set bits [expr {1280.0 * $l(blocks)}]
        # Without the cable the result is of the transceiver and not of it.
        set by [expr {$settings >> (16 * $lane + 5) & 1
                      ? " in the loopback, not the cable" : ""}]
        set line "sfp: SFP[expr {$lane + 1}]${by}: [format %.3e $bits] bits,\
                  $l(wrongs) words with an error"
        if {$l(wrongs) > 0} {
            lappend bad "there were errors"
        } elseif {$l(seen)} {
            lappend bad "an error or a break was seen"
        } elseif {[llength $bad] == 0} {
            # With no error in n bits the rate is under 3 / n, 95 times
            # out of 100.
            append line ", so under [format %.1e [expr {3 / $bits}]] a bit"
        }
        if {[llength $bad] == 0} {
            echo "$line: ok"
        } else {
            echo "$line: [join $bad {, }]: BAD"
            set failed 1
        }
    }
    if {$failed} { error "sfp: the measurement failed" }
}
