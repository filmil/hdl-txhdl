#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Whether TxHDL's programs for the core build from a workspace that
# depends on TxHDL (issue 1001), and whether such a workspace proves its
# own units with TxHDL's formal_test (issue 2087): runs a Bazel of its
# own in tests/consumer, whose MODULE.bazel is what such a workspace
# writes, and analyses the targets that failed there. With --build it
# builds them, the bounded search's trace and its drawing included, and
# runs the workspace's two proofs: one must hold and one must fail in
# the solver. Continuous integration runs it without --build, after the
# build of the tree (issue 2101). That catches what stops these targets
# from being analysed in a dependent workspace, as a tag that only a
# patch made valid did. It does not catch a setting that is dropped
# there without an error: the rules_verilator override in MODULE.bazel
# is not applied from a dependent workspace either, and this still
# passes. The copies of tests/consumer/formal that TxHDL's own build
# runs resolve @txhdl to this tree, and so are not the proof from
# another repository. It fetches what TxHDL fetches, into an output
# base of its own, and a shared repository cache keeps that to what the
# build already fetched:
#
#   bazel run //tests:consumer_check            # analysis only
#   bazel run //tests:consumer_check -- --build # and the build
#
# Any other argument goes to that Bazel as it is, such as a shared
# `--repository_cache=DIR`, so that it fetches nothing it has already.
set -euo pipefail

cd "${BUILD_WORKSPACE_DIRECTORY:?run me with bazel run}/tests/consumer"
mode=(--nobuild)
flags=()
for a in "$@"; do
	if [[ "$a" == "--build" ]]; then
		mode=()
	else
		flags+=("$a")
	fi
done
targets=(
	@txhdl//zephyr:hello_world
	@txhdl//soc:demo
	@txhdl//docs:soc_scene
	//formal:all
)
bazel build "${mode[@]}" "${flags[@]}" "${targets[@]}"
if [[ ${#mode[@]} -eq 0 ]]; then
	bazel test "${flags[@]}" //formal:all
fi
echo "consumer_check: ${targets[*]} $([[ ${#mode[@]} -gt 0 ]] && echo analyse || echo build) from a dependent workspace"
