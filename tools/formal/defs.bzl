# SPDX-License-Identifier: Apache-2.0
"""A unit's checks proved, searched or covered with SymbiYosys.

`formal_test` runs SymbiYosys on the Verilog a `waveform()` wrote, in
one of its three modes, and passes when the run ends the way it is
expected to: a proof that holds, or a broken unit that fails.
`formal_run` is the same run as a build step, for a document that
includes the run's log and its trace. Both run formal.sh, which says
how the tools are found and what the modes mean (issue 581).

Every tool is named by a `Label`, so that it is TxHDL's whichever
repository calls the macro: a module that depends on TxHDL proves its
own units with TxHDL's SymbiYosys, Yosys and z3 (issue 2087). A string
label in a macro would be resolved in the caller's repository.
"""

load("//tools:quiet.bzl", "quiet_cmd")
load("@rules_shell//shell:sh_test.bzl", "sh_test")

_SBY = Label("//third_party/sby:sby")
_PYTHON = Label("@python_3_12_host//:python")
_FORMAL_SH = Label("//tools/formal:formal.sh")
_VCDCVT = Label("@multitool//tools/vcdcvt")
_SQLITE2DRAWTIMING = Label("@multitool//tools/sqlite2drawtiming")
_DT2TIKZ = Label("//tools/dt2tikz")
_FIGWIDTH = Label("//tools/figwidth")
_FIGWIDTH_CHECK = Label("//tools/figwidth:check.sh")

_TOOLS = [_SBY, _PYTHON]

_TREES = [
    Label("//third_party/yosys:tree"),
    Label("//third_party/z3:tree"),
]

def _args(verilog, top, mode, depth, expect):
    return [
        "$(rootpath %s)" % verilog,
        top,
        mode,
        str(depth),
        str(expect),
        "$(rootpath %s)" % _SBY,
        "$(rootpath %s)" % _PYTHON,
    ]

def formal_test(name, verilog, top, mode = "prove", depth = 20, expect = 0, **kwargs):
    """A SymbiYosys run that must end with the exit code `expect`.

    Args:
      name: the test's name.
      verilog: the Verilog file, such as a `waveform()`'s `NAME.v`.
      top: the module to prove, since the file holds every unit of
        the run.
      mode: `prove` for an unbounded proof by `abc pdr`, which needs no
        solver; `bmc` for a bounded search of `depth` steps with z3,
        which gives a counterexample; `cover` for a trace to each
        cover point.
      depth: the steps of a bounded run.
      expect: SymbiYosys's exit code, 0 for a pass and 2 for a
        failure; an UNKNOWN never passes.
      **kwargs: passed to sh_test.
    """
    sh_test(
        name = name,
        srcs = [_FORMAL_SH],
        args = _args(verilog, top, mode, depth, expect),
        data = [verilog] + _TOOLS + _TREES,
        size = kwargs.pop("size", "small"),
        **kwargs
    )

def formal_run(name, verilog, top, mode = "prove", depth = 20, expect = 0, **kwargs):
    """The same run as a build step: `NAME.log` is the run's log with
    its timings removed, and `NAME.vcd` the trace it wrote, empty when
    a run leaves none."""
    native.genrule(
        name = name,
        srcs = [verilog] + _TREES,
        outs = [name + ".log", name + ".vcd"],
        cmd = " ".join(
            ["$(location %s)" % _FORMAL_SH] +
            [
                "$(location %s)" % verilog,
                top,
                mode,
                str(depth),
                str(expect),
                "$(location %s)" % _SBY,
                "$(location %s)" % _PYTHON,
                "$(location %s.log)" % name,
                "$(location %s.vcd)" % name,
            ],
        ) + " > /dev/null",
        tools = [_FORMAL_SH] + _TOOLS,
        **kwargs
    )

def formal_trace(name, run, signals, width = None, until = None, tex_sources = "//docs:tex_sources"):
    """The trace a `formal_run` wrote, drawn as a timing diagram,
    `NAME_timing.tex`, through the same three tools a `waveform()`
    uses on a run's FST; a counterexample or the path to a cover point
    is a picture rather than a file, and `NAME_width_test` says that
    it fits its column of the document in `tex_sources`, which is the
    caller's: a string, resolved in the caller's repository."""
    native.genrule(
        name = name + "_db",
        srcs = [run + ".vcd"],
        outs = [name + ".db"],
        cmd = quiet_cmd("$(location %s) -logtostderr" % _VCDCVT +
              " -in $(location " + run + ".vcd) -format sqlite -out $@"),
        tools = [_VCDCVT],
    )
    native.genrule(
        name = name + "_dt",
        srcs = [name + ".db"],
        outs = [name + ".dt"],
        cmd = quiet_cmd("$(location %s) -logtostderr" % _SQLITE2DRAWTIMING +
              " -in $(location " + name + ".db) -ndots 1 " +
              " ".join(["-signal '" + s + "'" for s in signals]) + " > $@"),
        tools = [_SQLITE2DRAWTIMING],
    )
    order = ",".join([s.split("=>")[-1] for s in signals])
    cut = " --until %d" % until if until else ""
    if width:
        cut += " --width %s" % width
    native.genrule(
        name = name + "_timing",
        srcs = [name + ".dt"],
        outs = [name + "_timing.tex"],
        cmd = "$(location %s) $(location " % _DT2TIKZ + name + ".dt)" +
              " --order " + order + " --color" + cut + " > $@",
        tools = [_DT2TIKZ],
    )
    sh_test(
        name = name + "_width_test",
        srcs = [_FIGWIDTH_CHECK],
        args = [
            "$(rootpath %s)" % _FIGWIDTH,
            "$(rootpath " + name + "_timing.tex)",
            "$(rootpaths %s)" % tex_sources,
        ],
        data = [
            name + "_timing.tex",
            tex_sources,
            _FIGWIDTH,
        ],
        size = "small",
    )
