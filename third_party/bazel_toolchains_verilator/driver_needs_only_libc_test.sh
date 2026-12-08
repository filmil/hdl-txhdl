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
# A (NEEDED) line is reduced to the library's name only when the whole
# line has the form "<address> (NEEDED) Shared library: [<name>]", with
# a name that is not empty. A line of any other form, or with text
# before or after that form, is not dropped: it goes to the allow-list
# as it is, and fails there. Of grep's exit statuses, 1 (no match) is
# the one the allow-list needs: the entries pass only if no line is
# left after it. Any other status, 2 included, fails the test, as does a
# failing readelf or sed (issue 2103).
#
# The test is as strong as this: the driver of the 5.046 release before
# verilator-5.046-1 fails it, and the module's next bump has to pass it.
# Before it reads the driver it runs the same check on fake readelf
# output, to see that a wrong list fails, and fails for the reason
# given.
set -euo pipefail

allowed='libc\.so\.6|libm\.so\.6|ld-linux-x86-64\.so\.2'
# The address, the tag, and the name in brackets, all of the line.
entry='^[[:space:]]*0x[0-9a-fA-F]+[[:space:]]+\(NEEDED\)[[:space:]]+Shared library: \[([^]]+)\]$'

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
    # A line that is not of the form stays whole, so that the allow-list
    # rejects it.
    names="$(sed -E "s/$entry/\\1/" <<<"$needed")" || {
        echo "FAIL: sed failed"
        return 1
    }
    # 0: some line is not allowed (it is in extra), 1: every line is.
    rc=0
    extra="$(grep -v -x -E "$allowed" <<<"$names")" || rc=$?
    if [ "$rc" -gt 1 ]; then
        echo "FAIL: grep for the other entries exited with status $rc"
        return 1
    fi
    if [ "$rc" -eq 0 ]; then
        echo "FAIL: $driver also asks the host for:"
        echo "$extra"
        return 1
    fi
    echo "PASS: $driver needs only libc.so.6, libm.so.6 and ld-linux-x86-64.so.2"
}

# selftest: what must pass and what must fail, and why. A fake readelf
# is a function that prints fake_dyn; grep and sed are shadowed by
# functions in the cases that need them, and unset after.
selftest() {
    local n=0 out
    local libc='0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]'
    local libm='0x0000000000000001 (NEEDED)             Shared library: [libm.so.6]'
    local ld='0x0000000000000001 (NEEDED)             Shared library: [ld-linux-x86-64.so.2]'
    local other='0x0000000000000001 (NEEDED)             Shared library: [libatomic.so.1]'
    local odd='0x0000000000000001 (NEEDED)             Library libatomic.so.1'
    local after='0x0000000000000001 (NEEDED)             Shared library: [libc.so.6] (extra)'
    local before='0x0000000000000001 (NEEDED)             junk Shared library: [libc.so.6]'
    local twice='0x0000000000000001 (NEEDED)             Shared library: [libevil.so.1] Shared library: [libc.so.6]'
    local empty='0x0000000000000001 (NEEDED)             Shared library: []'
    local rpath='0x000000000000001d (RUNPATH)            Library runpath: [$ORIGIN]'
    fake_dyn=''
    fake_readelf() { printf '%s\n' "$fake_dyn"; }
    fake_readelf_fails() {
        printf '%s\n' "$fake_dyn"
        return 3
    }

    # want WHAT WHY NAME READELF LINE...: the lines are the readelf
    # output. WHAT is pass or fail; WHY is a text the output holds, so a
    # case fails for the reason it names and for no other.
    want() {
        local what="$1" why="$2" name="$3" readelf="$4"
        shift 4
        fake_dyn="$(printf '%s\n' "$@")"
        n=$((n + 1))
        if out="$(check "$readelf" driver)"; then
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
        case "$out" in
        *"$why"*) ;;
        *)
            echo "SELFTEST FAIL: $name did not give \"$why\""
            echo "$out"
            exit 1
            ;;
        esac
    }
    want pass "PASS:" "libc, libm and the loader" fake_readelf "$libc" "$libm" "$ld" "$rpath"
    want fail "libatomic.so.1" "an extra library" fake_readelf "$libc" "$libm" "$other"
    want fail "Library libatomic.so.1" "a line of another form" fake_readelf "$libc" "$odd"
    want fail "(extra)" "text after the form" fake_readelf "$libc" "$after"
    want fail "junk Shared" "text before the form" fake_readelf "$libc" "$before"
    want fail "libevil.so.1" "the form twice on a line" fake_readelf "$libc" "$twice"
    want fail "Shared library: []" "an empty name, alone" fake_readelf "$empty"
    want fail "Shared library: []" "an empty name, last" fake_readelf "$libc" "$empty"
    want fail "Library libatomic.so.1" "an odd line beside good ones" fake_readelf "$libc" "$libm" "$ld" "$odd"
    want fail "no (NEEDED) entries" "no entries" fake_readelf "$rpath"
    # A readelf that fails after printing good entries must not pass.
    want fail "failed" "a failing readelf" fake_readelf_fails "$libc" "$libm"
    # A grep that errs, with status 2, must not read as "no match": once
    # for the grep that selects the entries (after it printed them), and
    # once for the one that looks for the others.
    grep() {
        cat
        return 2
    }
    want fail "the (NEEDED) entries exited with status 2" "a failing first grep" fake_readelf "$libc" "$libm"
    grep() {
        if [ "$1" = -v ]; then return 2; fi
        command grep "$@"
    }
    want fail "the other entries exited with status 2" "a failing second grep" fake_readelf "$libc" "$libm"
    unset -f grep
    # A sed that fails after printing a good name must not pass.
    sed() {
        printf '%s\n' libc.so.6
        return 1
    }
    want fail "sed failed" "a failing sed" fake_readelf "$libc"
    unset -f sed
    echo "SELFTEST: $n cases as expected"
}

readelf="$1"
driver="$2"
selftest
check "$readelf" "$driver"
