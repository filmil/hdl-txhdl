# SPDX-License-Identifier: Apache-2.0
"""Netlists read by `verilator --lint-only`, as a target of its own."""

_VERILATOR = "@rules_verilator//verilator:toolchain_type"

def _verilator_lint_impl(ctx):
    tools = ctx.toolchains[_VERILATOR]
    done = []
    for src in ctx.files.srcs:
        top = src.basename[:-len("." + src.extension)]
        out = ctx.actions.declare_file(top + ".lint")
        ctx.actions.run_shell(
            command = '"$1" --no-std --lint-only -Wwarn-UNDRIVEN ' +
                      '--top-module "$2" "$3" && touch "$4"',
            arguments = [tools.verilator.path, top, src.path, out.path],
            inputs = [src],
            tools = depset([tools.verilator], transitive = [tools.all_files]),
            outputs = [out],
            mnemonic = "VerilatorLint",
            progress_message = "Linting " + src.short_path,
        )
        done.append(out)
    return [DefaultInfo(files = depset(done))]

# Each file of `srcs` linted at the module of its own name. A warning is an
# error, so a target of this rule does not build on one. The warnings are
# those that Verilator gives by itself and the one for a net that nothing
# drives; the rest of `-Wall` is style, an unused input among it. It says
# nothing of a net with two `assign`s, with `-Wall` or without.
#
# A `verilator_cc_library` would not do: it has no files of its own, so
# nothing is run for it until a program is linked with it.
verilator_lint = rule(
    implementation = _verilator_lint_impl,
    attrs = {"srcs": attr.label_list(allow_files = [".v"])},
    toolchains = [_VERILATOR],
)
