#!/bin/sh
# Runs a command in a private, headless Wayland session (KWin's virtual output), so test copies of the app never
# show a window on the desktop, and their clipboard and windows are their own.
#   linux/scripts/session.sh COMMAND [ARGUMENTS...]     (on the Linux machine, from anywhere)
# Started from the desktop session (a terminal there, Master Control), the desktop's display and session variables
# would reach the test session: it runs again with only what a login without a desktop has. The session bus stays
# the user's, so the desktop's settings portal still answers (GNOME's window-button layout, light or dark).
if [ -z "${HERBS_OWN_SESSION:-}" ]; then
    exec /usr/bin/env -i HERBS_OWN_SESSION=1 HOME="$HOME" USER="$USER" LOGNAME="${LOGNAME:-$USER}" PATH="$PATH" \
        LANG="${LANG:-C.UTF-8}" SHELL="${SHELL:-/bin/sh}" XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}" \
        HERBS_TEST_SSH="${HERBS_TEST_SSH:-}" sh "$0" "$@"
fi
command -v kwin_wayland >/dev/null || { echo "kwin_wayland isn't installed (sudo apt install kwin-wayland)" >&2; exit 1; }
export DBUS_SESSION_BUS_ADDRESS="${DBUS_SESSION_BUS_ADDRESS:-unix:path=$XDG_RUNTIME_DIR/bus}"
# KWin starts the session with no arguments: a small script carries the command, its folder and its exit status.
script=$(mktemp)
status=$(mktemp)
{
    echo '#!/bin/sh'
    printf 'cd %s || exit 1\n' "'$PWD'"
    for arg in "$@"; do printf "'%s' " "$(printf '%s' "$arg" | sed "s/'/'\\\\''/g")"; done
    printf '\necho $? > %s\n' "$status"
} > "$script"
chmod +x "$script"
kwin_wayland --virtual --no-lockscreen --socket "herbs-session-$$" --width 1600 --height 1000 --exit-with-session "$script" \
    >"${TMPDIR:-/tmp}/herbs-session-kwin.log" 2>&1
code=$(cat "$status" 2>/dev/null)
rm -f "$script" "$status"
exit "${code:-1}"
