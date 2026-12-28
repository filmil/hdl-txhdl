#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# //tools/boards:load against a false server: ssh and scp that run here,
# in a home of the test's own. Each call makes a directory of its own
# there and leaves nothing behind, a call without --board stops before
# anything is uploaded when the table has two boards, and the board is
# chosen by name (HDL/txhdl#2254).
set -euo pipefail
t="${TEST_TMPDIR:?}"
home="$t/home"
bin="$t/bin"
mkdir -p "$home" "$bin"
cat >"$bin/ssh" <<'S'
#!/usr/bin/env bash
# ssh -o BatchMode=yes HOST CMD: CMD run here, in the false home.
while [[ "$1" == -o ]]; do shift 2; done
shift
echo "ssh $*" >>"$FAKE_LOG"
HOME="$FAKE_HOME" bash -c "$*"
S
cat >"$bin/scp" <<'S'
#!/usr/bin/env bash
# scp -q -o BatchMode=yes SRC HOST:DST: a copy here.
while [[ "$1" == -q || "$1" == -o ]]; do [[ "$1" == -o ]] && shift; shift; done
echo "scp $1 $2" >>"$FAKE_LOG"
cp "$1" "${2#*:}"
S
chmod +x "$bin/ssh" "$bin/scp"
table="$t/two.txt"
cat >"$table" <<'T'
name = a
dna = 0123456789abcdef
jtag_serial = 111
uart = /dev/serial/by-id/usb-a
ethernet = eth-a

name = b
dna = fedcba9876543210
jtag_serial = 222
uart = /dev/serial/by-id/usb-b
ethernet = eth-b
T
bit="$t/top.bit"
echo bits >"$bit"
export FAKE_LOG="$t/log" FAKE_HOME="$home" TXHDL_BOARDS_TABLE="$table"
export PATH="$bin:$PATH"
: >"$FAKE_LOG"

# Two boards and no --board: it stops with the names, before any upload.
if out=$("$LOAD" --server=server --bit="$bit" 2>&1); then
  echo "FAIL: a call without --board ran: $out"; exit 1
fi
grep -q "a, b" <<<"$out" || { echo "FAIL: no names: $out"; exit 1; }
[[ ! -s "$FAKE_LOG" ]] || { echo "FAIL: it reached the server"; cat "$FAKE_LOG"; exit 1; }

# Two calls with --board: each in its own directory, none left behind.
# The load itself stops there, since this machine has no such cable.
# Which refusal depends on the machine: no such cable where there is a
# USB tree, the tree unreadable where there is none, as in a container.
# Either is the board's tool refusing, with status 3.
for b in a b; do
  rc=0
  out=$("$LOAD" --server=server --board=$b --bit="$bit" 2>&1) || rc=$?
  [[ "$rc" == 3 ]] || { echo "FAIL: status $rc, not 3: $out"; exit 1; }
  grep -Eq "no attached JTAG cable has the serial number|/sys/bus/usb/devices: " <<<"$out" || {
    echo "FAIL: the board's tool did not refuse: $out"; exit 1
  }
done
# The directories made, by name; the template mktemp was given is not
# one of them.
dirs=$(grep -o "txhdl_boards\.[A-Za-z0-9]*" "$FAKE_LOG" | grep -v "\.XXXXXX$" |
  sort -u | wc -l)
[[ "$dirs" == 2 ]] || { echo "FAIL: $dirs directories for two calls"; cat "$FAKE_LOG"; exit 1; }
left=$(find "$home" -mindepth 1 | wc -l)
[[ "$left" == 0 ]] || { echo "FAIL: left on the server:"; find "$home"; exit 1; }
grep -q -- "--board=b top.bit" "$FAKE_LOG" || { echo "FAIL: board b not named"; cat "$FAKE_LOG"; exit 1; }
echo ok
