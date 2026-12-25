#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
#
# The netlist Yosys reads from a unit's Verilog, as RTLIL text, for
# netlist_lean (issue 2106). The pinned Yosys reads the Verilog the
# writer printed, finds the top, turns every process into cells
# without optimising them, flattens, drops what nothing reads and
# writes the module: a word-level netlist whose wires keep the names
# the writer gave them. No synthesis is run, and the `ifdef FORMAL`
# blocks are not read.
#
#   rtlil.sh [--gates] [--param NAME=VALUE] VERILOG TOP OUT
#   (the options in either order, before the three arguments)
#
# Without `--gates`, runs `proc -noopt; flatten; opt_clean` for a
# word-level netlist. With `--gates`, runs `synth -top TOP; techmap;
# opt_clean` to lower to Yosys internal gate cells. With `--param`, the
# top's parameter is set to the value, as `chparam` does, before either:
# the channel module of the netlist, which has the width of its data as a
# parameter, is read at two widths so (issue 2112).
set -euo pipefail

gates=0
pname=""
pvalue=""
# The options come first, in either order: `--gates`, and `--param` with a
# name and a value, both non-empty.
while [ $# -gt 0 ]; do
  case "$1" in
    --gates)
      gates=1
      shift
      ;;
    --param)
      case "${2:-}" in
        ?*=?*) ;;
        *)
          echo "rtlil.sh: --param takes NAME=VALUE, both non-empty: '${2:-}'" >&2
          exit 2
          ;;
      esac
      pname=${2%%=*} pvalue=${2#*=}
      shift 2
      ;;
    --*)
      echo "rtlil.sh: no option $1" >&2
      exit 2
      ;;
    *) break ;;
  esac
done
if [ $# -ne 3 ]; then
  echo "rtlil.sh: want VERILOG TOP OUT after the options, got $# arguments" >&2
  exit 2
fi
verilog=$1 top=$2 out=$3
chparam=""
[ -z "$pname" ] || chparam="chparam -set $pname $pvalue $top ; "
root=$PWD

# The Debian tree of Yosys, found by a file it holds: under the runfiles
# of a test, or under the execroot of a build action, as formal.sh does.
marker=/tree/usr/bin/yosys
found=""
for base in "${RUNFILES_DIR:-}" "$root/../.." "$root"; do
  [ -n "$base" ] || continue
  found=$(find -L "$base" -path "*$marker" -print -quit 2>/dev/null || true)
  [ -n "$found" ] && break
done
[ -n "$found" ] || {
  echo "no $marker under the runfiles or the execroot" >&2
  exit 1
}
tree=${found%"$marker"}/tree
export LD_LIBRARY_PATH=$tree/usr/lib/x86_64-linux-gnu:$tree/lib/x86_64-linux-gnu
# A directory of its own, removed on the way out: the genrule has no
# TEST_TMPDIR, and a leaked one is a directory per build. A test has one,
# which Bazel removes, so none is made there.
if [ -n "${TEST_TMPDIR:-}" ]; then
  work=$TEST_TMPDIR/rtlil_$$
  mkdir -p "$work"
else
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
fi
export HOME=$work
cp "$verilog" "$work/$top.v"
cd "$work"
if [ "$gates" -eq 1 ]; then
  script="read_verilog -sv $top.v; ${chparam}synth -top $top; techmap; opt_clean; write_rtlil $top.il"
else
  script="read_verilog -sv $top.v; ${chparam}hierarchy -top $top; proc -noopt; flatten; opt_clean; write_rtlil $top.il"
fi
"$tree/usr/bin/yosys" -q -p "$script" > yosys.log 2>&1 || {
  cat yosys.log >&2
  exit 1
}
case $out in
  /*) cp "$top.il" "$out" ;;
  *) cp "$top.il" "$root/$out" ;;
esac
