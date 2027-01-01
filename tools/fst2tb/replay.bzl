# SPDX-License-Identifier: Apache-2.0
"""A run of a program in Rust replayed into the netlists it lowered.

`replay()` is that alone, for a unit whose netlists are to be held to a run
and whose run nobody draws. `//docs:waveform.bzl` adds a diagram to it.

What the replay compares, at each cycle of the run and in both languages:
the unit's registers, its outputs and its kept wires, and for a channel the
unit's side of the handshake and a sender's data while its `valid` is `1`.

What it does not see: a sender's data while `valid` is `0`, the inner wires of
the netlist, its memories but for what is read from them, and the registers of
the units inside of it. Nor does it know what is right: the netlist is held to
what the unit did in Rust, and the program has to check that.
"""

load("@rules_cc//cc:cc_test.bzl", "cc_test")
load("@rules_nvc//nvc:rules.bzl", "vhdl_test")
load("@rules_verilator//verilator:defs.bzl", "verilator_cc_library")
load("@rules_verilog//verilog:defs.bzl", "verilog_library")

def replay(
        name,
        example,
        lowered = None,
        least = None,
        foreign_vhdl = [],
        foreign_verilog = [],
        nvc_heap = None,
        sim_size = None):
    """Runs the program `example`, which writes its output to out_NAME.txt and
    its trace to NAME.fst, and replays the trace into its netlists.

    `lowered = (entity, unit)` takes the program's VHDL and
    Verilog and simulates each against the trace: NAME.vhd, NAME.v and
    NAME.vhd.ports from the run, NAME_tb.vhd, NAME_tb.v and its
    vectors NAME_tb.hex from fst2tb, a vhdl_test NAME_sim under nvc and
    a cc_test NAME_vsim_test under Verilator. A list of pairs checks
    several units of the one run, the targets then named NAME_sim_ENTITY
    and NAME_vsim_ENTITY_test. `entity` is the name given to
    `lowered()`, and `unit` the one the program adds the unit to its
    wave under, which is where the trace has its registers. fst2tb
    refuses a name under which a register or kept wire of the unit is
    missing (issue 2268), so a unit that has neither is not checked.
    Without `lowered` the program runs and nothing is replayed.
    `least` is the words that each channel of a single lowered unit has to
    pass in the run, by the channel's name. With it a run that ends early, or
    a unit that does not answer, does not build: each channel has to be named
    and to reach its number, and each other output has to change. The
    testbench says at its top what it compares (issue 2396).
    `foreign_vhdl` and `foreign_verilog` are the sources of the foreign
    modules a lowered unit instantiates, simulated with its netlist in
    that language, since the netlist names them and does not write
    them.
    `nvc_heap` is the heap the VHDL replay gives nvc, such as "64m",
    for a netlist that does not elaborate in nvc's 16 MiB.
    `sim_size` is the nvc replay's test size, "large" for one that
    takes more than a fifth of the medium size's 300 seconds alone, as
    a loaded host runs it up to five times slower (issue 1448)."""
    asked = ""
    if least != None:
        if type(lowered) == "list" or not lowered:
            fail("%s: `least` is for one lowered unit" % name)
        asked = " --least '%s'" % ",".join(
            ["%s=%d" % (c, n) for c, n in least.items()],
        )
    outs = ["out_" + name + ".txt", name + ".fst", name + ".fst.names"]
    env = "TXHDL_FST=$(RULEDIR)/" + name + ".fst"
    if lowered:
        outs += [name + ".vhd", name + ".vhd.ports", name + ".v"]
        env += " TXHDL_VHDL=$(RULEDIR)/" + name + ".vhd"
        env += " TXHDL_VERILOG=$(RULEDIR)/" + name + ".v"
    native.genrule(
        name = name + "_run",
        outs = outs,
        cmd = env + " $(location " + example + ")" +
              " > $(RULEDIR)/out_" + name + ".txt",
        tools = [example],
    )
    if lowered:
        pairs = lowered if type(lowered) == "list" else [lowered]
        for entity, unit in pairs:
            # One lowered unit keeps the short names; several are told
            # apart by the entity.
            tag = "" if len(pairs) == 1 else "_" + entity
            tb = name + tag + "_tb"
            native.genrule(
                name = name + tag + "_tbgen",
                srcs = [name + ".fst", name + ".vhd.ports"],
                outs = [tb + ".vhd"],
                cmd = "$(location //tools/fst2tb) $(location " + name + ".fst)" +
                      " $(location " + name + ".vhd.ports) " + entity + " " + unit + asked + " > $@",
                tools = ["//tools/fst2tb"],
            )
            vhdl_test(
                name = name + "_sim" + tag,
                srcs = foreign_vhdl + [name + ".vhd", tb + ".vhd"],
                deps = [],
                entities = [entity + "_tb"],
                global_args = ["-H", nvc_heap] if nvc_heap else [],
                size = sim_size,
            )
            # The Verilog testbench is a loop over a file of vectors,
            # one a cycle, which the test opens from its runfiles by the
            # path it has in the workspace (issue 601).
            vectors = native.package_name() + "/" + tb + ".hex"
            native.genrule(
                name = name + tag + "_tbgen_v",
                srcs = [name + ".fst", name + ".vhd.ports"],
                outs = [tb + ".v", tb + ".hex"],
                cmd = "$(location //tools/fst2tb) $(location " + name + ".fst)" +
                      " $(location " + name + ".vhd.ports) " + entity + " " + unit +
                      " --verilog $(location " + tb + ".hex) " + vectors +
                      asked +
                      " > $(location " + tb + ".v)",
                tools = ["//tools/fst2tb"],
            )
            verilog_library(
                name = name + tag + "_vl",
                srcs = foreign_verilog + [name + ".v", tb + ".v"],
                top_module = entity + "_tb",
            )
            verilator_cc_library(
                name = name + tag + "_verilated",
                module = ":" + name + tag + "_vl",
                # Verilator's own headers, not the netlist (issue 536).
                copts = ["-Wno-sign-compare"],
                timing = True,
                # `--assert` and `FORMAL`: a unit's `check!`, `assume!`
                # and `cover!` are immediate assertions between `ifdef
                # FORMAL` and `endif` (issue 502), checked here as nvc
                # checks their VHDL. A netlist without them is the same
                # either way.
                vopts = ["--main", "-Wno-fatal", "--assert", "+define+FORMAL"],
            )
            cc_test(
                name = name + "_vsim" + tag + "_test",
                srcs = ["//tools/vlcheck:main.cc"],
                data = [tb + ".hex"],
                deps = [":" + name + tag + "_verilated"],
            )
