#!/bin/sh
set -eu
here=$(dirname "$0")
bin=${SCUBADIVE:-target/debug/scubadive}
log=$(mktemp)
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-$(mktemp -d)}" LIBGL_ALWAYS_SOFTWARE=1
unset DISPLAY WAYLAND_DISPLAY || true
pids=
trap 'kill $pids 2>/dev/null || true' EXIT

if [ "$1" = wayland ]; then
    python3 "$here/keyboard.py" &
    pids="$pids $!"
    sleep 1
    printf 'xwayland force\noutput HEADLESS-1 mode 1280x800\n' >"$log.sway"
    WLR_BACKENDS=headless,libinput WLR_RENDERER=pixman LIBSEAT_BACKEND=builtin \
        sway -c "$log.sway" >"$log.compositor" 2>&1 &
    pids="$pids $!"
    sleep 3
    export WAYLAND_DISPLAY=wayland-1 DISPLAY=:0 GDK_BACKEND=wayland
    SWAYSOCK=$(echo "$XDG_RUNTIME_DIR"/sway-ipc.*.sock)
    export SWAYSOCK
else
    Xvfb :7 -screen 0 1280x800x24 >"$log.compositor" 2>&1 &
    pids="$pids $!"
    export DISPLAY=:7
    sleep 1
    openbox &
    pids="$pids $!"
fi
python3 "$here/model.py" >>"$log" 2>&1 &
pids="$pids $!"
python3 "$here/app.py" >>"$log" 2>&1 &
pids="$pids $!"

tries=0
until "$bin" elements --delay 1 | grep -q 'Press me'; do
    tries=$((tries + 1))
    if [ "$tries" = 30 ]; then
        echo "the test window never got the focus"
        cat "$log"
        exit 1
    fi
done
"$bin" doctor || true
"$bin" run "Follow the plan" --provider custom --base-url http://127.0.0.1:8765 --model plan \
    --text-actions --approve auto --delay 0 --video 5 && status=0 || status=$?
sleep 1
echo "--- events"
cat "$log"
[ "$status" = 0 ]
[ "$(grep -c 'APP pressed' "$log")" = 2 ]
grep -q 'APP text Zoë 42' "$log"
grep -q 'APP enter' "$log"
[ "$(grep 'APP text' "$log" | tail -1)" = 'APP text ' ]
grep -q 'password field has keyboard focus' "$log"
if grep -q 'PASSWORD TYPED' "$log"; then exit 1; fi
echo "PASS $1"
