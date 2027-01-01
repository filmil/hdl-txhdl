# SPDX-License-Identifier: Apache-2.0
"""An example's waveform, drawn by the build.

Runs the example with `TXHDL_FST` set, so it prints as usual and writes
its FST as well; turns the FST into a signals database (vcdcvt, which
reads FST by the file's extension) and the
chosen signals into drawtiming text (sqlite2drawtiming), both prebuilt
tools pinned in //:multitool.lock.json; and draws the text as TikZ
(//tools/dt2tikz), in colour. Produces out_NAME.txt, NAME.fst,
NAME.fst.names, NAME.db, NAME.dt and NAME_timing.tex, and with
`lowered` the testbenches and simulation targets `waveform()`
describes.
"""

load("//tools:quiet.bzl", "quiet_cmd")
load("//tools/fst2tb:replay.bzl", "replay")
load("@rules_shell//shell:sh_test.bzl", "sh_test")

def waveform(
        name,
        example,
        signals,
        lowered = None,
        until = None,
        from_tick = None,
        width = None,
        foreign_vhdl = [],
        foreign_verilog = [],
        nvc_heap = None,
        sim_size = None):
    """A replay of the example's run into its netlists, which is what
    `example`, `lowered`, `foreign_vhdl`, `foreign_verilog`, `nvc_heap` and
    `sim_size` are for, as `replay()` in //tools/fst2tb:replay.bzl says, and a
    diagram of the run's `signals`.
    `until` cuts the figure at that tick, for a run too long to draw
    whole, and `from_tick` starts it at one, a window on one thing the
    run does; `width` is the figure's width in centimetres."""
    replay(
        name = name,
        example = example,
        lowered = lowered,
        foreign_vhdl = foreign_vhdl,
        foreign_verilog = foreign_verilog,
        nvc_heap = nvc_heap,
        sim_size = sim_size,
    )
    native.genrule(
        name = name + "_db",
        srcs = [name + ".fst"],
        outs = [name + ".db"],
        cmd = quiet_cmd("$(location @multitool//tools/vcdcvt) -logtostderr" +
              " -in $(location " + name + ".fst) -format sqlite -out $@"),
        tools = ["@multitool//tools/vcdcvt"],
    )
    native.genrule(
        name = name + "_dt",
        srcs = [name + ".db"],
        outs = [name + ".dt"],
        cmd = quiet_cmd("$(location @multitool//tools/sqlite2drawtiming) -logtostderr" +
              " -in $(location " + name + ".db) -ndots 1 " +
              " ".join(["-signal '" + s + "'" for s in signals]) + " > $@"),
        tools = ["@multitool//tools/sqlite2drawtiming"],
    )
    order = ",".join([s.split("=>")[-1] for s in signals])
    cut = " --until %d" % until if until else ""
    if from_tick:
        cut += " --from %d" % from_tick
    if width:
        cut += " --width %s" % width
    native.genrule(
        name = name + "_timing",
        srcs = [name + ".dt", name + ".fst.names"],
        outs = [name + "_timing.tex"],
        cmd = "$(location //tools/dt2tikz) $(location " + name + ".dt)" +
              " --order " + order + " --color" + cut +
              " --names $(location " + name + ".fst.names)" +
              " --signals '" + ",".join(signals) + "' > $@",
        tools = ["//tools/dt2tikz"],
    )
    # The diagram fits every column it is put in, or the test says
    # which placement to make figure* (issue 324). The check reads the
    # documents' sources, so a placement added later is caught too.
    sh_test(
        name = name + "_width_test",
        srcs = ["//tools/figwidth:check.sh"],
        args = [
            "$(rootpath //tools/figwidth)",
            "$(rootpath " + name + "_timing.tex)",
            "$(rootpaths //docs:tex_sources)",
        ],
        data = [
            name + "_timing.tex",
            "//docs:tex_sources",
            "//tools/figwidth",
        ],
        size = "small",
    )
