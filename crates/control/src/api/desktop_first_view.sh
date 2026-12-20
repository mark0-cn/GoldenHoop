# Only the original probe image needs this first-enrollment step. Its launch
# helper reuses a live child but only recognizes visible windows. Minimizing
# the child prevents the next explicit Mousepad launch from succeeding.
export DISPLAY=:1 XAUTHORITY=/tmp/goldenhoop-desktop/Xauthority
for n in $(seq 1 250); do
  if test -S /tmp/goldenhoop-desktop/applications.sock; then
    windows=$(xdotool search --onlyvisible --class '^Mousepad$' || true)
    test "$(printf '%s' "$windows" | wc -w)" -eq 1 || exit 0
    test "$(xdotool getwindowname "$windows")" = "Untitled 1 - Mousepad" || exit 0
    # observe verifies the UID, executable, X11 owner and editor buffer. Any
    # mismatch leaves the window alone, including an unsaved or renamed file.
    /usr/local/bin/goldenhoop-desktop observe | /usr/bin/python3 -c '
import json, sys
w = json.load(sys.stdin)
ok = (w["uid"] == 1000 and str(w["window_id"]) == sys.argv[1]
      and w["title"] == "Untitled 1 - Mousepad" and w["text"] == "")
sys.exit(0 if ok else 1)' "$windows" || exit 0
    xdotool windowclose "$windows"
    exit 0
  fi
  sleep 0.1
done
exit 1
