#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# read.sh with stand-in readers, one case each: a text with a control
# character, a backslash and a group not read; the lines of the old
# code; a reader that wrote nothing; a reader that fails.
#
#   read_test.sh READ_SH
set -uo pipefail
read_sh=$(realpath "$1")
tmp=${TEST_TMPDIR:-$(mktemp -d)}
fails=0
fail() { echo "FAIL: $*"; fails=$((fails + 1)); }

# A stand-in reader: runs BODY with OUT as $1, after making OUT.
stand_in() {
  local f=$tmp/$1.sh
  printf '#!/bin/bash\nmkdir -p "$2"\nout=$2\n%s\n' "$2" > "$f"
  chmod +x "$f"
  echo "$f"
}

# Runs read.sh with READER into a new OUT; sets got and rc.
run() {
  local out=$tmp/out-$1
  got=$(bash "$read_sh" "$2" "$tmp/pics" "$out" "$tmp/times" 2>&1)
  rc=$?
}

# 1. A text of two groups of 4 bytes: the first read, "A\b\\\n" as
# bytes, the second not read.
r=$(stand_in text 'printf "A\x07\\\\\n\0\0\0\0" > "$out/text1.bin"
printf "0 read\n1 missing\n" > "$out/text1.places"')
run text "$r"
[ "$rc" -eq 0 ] || fail "text: exit code $rc"
want='A\x07\x5c\x0a\??\??\??\??'
grep -qxF "$want" <<< "$got" || fail "text: no line $want in: $got"
grep -qF "text 1: 8 bytes, 1 of 2 groups read:" <<< "$got" || fail "text: no heading in: $got"
[ "$(od -An -tx1 "$tmp/out-text/text1.bin" | tr -d ' \n')" = 41075c0a00000000 ] \
  || fail "text: the file was changed"

# 2. The old code's lines: printed, a line end escaped.
r=$(stand_in lines 'printf "L2 0aL2 0b\n" > "$out/line2.bin"')
run lines "$r"
[ "$rc" -eq 0 ] || fail "lines: exit code $rc"
grep -qxF 'LED 2 said: L2 0aL2 0b\x0a' <<< "$got" || fail "lines: not printed in: $got"

# 3. A reader that wrote nothing: an error.
r=$(stand_in nothing ':')
run nothing "$r"
[ "$rc" -eq 1 ] || fail "nothing: exit code $rc, not 1"
grep -qF "nothing was read" <<< "$got" || fail "nothing: no message in: $got"

# 4. A reader that fails: its code, and nothing printed after it.
r=$(stand_in failing 'printf "x" > "$out/text0.bin"; exit 3')
run failing "$r"
[ "$rc" -eq 3 ] || fail "failing: exit code $rc, not 3"
grep -qF "text 0" <<< "$got" && fail "failing: printed a text: $got"

[ "$fails" -eq 0 ] && echo "PASS: 4 cases"
exit "$fails"
