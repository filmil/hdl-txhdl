# SPDX-License-Identifier: Apache-2.0
"""A Lean file elaborated by the pinned Lean 4 release.

`lean_check` runs Lean 4.36.0, the official release for Linux x86-64
that //third_party/lean pins by checksum, on each of its files, and
passes when Lean accepts every one and prints nothing: an error, `sorry`
and a warning each fail it (issue 2105). A test given no file fails.
`rejects` names files that must fail instead, each with the message
Lean must print, which is how //tools/lean checks the check: a Lean
that cannot run fails the good file and prints none of the messages.
A message of several parts joined by " && " requires every part, so a
planted copy can be held to failing by `decide` on the statement it
names.

One test takes many files, so that the release's files are in one
test's runfiles rather than in each. The run needs no network and, of
the host, only its shell, its dynamic loader and its C library: Lean
finds its own libraries and `Init` beside itself, and the script clears
`LEAN_PATH`, `LEAN_SYSROOT` and `LEAN_SRC_PATH` first. Elaborating needs
no C compiler.

Every tool is named by a `Label`, so that it is TxHDL's whichever
repository calls the macro, as in //tools/formal.
"""

load("@rules_shell//shell:sh_test.bzl", "sh_test")

_CHECK_SH = Label("//tools/lean:check.sh")
_LEAN = Label("//third_party/lean:lean")
_TOOLCHAIN = Label("//third_party/lean:toolchain")

def lean_check(name, srcs, rejects = {}, **kwargs):
    """A test that Lean accepts `srcs` and rejects each of `rejects`.

    Args:
      name: the test's name.
      srcs: the Lean files that must elaborate, each on its own; at
        least one.
      rejects: a dict from a Lean file that must fail to the message
        Lean must print for it.
      **kwargs: passed to sh_test.
    """
    args = ["$(rootpath %s)" % _LEAN, "--accept"]
    args += ["$(rootpaths %s)" % s for s in srcs]
    for f, msg in rejects.items():
        args += ["--reject", "'%s'" % msg, "$(rootpath %s)" % f]
    sh_test(
        name = name,
        srcs = [_CHECK_SH],
        args = args,
        data = srcs + list(rejects.keys()) + [_LEAN, _TOOLCHAIN],
        # The pinned release is the Linux x86-64 build.
        target_compatible_with = [
            "@platforms//os:linux",
            "@platforms//cpu:x86_64",
        ],
        **kwargs
    )
