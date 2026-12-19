# SPDX-License-Identifier: Apache-2.0
"""A Lean file elaborated by the pinned Lean 4 release.

`lean_check` runs Lean 4.36.0, the official release that
//third_party/lean pins by checksum, on each of its files, and passes
when Lean accepts every one and prints nothing: an error, `sorry` and a
warning each fail it (issue 2105). With `reject = True` it passes only
when every file fails, which is how //tools/lean checks the check.
One test takes many files because the release is thousands of files,
which each test's runfiles would hold again. The run
needs no network and no tool from the host but its shell and C
library: Lean finds its own library beside itself in the fetched
release. Lean elaborates without a C compiler; only compiling Lean to
an executable would need one, and nothing here does.

Every tool is named by a `Label`, so that it is TxHDL's whichever
repository calls the macro, as in //tools/formal.
"""

load("@rules_shell//shell:sh_test.bzl", "sh_test")

_CHECK_SH = Label("//tools/lean:check.sh")
_LEAN = Label("//third_party/lean:lean")
_TOOLCHAIN = Label("//third_party/lean:toolchain")

def lean_check(name, srcs, reject = False, **kwargs):
    """A test that Lean accepts every file of `srcs`, or rejects each.

    Args:
      name: the test's name.
      srcs: the Lean files, each elaborated on its own.
      reject: when True, the test passes only if every file fails.
      **kwargs: passed to sh_test.
    """
    sh_test(
        name = name,
        srcs = [_CHECK_SH],
        args = (["--reject"] if reject else []) +
               ["$(rootpath %s)" % _LEAN] +
               ["$(rootpaths %s)" % s for s in srcs],
        data = srcs + [_LEAN, _TOOLCHAIN],
        # The pinned release is the Linux x86-64 build.
        target_compatible_with = [
            "@platforms//os:linux",
            "@platforms//cpu:x86_64",
        ],
        **kwargs
    )
