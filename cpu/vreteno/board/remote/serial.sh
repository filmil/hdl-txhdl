#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Watches the board's serial port on the machine it is attached to,
# for a while, printing what comes, and types a reply once the board
# has said a line; the watcher, one static binary, is uploaded and
# runs there over ssh, under a timeout that frees the port whatever
# happens here.
#
#   serial [--server=HOST] [--board=NAME] [--port=PATH] [--baud=115200]
#          [--seconds=30] [--reply=]
#
# The port is the board's serial port from //tools/boards, by
# /dev/serial/by-id. --board names the board, and must when the table
# has more than one. --port alone names a port and needs no table; with
# --board it must be that board's port.
#
# The server is TXHDL_BOARD_SERVER from the environment, which .bazelrc
# sets for `bazel run`, unless --server says otherwise.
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
seconds=30
reply=""
for a in "$@"; do
  case "$a" in
    --server=*) server="${a#*=}" ;;
    --port=*) port="${a#*=}" ;;
    --board=*) board="${a#*=}" ;;
    --baud=*) baud="${a#*=}" ;;
    --seconds=*) seconds="${a#*=}" ;;
    --reply=*) reply="${a#*=}" ;;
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
watcher="$(rlocation txhdl/cpu/vreteno/board/remote/serial_bin_/serial_bin)"
[[ -e "$watcher" ]] || {
  echo "serial: serial_bin_/serial_bin is not in the runfiles" >&2
  exit 1
}
dir='~/txhdl_hw_server'
# The last upload is read-only, as the build made it; it goes first.
ssh -o BatchMode=yes "$server" "mkdir -p $dir && rm -f $dir/serial"
scp -q -o BatchMode=yes "$watcher" "$server:$dir/serial"
ssh -o BatchMode=yes "$server" \
  "timeout --signal=TERM --kill-after=5 $((seconds + 10)) $dir/serial '$port' '$baud' '$seconds' '$reply'"
