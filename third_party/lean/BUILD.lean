# SPDX-License-Identifier: Apache-2.0
# The build file of the fetched Lean 4 release, `@lean4` in MODULE.bazel:
# the compiler, and the library and headers it reads at run time, which
# it finds at ../lib and ../include from itself.
package(default_visibility = ["//visibility:public"])

exports_files(["bin/lean"])

filegroup(
    name = "toolchain",
    srcs = glob(["bin/**", "lib/**", "include/**"]),
)

filegroup(
    name = "license",
    srcs = glob(["LICENSE*"]),
)
