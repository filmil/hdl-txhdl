#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# The board's OpenOCD configuration is read by the pinned OpenOCD, up to
# the point where it would open the cable: every command in it exists and
# takes what it is given, and the tunnel is selected (#895). Opening the
# cable is the board's part, in docs/board-checks.md section 4.
set -euo pipefail
# Without the cable's serial number the file stops at once (#2254).
if none=$("$OPENOCD" -f "$CFG" -c shutdown 2>&1); then
  echo "$none"
  echo "FAIL: $CFG ran without JTAG_SERIAL"
  exit 1
fi
grep -q "set JTAG_SERIAL" <<<"$none" || {
  echo "$none"
  echo "FAIL: $CFG did not say that JTAG_SERIAL is missing"
  exit 1
}
# Nor with an empty one, which a command that failed leaves behind.
if none=$("$OPENOCD" -c 'set JTAG_SERIAL ""' -f "$CFG" -c shutdown 2>&1); then
  echo "$none"
  echo "FAIL: $CFG ran with an empty JTAG_SERIAL"
  exit 1
fi
log=$("$OPENOCD" -c "set JTAG_SERIAL 210251130202" -f "$CFG" -c shutdown 2>&1) || {
  echo "$log"
  echo "FAIL: OpenOCD refused $CFG"
  exit 1
}
grep -q "Bscan Tunnel Selected" <<<"$log" || {
  echo "$log"
  echo "FAIL: the BSCAN tunnel was not selected"
  exit 1
}
echo "ok: $CFG"
