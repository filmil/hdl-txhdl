#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The prebuilt Verilator driver asks the host for the C library, the
# maths library and the loader, and for nothing else (issues 2078 and
# 2101): bazel_toolchains_verilator links the C++ runtime and libatomic
# into it since 0.1.1. A simulation that runs does not show it, since a
# host that has libatomic.so.1 and libstdc++.so.6 runs the older driver
# too; the dynamic section does. It is read first, so that a failing
# readelf fails the test; only its (NEEDED) entries are looked at; and
# at least one is required, so that an empty read does not pass.
#
# A (NEEDED) line that is not in the form "Shared library: [name]" is
# not dropped: it goes to the allow-list as it is, and fails there. Of
# grep's exit statuses only 1, no match, is tolerated; 2, an error, fails
# the test, as does any failure of sed or readelf (issue 2103).
#
# The test is as strong as this: the driver of the 5.046 release before
# verilator-5.046-1 fails it, and the module's next bump has to pass it.
# Before it reads the driver it runs the same check on fake readelf
# output, to see that a wrong list fails.
set -euo pipefail

allowed='libc\.so\.6|libm\.so\.6|ld-linux-x86-64\.so\.2'

# check READELF DRIVER: prints what it read and a verdict. Returns 0 for
# a pass and 1 for a fail. It is called in an "if", where "set -e" does
# not apply, so every step that can fail is tested here.
check() {
    local readelf="$1" driver="$2" dyn needed names extra rc
    dyn="$("$readelf" -d "$driver")" || {
        echo "FAIL: $readelf -d $driver failed"
        return 1
    }
    # The tag is in the second column: an address, then (NEEDED).
    rc=0
    needed="$(grep -E '^[[:space:]]*0x[0-9a-fA-F]+[[:space:]]+\(NEEDED\)[[:space:]]' <<<"$dyn")" || rc=$?
    if [ "$rc" -gt 1 ]; then
        echo "FAIL: grep for the (NEEDED) entries exited with status $rc"
        return 1
    fi
    if [ -z "$needed" ]; then
        echo "FAIL: no (NEEDED) entries read from $driver"
        return 1
    fi
    echo "$needed"
    # A line of another form is not matched by the substitution, and stays
    # whole, so that the allow-list rejects it.
    names="$(sed -E 's/^.*Shared library: \[(.*)\]$/\1/' <<<"$needed")" || {
        echo "FAIL: sed failed"
        return 1
    }
    rc=0
    extra="$(grep -v -x -E "$allowed" <<<"$names")" || rc=$?
    if [ "$rc" -gt 1 ]; then
        echo "FAIL: grep for the other entries exited with status $rc"
        return 1
    fi
    if [ -n "$extra" ]; then
        echo "FAIL: $driver also asks the host for:"
        echo "$extra"
        return 1
    fi
    echo "PASS: $driver needs only libc.so.6, libm.so.6 and ld-linux-x86-64.so.2"
}

# selftest: a fake readelf prints the file named by FAKE_DYN. What must
# pass and what must fail.
selftest() {
    local dir fake n=0 out
    dir="$(mktemp -d)"
    fake="$dir/readelf"
    printf '%s\n' '#!/usr/bin/env bash' 'cat "$FAKE_DYN"' >"$fake"
    chmod +x "$fake"
    export FAKE_DYN="$dir/dyn.txt"
    local libc='0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]'
    local libm='0x0000000000000001 (NEEDED)             Shared library: [libm.so.6]'
    local ld='0x0000000000000001 (NEEDED)             Shared library: [ld-linux-x86-64.so.2]'
    local other='0x0000000000000001 (NEEDED)             Shared library: [libatomic.so.1]'
    local odd='0x0000000000000001 (NEEDED)             Library libatomic.so.1'
    local tail_odd='0x0000000000000001 (NEEDED)             Shared library: [libc.so.6] (extra)'
    local rpath='0x000000000000001d (RUNPATH)            Library runpath: [$ORIGIN]'

    # want WHAT NAME LINE...: the lines are the readelf output.
    want() {
        local what="$1" name="$2"
        shift 2
        printf '%s\n' "$@" >"$FAKE_DYN"
        n=$((n + 1))
        if out="$(check "$fake" driver)"; then
            [ "$what" = pass ] || {
                echo "SELFTEST FAIL: $name passed and must fail"
                echo "$out"
                exit 1
            }
        else
            [ "$what" = fail ] || {
                echo "SELFTEST FAIL: $name failed and must pass"
                echo "$out"
                exit 1
            }
        fi
    }
    want pass "libc, libm and the loader" "$libc" "$libm" "$ld" "$rpath"
    want fail "an extra library" "$libc" "$libm" "$other"
    want fail "a line of another form" "$libc" "$odd"
    want fail "a line of another form after the name" "$libc" "$tail_odd"
    want fail "an odd line beside good ones" "$libc" "$libm" "$ld" "$odd"
    want fail "no entries" "$rpath"
    # A grep that errs, with status 2, must not read as "no match": once
    # for the grep that selects the entries, and once for the one that
    # looks for the others. The function shadows the program in check.
    printf '%s\n' "$libc" "$libm" "$ld" >"$FAKE_DYN"
    grep() { return 2; }
    n=$((n + 1))
    if check "$fake" driver >/dev/null; then
        echo "SELFTEST FAIL: a grep that exited with 2 passed (entries)"
        exit 1
    fi
    grep() {
        if [ "$1" = -v ]; then return 2; fi
        command grep "$@"
    }
    n=$((n + 1))
    if check "$fake" driver >/dev/null; then
        echo "SELFTEST FAIL: a grep that exited with 2 passed (others)"
        exit 1
    fi
    unset -f grep
    # A readelf that fails must not pass.
    printf '%s\n' '#!/usr/bin/env bash' 'exit 3' >"$fake"
    n=$((n + 1))
    if check "$fake" driver >/dev/null; then
        echo "SELFTEST FAIL: a failing readelf passed"
        exit 1
    fi
    rm -rf "$dir"
    unset FAKE_DYN
    echo "SELFTEST: $n cases as expected"
}

readelf="$1"
driver="$2"
selftest
check "$readelf" "$driver"
