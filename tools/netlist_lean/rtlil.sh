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
#   rtlil.sh VERILOG TOP OUT
set -euo pipefail

verilog=$1 top=$2 out=$3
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
work=${TEST_TMPDIR:-$(mktemp -d)}/rtlil_$$
mkdir -p "$work"
export HOME=$work
cp "$verilog" "$work/$top.v"
cd "$work"
"$tree/usr/bin/yosys" -q -p "read_verilog -sv $top.v; hierarchy -top $top; proc -noopt; flatten; opt_clean; write_rtlil $top.il" > yosys.log 2>&1 || {
  cat yosys.log >&2
  exit 1
}
cp "$top.il" "$root/$out"
