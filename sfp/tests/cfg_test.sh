#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# The pinned OpenOCD reads the cable's configuration and the commands, up to
# where it would open the cable, and refuses to go on without the cable's
# serial number, since two boards have cables of one name.
set -euo pipefail
for serial in 'set NOTHING ""' 'set JTAG_SERIAL ""'; do
  if log=$("$OPENOCD" -c "$serial" -f "$CFG" -c shutdown 2>&1); then
    echo "$log"
    echo "FAIL: $CFG ran after: $serial"
    exit 1
  fi
  grep -q "Error: set JTAG_SERIAL to the board's cable" <<<"$log" || {
    echo "$log"
    echo "FAIL: $CFG did not say that JTAG_SERIAL is missing"
    exit 1
  }
done
log=$("$OPENOCD" -c "set JTAG_SERIAL 1" -f "$CFG" -f "$COMMANDS" \
  -c 'foreach c {open status wait set clear restart spoil spoilt measure} {
        if {[info commands sfp_$c] eq ""} { error "no sfp_$c" }
      }
      echo "all commands"; shutdown' 2>&1) || {
  echo "$log"
  echo "FAIL: OpenOCD refused $CFG or $COMMANDS"
  exit 1
}
grep -q "^all commands$" <<<"$log" || {
  echo "$log"
  echo "FAIL: OpenOCD did not come to the end"
  exit 1
}
echo "ok: $CFG and $COMMANDS"
