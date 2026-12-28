#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# --board and --port of the serial script on a table of two boards, with
# a false ssh and scp that only note what would run (HDL/txhdl#2254):
# no --board stops with the names; --board takes that board's port;
# --port alone needs no table; --board and --port that disagree stop.
set -euo pipefail
t="${TEST_TMPDIR:?}"
mkdir -p "$t/bin"
cat >"$t/bin/ssh" <<'S'
#!/usr/bin/env bash
echo "ssh $*" >>"$FAKE_LOG"
S
cp "$t/bin/ssh" "$t/bin/scp"
chmod +x "$t/bin/ssh" "$t/bin/scp"
cat >"$t/two.txt" <<'T'
name = a
dna = unknown
jtag_serial = 111
uart = /dev/serial/by-id/usb-a
ethernet = eth-a

name = b
dna = unknown
jtag_serial = 222
uart = /dev/serial/by-id/usb-b
ethernet = eth-b
T
export PATH="$t/bin:$PATH" FAKE_LOG="$t/log" TXHDL_BOARDS_TABLE="$t/two.txt"
run() { : >"$FAKE_LOG"; "$SERIAL" --server=server --seconds=1 "$@"; }

if out=$(run 2>&1); then echo "FAIL: ran without --board"; exit 1; fi
grep -q "a, b" <<<"$out" || { echo "FAIL: no names: $out"; exit 1; }

run --board=b
grep -q "/dev/serial/by-id/usb-b" "$FAKE_LOG" || { echo "FAIL: not b's port"; cat "$FAKE_LOG"; exit 1; }

run --port=/dev/ttyACM7
grep -q "/dev/ttyACM7" "$FAKE_LOG" || { echo "FAIL: --port not used"; cat "$FAKE_LOG"; exit 1; }

if out=$(run --board=a --port=/dev/serial/by-id/usb-b 2>&1); then
  echo "FAIL: --board and --port that disagree ran"; exit 1
fi
grep -q "is not the serial port of a" <<<"$out" || { echo "FAIL: $out"; exit 1; }
run --board=a --port=/dev/serial/by-id/usb-a
echo ok
