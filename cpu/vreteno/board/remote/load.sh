#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Sends a program to the loader in the board's boot memory, from the
# machine .bazelrc names in TXHDL_BOARD_SERVER: uploads the sender and
# the image and runs the sender there over ssh, under a timeout.
#
# --seconds is how long to watch the program after it is loaded. The
# transfer is not counted in it: the sender waits at most two seconds
# for each word's acknowledgement, so it bounds the silence itself, and
# the timeout here allows that for every word, so a transfer that keeps
# moving is never cut short however large the image (HDL/txhdl#784). A
# transfer that does stop says at which word, and this fails with it.
#
#   load [--server=HOST] [--board=NAME] [--port=PATH] [--baud=115200]
#        [--address=0x40000000] [--seconds=30] [--reset] [--stamp] --image=PATH
#
# The port is the board's serial port from //tools/boards, by
# /dev/serial/by-id. --board names the board, and must when the table
# has more than one. --port alone names a port and needs no table; with
# --board it must be that board's port.
#
# With --reset the sender first holds the serial line low for 30 ms, a
# zero byte at 300 baud, which the board's top turns into a reset of
# the core, so the loader is back whatever program had the core, and no
# reprogram is needed.
#
# With --stamp every line starts with the board server's UTC time,
# taken as the line's first byte is read there, in the form the nightly
# reads, `15:04:05.000Z `. Stamped here, after ssh and the network, a
# stall on the way would read as one in the board (HDL/txhdl#2046).
set -euo pipefail

# --- begin runfiles.bash initialization v3 ---
f=bazel_tools/tools/bash/runfiles/runfiles.bash
# shellcheck disable=SC1090
source "${RUNFILES_DIR:-/dev/null}/$f" 2>/dev/null || \
  source "$(grep -sm1 "^$f " "${RUNFILES_MANIFEST_FILE:-/dev/null}" | cut -f2- -d' ')" 2>/dev/null || \
  source "$0.runfiles/$f" 2>/dev/null || \
  source "$(grep -sm1 "^$f " "$0.runfiles_manifest" | cut -f2- -d' ')" 2>/dev/null || \
  source "$(grep -sm1 "^$f " "$0.exe.runfiles_manifest" | cut -f2- -d' ')" 2>/dev/null || \
  { echo>&2 "ERROR: cannot find $f"; exit 1; }; f=
# --- end runfiles.bash initialization v3 ---

server="${TXHDL_BOARD_SERVER:-}"
port=""
board=""
baud=115200
address=0x40000000
seconds=30
image=""
reset=""
stamp=""
for a in "$@"; do
  case "$a" in
    --server=*) server="${a#*=}" ;;
    --port=*) port="${a#*=}" ;;
    --board=*) board="${a#*=}" ;;
    --baud=*) baud="${a#*=}" ;;
    --address=*) address="${a#*=}" ;;
    --seconds=*) seconds="${a#*=}" ;;
    --image=*) image="${a#*=}" ;;
    --reset) reset="reset" ;;
    --stamp) stamp="stamp" ;;
    *) echo "unknown argument: $a" >&2; exit 2 ;;
  esac
done
# The board, from //tools/boards: the one named by --board, or the only
# one of the table; with two boards and no --board this stops, with the
# names (HDL/txhdl#2254). TXHDL_BOARDS_TABLE names another table, for
# the tests.
boards_bin="$(rlocation txhdl/tools/boards/boards)"
boards_txt="${TXHDL_BOARDS_TABLE:-$(rlocation txhdl/tools/boards/boards.txt)}"
board_get() {
  "$boards_bin" --table="$boards_txt" get ${board:+"--board=$board"} "$1"
}
# --port alone needs no table. With --board too, the two must agree.
if [[ -z "$port" || -n "$board" ]]; then
  board="$(board_get name)"
  uart="$(board_get uart)"
  if [[ -n "$port" && "$port" != "$uart" ]]; then
    echo "--port=$port is not the serial port of $board, $uart" >&2
    exit 2
  fi
  port="$uart"
fi
[[ -n "$server" ]] || {
  echo "--server=HOST is required, or TXHDL_BOARD_SERVER in the environment" >&2
  exit 2
}
[[ -n "$image" ]] || { echo "--image=PATH is required" >&2; exit 2; }

sender="$(rlocation txhdl/cpu/vreteno/board/remote/load_bin_/load_bin)"
[[ -e "$sender" ]] || {
  echo "load: load_bin_/load_bin is not in the runfiles" >&2
  exit 1
}
dir='~/txhdl_load'
ssh -o BatchMode=yes "$server" "mkdir -p $dir && rm -f $dir/load $dir/image.bin"
scp -q -o BatchMode=yes "$sender" "$server:$dir/load"
scp -q -o BatchMode=yes "$image" "$server:$dir/image.bin"
# The sender's own bounds: two seconds per word at the most, then the
# seconds given. The twenty are for the reset and the greeting.
words=$(( ($(stat -c %s "$image") + 3) / 4 ))
limit=$((seconds + 20 + 2 * words))
status=0
ssh -o BatchMode=yes "$server" \
  "timeout --signal=TERM --kill-after=5 $limit $dir/load '$port' '$baud' '$address' $dir/image.bin '$seconds' $reset $stamp" \
  || status=$?
if (( status != 0 )); then
  echo "load: the sender stopped with status $status" >&2
  exit "$status"
fi
