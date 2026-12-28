#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Loads a bitstream into one board on the board server, after checking
# that the cable reaches that board (HDL/txhdl#2254): uploads `boards`,
# the table and the bitstream, and runs `boards load` there, which opens
# the cable by its serial number, reads the FPGA's DNA, and loads only if
# it agrees with the table.
#
#   bazel run //tools/boards:load -- [--server=HOST] [--board=NAME] --bit=FILE
#   bazel run //tools/boards:dna -- [--server=HOST] [--board=NAME]
#
# :dna is this script with --dna: the first read of a board's DNA, which
# prints the line for the table and loads nothing.
#
# TXHDL_BOARDS_TABLE names another table, for the tests.
#
# The server is TXHDL_BOARD_SERVER from the environment, which .bazelrc
# sets for `bazel run`, unless --server says otherwise. --board may be
# left out only while the table has one board.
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
board=""
bit=""
mode=load
for a in "$@"; do
  case "$a" in
    --server=*) server="${a#*=}" ;;
    --board=*) board="${a#*=}" ;;
    --dna) mode=dna ;;
    --bit=*)
      bit="${a#*=}"
      [[ "$bit" == /* ]] || bit="${BUILD_WORKING_DIRECTORY:-$PWD}/$bit"
      ;;
    *) echo "unknown argument: $a" >&2; exit 2 ;;
  esac
done
[[ -n "$server" ]] || {
  echo "--server=HOST is required, or TXHDL_BOARD_SERVER in the environment" >&2
  exit 2
}
[[ "$mode" == dna || -f "$bit" ]] || {
  echo "--bit=FILE: the bitstream to load" >&2
  exit 2
}
bin="$(rlocation txhdl/tools/boards/boards)"
table="${TXHDL_BOARDS_TABLE:-$(rlocation txhdl/tools/boards/boards.txt)}"
# The board is chosen here, before anything is uploaded, so that a call
# without --board and two boards stops at once, with the names.
board="$("$bin" --table="$table" get ${board:+"--board=$board"} name)"
# A directory of this call's own on the server, so that two loads at
# once cannot swap their bitstreams between the check and the load; it
# is removed at the end, whatever happens.
dir="$(ssh -o BatchMode=yes "$server" 'mktemp -d "$HOME/txhdl_boards.XXXXXX"')"
[[ "$dir" == /*/txhdl_boards.* ]] || {
  echo "load: no directory made on $server: $dir" >&2
  exit 1
}
cleanup() { ssh -o BatchMode=yes "$server" "rm -rf '$dir'" || true; }
trap cleanup EXIT
scp -q -o BatchMode=yes "$bin" "$server:$dir/boards"
scp -q -o BatchMode=yes "$table" "$server:$dir/boards.txt"
if [[ "$mode" == dna ]]; then
  what="dna --board=$board"
else
  scp -q -o BatchMode=yes "$bit" "$server:$dir/top.bit"
  what="load --board=$board top.bit"
fi
# The board's name is letters, digits, - and _ only, as the table
# requires, so it needs no quoting here.
ssh -o BatchMode=yes "$server" \
  "cd '$dir' && timeout --signal=TERM --kill-after=5 600 ./boards --table=boards.txt \
     --openocd=openocd $what"
