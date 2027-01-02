#!/bin/bash
# End-to-end run of ADR-079 with two copies of klink on this machine: a batch with one progress and
# one end, cancel from either side, and a file that continues after the receiver was killed.
# OLD=<an older klink> uses that as the receiver: everything arrives, from the start again.
# Isolated from real devices: no UDP broadcast, no mDNS, no Bluetooth, own config folders.
set -euo pipefail
DIR=$(cd "$(dirname "$0")/.." && pwd)
BIN=${BIN:-$DIR/target/release/klink}
OLD=${OLD:-}
WORK=$(mktemp -d)
export KLINK_DISABLE_UDP_BROADCAST=1
# Nothing on the desktop of whoever runs this.
export DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent
PIDS=(); SLOW=
cleanup() {
  [ -z "$SLOW" ] || kill "$SLOW" 2>/dev/null || true
  for p in "${PIDS[@]}"; do kill -CONT "$p" 2>/dev/null || true; kill "$p" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "$WORK"
}
trap cleanup EXIT
start() { # <fd> <name> <binary> <args...>
  local fd=$1 name=$2 bin=$3; shift 3
  rm -f "$WORK/$name.in"; mkfifo "$WORK/$name.in"
  eval "exec $fd<>\"$WORK/$name.in\""
  "$bin" --config "$WORK/$name.cfg" --name "$name" --downloads "$WORK/$name.dl" --no-bluetooth --no-mdns "$@" \
    <&$fd >"$WORK/$name.out" 2>"$WORK/$name.err" &
  LAST=$!; PIDS+=("$LAST")
  for _ in $(seq 50); do grep -q '^ready' "$WORK/$name.out" && break; sleep 0.1; done
}
send() { echo "${@:2}" >&"$1"; }
fail() { echo "FAIL: $*"; for f in "$WORK"/*.out "$WORK"/*.err; do echo "== $f"; tail -40 "$f"; done; exit 1; }
expect() { # <name> <regex> [seconds]
  for _ in $(seq $((${3:-10} * 10))); do grep -q -- "$2" "$WORK/$1.out" && { echo "ok: $1 $2"; return; }; sleep 0.1; done
  fail "$1 has no '$2'"
}
count() { grep -c -- "$2" "$WORK/$1.out" || true; }
slow() { ( while kill -STOP "$1" 2>/dev/null; do sleep 0.19; kill -CONT "$1"; sleep 0.01; done ) & SLOW=$!; }
fast() { kill "$SLOW"; wait "$SLOW" 2>/dev/null || true; kill -CONT "$1" 2>/dev/null || true; SLOW=; }
parts() { find "$WORK/b.dl" -name '.knit-*' | wc -l; }

start 3 a "$BIN"
PEER="127.0.0.1:$(awk '/^ready/{sub("tcp=","",$3); print $3}' "$WORK/a.out")"
start 4 b "${OLD:-$BIN}" --peer "$PEER"
B=$(awk '/^ready/{print $2}' "$WORK/b.out"); A=$(awk '/^ready/{print $2}' "$WORK/a.out")
expect a "^connected $B "
send 3 pair "$B"; expect b "^pair-request $A"; send 4 accept "$A"; expect a "^paired $B"
head -c 600M /dev/urandom >"$WORK/big.bin"
mkdir -p "$WORK/Trip/day1"; for i in 1 2 3; do echo "$i" >"$WORK/$i.txt"; echo "t$i" >"$WORK/Trip/day1/$i.txt"; done

echo "--- 1. a batch whose files come one by one"
send 3 share-more "$B" 4
for i in 1 2 3; do send 3 share "$B" "$WORK/$i.txt"; sleep 0.3; done
send 3 share "$B" "$WORK/Trip"
expect a "^transfer-end $B out done 6 "
[ "$(count a '^transfer-end')" = 1 ] && echo "ok: one end" || fail "several ends"
if [ -z "$OLD" ]; then
  expect b "^transfer-end $A in done 6 "
  [ "$(count b '^transfer-end')" = 1 ] && echo "ok: one end there" || fail "several ends there"
fi
cmp "$WORK/Trip/day1/2.txt" "$WORK/b.dl/Trip/day1/2.txt"

echo "--- 2. the sender cancels"
slow "$LAST"
send 3 share "$B" "$WORK/big.bin"
expect a "^transfer $B out 0 1 [1-9]" 20
send 3 share-cancel "$B" out
expect a "^transfer-end $B out canceled"
fast "$LAST"
if [ -z "$OLD" ]; then expect b "^transfer-end $A in canceled"; else expect b "^file-failed $A"; fi
sleep 0.5
[ ! -e "$WORK/b.dl/big.bin" ] && [ "$(parts)" = 0 ] && echo "ok: nothing left behind" || fail "left: $(ls -A "$WORK/b.dl")"

if [ -z "$OLD" ]; then
  echo "--- 3. the receiver cancels"
  slow "$LAST"
  before=$(count b "^transfer $A in")
  send 3 share "$B" "$WORK/big.bin"
  for _ in $(seq 100); do [ "$(count b "^transfer $A in")" -gt "$before" ] && break; sleep 0.1; done
  send 4 share-cancel "$A" in
  for _ in $(seq 100); do [ "$(count a "^transfer-end $B out canceled")" = 2 ] && break; sleep 0.1; done
  fast "$LAST"
  [ "$(count a "^transfer-end $B out canceled")" = 2 ] && echo "ok: the sender stopped" || fail "the sender goes on"
  sleep 0.5; [ "$(parts)" = 0 ] && echo "ok: nothing left behind" || fail "a part is left"
fi

echo "--- 4. the receiver dies in the middle and comes back"
slow "$LAST"
before=$(count a "^transfer $B out 0 1 [1-9]")
send 3 share "$B" "$WORK/big.bin"
send 3 share "$B" "$WORK/1.txt"
for _ in $(seq 200); do [ "$(count a "^transfer $B out 0 [12] [1-9]")" -gt "$((before + 1))" ] && break; sleep 0.1; done
kill -9 "$LAST"; fast "$LAST"
expect a "^transfer-end $B out waiting 2 " 20
had=$(find "$WORK/b.dl" -name '.knit-*' -printf '%s')
start 4 b "${OLD:-$BIN}" --peer "$PEER"
expect a "^transfer-end $B out done 2 " 40
# The last of it is still on its way when the sender is done.
[ -n "$OLD" ] || expect b "^transfer-end $A in done 2 " 20
# 0.5 and older leave the half file under its own name.
whole="$WORK/b.dl/big.bin"; [ -z "$OLD" ] || whole="$WORK/b.dl/big (1).bin"
cmp "$WORK/big.bin" "$whole" || fail "the file differs"
echo "ok: whole and the same"
if [ -z "$OLD" ]; then
  [ "$had" -gt 0 ] || fail "nothing was kept"
  got=$(awk '/^file-received/ && /big/ {print $3}' "$WORK/b.out")
  first=$(awk '/out waiting/ {w=1} w && /^transfer / {print $7; exit}' "$WORK/a.out")
  [ "$first" -ge "$had" ] && echo "ok: went on at $first of $got bytes" || fail "began at $first, $had were there"
  [ "$(parts)" = 0 ] && echo "ok: no part left" || fail "a part is left"
  expect b "^transfer-end $A in done 2 "
fi
send 3 queue; expect a "^end"
[ "$(count a '^queue-item')" = 0 ] && echo "ok: queue empty"
echo "all transfer checks passed"
