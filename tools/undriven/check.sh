#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# No netlist of a board has an output that is held at 0 because nothing in its
# unit drives it (issue 2231): for a board that is more likely a driver that
# the lowering lost than one that was never meant.
#   check.sh EXAMPLE NETLIST...
# EXAMPLE is a netlist that does have one, so that the search is known to find
# what the writer writes.
note="nothing in this unit drives it"
example=$1
shift
if ! grep -q "$note" "$example"; then
  echo "$example has no '$note': the note has other words now"
  exit 1
fi
[ $# -gt 0 ] || { echo "no netlists given"; exit 1; }
bad=0
for v in "$@"; do
  if [ ! -s "$v" ]; then
    echo "$v is empty or missing"
    bad=1
  elif grep -n "$note" "$v"; then
    echo "$v: these outputs have no driver. If the source drives them, the"
    echo "lowering has lost it, which is a bug to file (issue 2231)."
    bad=1
  fi
done
exit $bad
