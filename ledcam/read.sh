#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# The reader on a video's pictures, then what it read, as text on the
# terminal (issues 2247 and 2282; ledcam/VIDEO.md).
#
#   read.sh READER PICS OUT TIMES
#
# READER is //tools/ledcam, run as `READER PICS OUT --times TIMES`. If it
# fails, its exit code is this script's, and nothing is printed after
# it. Then each text the reader wrote, OUT/text<n>.bin for n of 0 to 3,
# is printed with which of its groups were read (OUT/text<n>.places);
# where there is no text, a board of the old code has lines instead,
# OUT/line<k>.bin, and those are printed. A reader that wrote neither has
# read nothing, and that is an error.
#
# The bytes come from a video and go to a terminal, so only printable
# ASCII is printed as it is: every other byte, line ends and the
# backslash too, is printed as \xNN, and a byte of a group not read as
# \??, which no byte is printed as. The bytes as read stay in the files.
set -uo pipefail
[ $# -eq 4 ] || { echo "usage: read.sh READER PICS OUT TIMES" >&2; exit 2; }
reader=$1; pics=$2; out=$3; times=$4
"$reader" "$pics" "$out" --times "$times"
rc=$?
[ "$rc" -eq 0 ] || { echo "the reader failed, exit code $rc" >&2; exit "$rc"; }

# The bytes of FILE on one line, as said above; MISSING lists the bytes
# not read, one place a line, counted from 0.
show() {
  od -An -v -tu1 "$1" | tr -s ' \n' '\n\n' | grep -v '^$' \
    | awk -v missing="${2:-/dev/null}" '
        BEGIN { while ((getline p < missing) > 0) gone[p] = 1 }
        {
          if (NR - 1 in gone) printf "\\??"
          else if ($1 >= 32 && $1 <= 126 && $1 != 92) printf "%c", $1 + 0
          else printf "\\x%02x", $1
        }
        END { printf "\n" }'
}

# The key to what is printed, once, before the first text or line.
key() {
  [ "$shown" -eq 1 ] && return
  echo "printed: printable ASCII as it is, \\xNN any other byte (\\x5c is a backslash), \\?? a byte not read"
  shown=1
}

shown=0
for n in 0 1 2 3; do
  f=$out/text$n.bin
  [ -f "$f" ] || continue
  key
  places=$out/text$n.places
  size=$(wc -c < "$f")
  groups=0
  [ -f "$places" ] && groups=$(wc -l < "$places")
  missing=$(mktemp)
  if [ "$groups" -gt 0 ]; then
    each=$(( size / groups ))
    awk -v each="$each" '$2 != "read" { for (i = 0; i < each; i++) print $1 * each + i }' \
      "$places" > "$missing"
    read_groups=$(grep -c ' read$' "$places")
    echo "text $n: $size bytes, $read_groups of $groups groups read:"
  else
    echo "text $n: $size bytes, no places file: shown as read:"
  fi
  show "$f" "$missing"
  rm -f "$missing"
done
if [ "$shown" -eq 0 ]; then
  for k in 0 1 2 3; do
    f=$out/line$k.bin
    [ -f "$f" ] || continue
    key
    printf 'LED %s said: ' "$k"
    head -c 400 "$f" | show /dev/stdin
  done
fi
[ "$shown" -eq 1 ] || { echo "the reader wrote no text and no line: nothing was read" >&2; exit 1; }
