#!/usr/bin/env bash
# Merged coverage: unit tests + instrumented real-device runs, reported by
# llvm-cov over the test-binary mapping (which includes the test module).
# Requires: rustup llvm-tools-preview, gdb, python3, and a controller that
# matches the local bubble-beam.toml (or the built-in defaults).
set -euo pipefail
cd "$(dirname "$0")/.."
COV=target/cov
mkdir -p "$COV"
rm -f "$COV"/*.profraw "$COV"/merged.profdata
SYSROOT=$(rustc --print sysroot)
TOOLS="$SYSROOT/lib/rustlib/x86_64-unknown-linux-gnu/bin"
CFG=()
[ -f bubble-beam.toml ] && CFG=(--config bubble-beam.toml)

export RUSTFLAGS="-C instrument-coverage"
export LLVM_PROFILE_FILE="$PWD/$COV/test-%p-%m.profraw"
cargo test --quiet
TESTBIN=$(cargo test --no-run --message-format=json 2>/dev/null | python3 -c '
import json, sys
for line in sys.stdin:
    try: m = json.loads(line)
    except ValueError: continue
    if m.get("profile", {}).get("test") and m.get("executable"):
        print(m["executable"]); break')

BIN=target/debug/bubblebeam
export LLVM_PROFILE_FILE="$PWD/$COV/cli-%p.profraw"
"$BIN" --help >/dev/null
"$BIN" --version >/dev/null
"$BIN" --bogus 2>/dev/null || true
"$BIN" "${CFG[@]}" --list >/dev/null
printf '[[device]]\nvid = "054c"\npid = "09cc"\nserial = "00:00:00:00:00:00"\n' > "$COV/nomatch.toml"
"$BIN" --config "$COV/nomatch.toml" 2>/dev/null || true
"$BIN" --config /nonexistent.toml 2>/dev/null || true
DEV=$("$BIN" "${CFG[@]}" --list | awk 'NR==1 {print $NF}')

# Flush a running process's profile by calling __llvm_profile_write_file
# in it under gdb (the proxy only exits on device disconnect).
flush() {
    local pid=$1 base off
    base=$(awk -v p="$(readlink "/proc/$pid/exe")" '$6==p && $3=="00000000" {print $1}' "/proc/$pid/maps" | cut -d- -f1 | head -1)
    off=$(nm "$BIN" | awk '/ __llvm_profile_write_file$/ {print $1}')
    gdb -p "$pid" -batch -ex "set language c" \
        -ex "call ((int(*)(void))$((16#$base + 16#$off)))()" >/dev/null 2>&1
}

# Proxy run with synthetic events written to the real pad's evdev node.
export LLVM_PROFILE_FILE="$PWD/$COV/run-%p.profraw"
"$BIN" "${CFG[@]}" > "$COV/proxy.log" 2>&1 &
PID=$!
for _ in $(seq 1 30); do grep -q forwarding "$COV/proxy.log" && break; sleep 0.2; done
DEV="$DEV" python3 -c '
import os, struct, time
ev = struct.Struct("llHHi")
with open(os.environ["DEV"], "wb", buffering=0) as f:
    for val in (1, 0):
        f.write(ev.pack(0, 0, 1, 304, val)); f.write(ev.pack(0, 0, 0, 0, 0)); time.sleep(0.3)
    f.write(ev.pack(0, 0, 3, 0, 200)); f.write(ev.pack(0, 0, 0, 0, 0)); time.sleep(0.3)'
sleep 0.5
flush "$PID"
kill -TERM "$PID" 2>/dev/null || true
wait "$PID" 2>/dev/null || true

# Grab-failure run: helper holds the grab, the proxy must refuse.
DEV="$DEV" python3 -c '
import os, fcntl, time
f = open(os.environ["DEV"], "rb", buffering=0)
fcntl.ioctl(f, 0x40044590, 1); time.sleep(6)' &
sleep 1
LLVM_PROFILE_FILE="$PWD/$COV/grab-%p.profraw" "$BIN" "${CFG[@]}" 2>/dev/null || true
wait 2>/dev/null || true

"$TOOLS/llvm-profdata" merge -sparse "$COV"/*.profraw -o "$COV/merged.profdata"
"$TOOLS/llvm-cov" report -instr-profile="$COV/merged.profdata" \
    -object "$TESTBIN" -object "$BIN" | grep -E 'apps/bubble-beam/src/(lib|main)\.rs'
