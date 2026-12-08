#!/bin/bash
# One stream lab run in a private network namespace: emulated uplink,
# receiver, and the app's streaming path fed from a clip.
#
#   SENDER=target/release/stream-lab FFMPEG=/path/to/ffmpeg \
#     tools/streamlab/run.sh OUTDIR PROFILE SECONDS SEED -- SENDER-ARGS...
#
# Profiles are in netem.py; sender arguments in src/lab.rs.
set -u
here=$(cd "$(dirname "$0")" && pwd)
if [ -z "${STREAMLAB_INSIDE:-}" ]; then
    exec env STREAMLAB_INSIDE=1 unshare -Urn "$0" "$@"
fi
out=$1 profile=$2 seconds=$3 seed=$4
shift 4
[ "${1:-}" = "--" ] && shift
mkdir -p "$out"
ffmpeg=${FFMPEG:-ffmpeg}
sender=${SENDER:?set SENDER to the stream-lab binary}
printf '%s\n' "$profile" "$seconds" "$seed" "$@" > "$out/args.txt"

python3 "$here/netem.py" setup 1935 || exit 1
python3 "$here/recv.py" "$ffmpeg" rtmp://127.0.0.1:1935/live/lab "$out/recv.csv" 2>"$out/recv.err" &
recv=$!
sleep 1
python3 "$here/netem.py" run "$profile" "$seconds" "$seed" "$out/netem.jsonl" 2>"$out/netem.err" &
net=$!
"$sender" --ffmpeg "$ffmpeg" --url rtmp://127.0.0.1:1935/live/lab --seconds "$seconds" \
    --log "$out/send.csv" "$@" 2>"$out/send.err"
kill $net 2>/dev/null
wait $net 2>/dev/null
sleep 3 # the last frames still on their way
pkill -P $recv
kill $recv 2>/dev/null
wait 2>/dev/null
python3 "$here/analyze.py" "$out" > "$out/summary.txt"
