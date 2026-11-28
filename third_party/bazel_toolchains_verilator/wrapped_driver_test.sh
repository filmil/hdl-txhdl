#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The wrapped Verilator driver loads the libatomic.so.1 shipped beside it
# (issues 2078 and 2096), not the host's. That a --version
# answers is not enough: on a host that has libatomic.so.1 it answers
# with or without the shipped copy. So the test checks that
# lib/libatomic.so.1 is beside the driver, and reads the loader's own
# trace (LD_DEBUG=libs) for the file it initialized, with LD_LIBRARY_PATH
# unset, set to a directory that has no libatomic, and set to a directory
# with another copy of it, which the shipped one must still come before.
set -euo pipefail
driver="$1"
shipped="$(dirname -- "$driver")/lib/libatomic.so.1"
if [ ! -e "$shipped" ]; then
    echo "FAIL: no lib/libatomic.so.1 beside $driver: the libatomic tag attribute or the patch is lost"
    exit 1
fi
want="$(readlink -f -- "$shipped")"
# Another libatomic.so.1 for the loader to find: a copy under a path of
# its own. Ahead of the wrapper's directory it would be taken, so it
# shows that the wrapper puts its directory first.
other="$(mktemp -d "${TEST_TMPDIR:-/tmp}/other-libatomic.XXXXXX")"
cp -L -- "$shipped" "$other/libatomic.so.1"

# What of an output says what went wrong; the whole trace is long.
telling() {
    local lines
    lines="$(grep -E 'libatomic|[Ee]rror|^verilator:' <<<"$1" || true)"
    printf '%s\n' "${lines:-(no line of the output names libatomic or an error)}"
}

fail=0
for path in "" "/nonexistent" "$other"; do
    case "$path" in
    "") label="unset" ;;
    "$other") label="another libatomic.so.1 first" ;;
    *) label="$path" ;;
    esac
    # LD_DEBUG_OUTPUT would send the loader's trace to a file instead.
    if [ -z "$path" ]; then
        set -- env -u LD_LIBRARY_PATH -u LD_DEBUG_OUTPUT LD_DEBUG=libs
    else
        set -- env -u LD_DEBUG_OUTPUT LD_LIBRARY_PATH="$path" LD_DEBUG=libs
    fi
    out="$("$@" "$driver" --version 2>&1)" || { echo "FAIL ($label): the driver failed:"; telling "$out"; fail=1; continue; }
    if ! grep -q '^Verilator ' <<<"$out"; then
        echo "FAIL ($label): no version:"
        telling "$out"
        fail=1
        continue
    fi
    # Every process of the driver that initializes the library is looked
    # at, not only the first.
    loaded="$(sed -n 's/.*calling init: \(.*\/libatomic\.so\.1\)$/\1/p' <<<"$out")"
    if [ -z "$loaded" ]; then
        echo "FAIL ($label): the loader's trace names no libatomic.so.1 it initialized:"
        telling "$out"
        fail=1
        continue
    fi
    times=0
    wrong=0
    while IFS= read -r file; do
        times=$((times + 1))
        if [ "$(readlink -f -- "$file")" != "$want" ]; then
            echo "FAIL ($label): the loader took $file, not the shipped $shipped"
            wrong=1
        fi
    done <<<"$loaded"
    if [ "$wrong" = 1 ]; then
        telling "$out"
        fail=1
    else
        echo "ok ($label): $(grep '^Verilator ' <<<"$out"); the shipped libatomic.so.1 in each of $times initializations"
    fi
done
exit "$fail"
