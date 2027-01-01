#!/bin/bash
# End-to-end run of ADR-077 and ADR-078 with two copies of klink on this machine, a the computer with
# the browser: the extension's messages, a link opening on b, and asking b for a photo.
# Isolated from real devices, as runqueue.sh. Needs the release build, or BIN=<klink>.
set -euo pipefail
DIR=$(cd "$(dirname "$0")/.." && pwd)
BIN=${BIN:-$DIR/target/release/klink}
WORK=$(mktemp -d)
# Received links go to a stand-in for the browser, which writes them down.
unset INVOCATION_ID
mkdir -p "$WORK/bin"
printf '#!/bin/sh\necho "$1" >>"%s/opened"\n' "$WORK" >"$WORK/bin/xdg-open"
chmod +x "$WORK/bin/xdg-open"
export PATH="$WORK/bin:$PATH"
export HOME="$WORK/home" XDG_RUNTIME_DIR="$WORK/run"
mkdir -p "$HOME/.config/google-chrome" "$HOME/.mozilla" "$XDG_RUNTIME_DIR"
export KLINK_DISABLE_UDP_BROADCAST=1
PIDS=()
cleanup() {
  for fd in 3 4; do echo quit >&$fd 2>/dev/null || true; done
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null || true; done
  wait 2>/dev/null || true
  [ -n "${KEEP:-}" ] || rm -rf "$WORK"
}
trap cleanup EXIT

# start <fd> <name> <args...>: runs a client reading commands from fd 3 or 4.
start() {
  local fd=$1 name=$2; shift 2
  rm -f "$WORK/$name.in"; mkfifo "$WORK/$name.in"
  eval "exec $fd<>\"$WORK/$name.in\""
  "$BIN" --config "$WORK/$name.cfg" --name "$name" --downloads "$WORK/$name.dl" --no-bluetooth --no-mdns "$@" \
    <&$fd >"$WORK/$name.out" 2>"$WORK/$name.err" &
  PIDS+=($!)
  LAST=$!
  for _ in $(seq 50); do grep -q '^ready' "$WORK/$name.out" 2>/dev/null && break; sleep 0.1; done
}
stop() { echo quit >&"$1"; sleep 1; }
send() { echo "${@:2}" >&"$1"; sleep 0.5; }
fail() { echo "FAIL: $*"; for f in "$WORK"/*.out "$WORK"/*.err; do echo "== $f"; cat "$f"; done; exit 1; }
expect() { # expect <name> <regex> [seconds]
  for _ in $(seq $((${3:-10} * 10))); do grep -q -- "$2" "$WORK/$1.out" && { echo "ok: $1 $2"; return; }; sleep 0.1; done
  fail "$1 has no '$2'"
}
id_of() { awk '/^ready/{print $2}' "$WORK/$1.out"; }
port_of() { awk '/^ready/{sub("tcp=","",$3); print $3}' "$WORK/$1.out"; }

start 3 a --control "$XDG_RUNTIME_DIR/klink.sock"
APORT=$(port_of a)
start 4 b --peer "127.0.0.1:$APORT"
BPID=$LAST
A=$(id_of a); B=$(id_of b)
expect a "^connected $B "
send 3 pair "$B"
expect b "^pair-request $A"
send 4 accept "$A"
expect a "^paired $B"


# What a browser does: a length, then JSON, each way.
ask() {
  python3 -c 'import json,struct,subprocess,sys
m=sys.argv[3].encode()
r=subprocess.run([sys.argv[1],sys.argv[2]],input=struct.pack("=I",len(m))+m,capture_output=True,timeout=20).stdout
assert struct.unpack("=I",r[:4])[0]==len(r)-4
print(json.dumps(json.loads(r[4:]),sort_keys=True))' "$BIN" chrome-extension://x/ "$1"
}
is() { [ "$2" = "$3" ] && echo "ok: $1" || fail "$1: $2"; }

echo "--- the browser's button"
"$BIN" browser on
for m in "$HOME/.config/google-chrome/NativeMessagingHosts" "$HOME/.mozilla/native-messaging-hosts"; do
  grep -q "\"path\":\"$BIN\"" "$m/io.github.l41n_pr0t0.knit.json" && echo "ok: $m" || fail "no manifest in $m"
done
is "lists the devices" "$(ask '{}')" "{\"devices\": [{\"id\": \"$B\", \"name\": \"b\", \"reachable\": true}]}"
URL='https://example.org/?q=a&b=%20c,d#e'
is "sends the page" "$(ask "{\"device\":\"$B\",\"url\":\"$URL\"}")" '{"sent": true}'
expect b "^share-url $A "
sleep 0.5
is "b opened it" "$(cat "$WORK/opened")" "$URL"
is "nothing but web pages" "$(ask "{\"device\":\"$B\",\"url\":\"file:///etc/passwd\"}")" '{"error": "Only web pages can be sent"}'
send 3 share-url "$B" "file:///etc/passwd"
expect b "^error share-url $A"
is "b opened nothing else" "$(wc -l <"$WORK/opened")" 1

echo "--- take a photo"
send 3 insert "$B"
expect b "^insert-requested $A"

echo "--- away"
stop 4 b
expect a "^disconnected $B"
is "waits for it" "$(ask "{\"device\":\"$B\",\"url\":\"$URL\"}")" '{"queued": true}'
"$BIN" browser off
[ -z "$(find "$HOME" -name "*knit.json")" ] && echo "ok: off" || fail "manifests left"
echo PASS
