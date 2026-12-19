# SPDX-License-Identifier: Apache-2.0
# The build file of the fetched Lean 4 release for Linux x86-64, `@lean4`
# in MODULE.bazel (issue 2105).
package(default_visibility = ["//visibility:public"])

exports_files([
    "LICENSE",
    "LICENSES",
    "bin/lean",
])

# What elaborating a file with no imports reads: the compiler, the four
# shared libraries it is linked against, which it finds at ../lib/lean
# from itself, and `Init`, which every Lean file imports. The rest of the
# release is left out of every test's runfiles: the bundled clang, lld
# and LLVM, `leanc`, `lake` and the other tools under bin, the C headers,
# the static libraries, and the `Lean`, `Lake` and `Std` libraries, which
# a file needs only when it imports them.
filegroup(
    name = "toolchain",
    srcs = glob(
        [
            "bin/lean",
            "lib/lean/libInit_shared.so",
            "lib/lean/libleanshared.so",
            "lib/lean/libleanshared_1.so",
            "lib/lean/libleanshared_2.so",
            "lib/lean/Init.*",
            "lib/lean/Init/**",
        ],
        allow_empty = False,
    ),
)
