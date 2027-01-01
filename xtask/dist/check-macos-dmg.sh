#!/bin/bash
# Checks a finished macOS package the way a user gets it:
#
#   xtask/dist/check-macos-dmg.sh target/dist/penumbra-VERSION-macos-arm64.dmg
#
# Mounts the disk image, checks the signature and the link to /Applications, copies the app out,
# starts the copy as Finder does (through LaunchServices, without the shell's PATH) and asks it
# over its control channel for its examples, library, docs, licences and a beat analysis. When
# no window comes up it asks the same in a headless run and says so. At the end the copy's
# signature must still hold, so nothing was written into the app.
#
# The app falls back to the checkout it was built from for the docs, the licences and the beat
# network. The release workflow runs this where that checkout does not exist, so only the files
# in the app can answer.
#
# It leaves the user's own penumbra alone: another port (PENUMBRA_CHECK_PORT, default 9893) and a
# data folder of its own.
set -euo pipefail

dmg=${1:?usage: check-macos-dmg.sh DMG}
port=${PENUMBRA_CHECK_PORT:-9893}
work=$(cd "$(mktemp -d)" && pwd -P)
volume=$work/volume
app=$work/Applications/penumbra.app
resources=$app/Contents/Resources
replies=$work/replies
mkdir -p "$volume" "$work/Applications" "$work/data" "$replies"

fail() {
  echo "FAILED: $*" >&2
  exit 1
}

# The process of the copied app, if it runs.
app_pid() {
  pgrep -f "^$app/Contents/MacOS/penumbra --port" | sed -n 1p || true
}

detach() {
  mount | grep -qF " on $volume " || return 0
  for wait in 1 2 4; do
    hdiutil detach "$volume" && return 0
    sleep "$wait"
  done
  hdiutil detach -force "$volume"
}

cleanup() {
  local code=$?
  set +e
  local pid
  pid=$(app_pid)
  if [ -n "$pid" ]; then
    kill "$pid"
    for _ in $(seq 20); do kill -0 "$pid" 2>/dev/null || break; sleep 0.5; done
    kill -9 "$pid" 2>/dev/null
  fi
  [ "$code" -eq 0 ] || echo "the check stopped with exit code $code" >&2
  if [ "$code" -ne 0 ] && [ -s "$work/app.log" ]; then
    echo "--- the app's log"
    tail -60 "$work/app.log"
  fi
  # Never delete through a mount that is still there.
  if detach; then rm -rf "$work"; else echo "still mounted: $volume" >&2; fi
  exit "$code"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

echo "== the disk image"
hdiutil attach -nobrowse -readonly -mountpoint "$volume" "$dmg"
ls -la "$volume"
[ "$(readlink "$volume/Applications")" = /Applications ] || fail "no link to /Applications"
[ -s "$volume/README.txt" ] || fail "no README.txt"
codesign --verify --deep --strict --verbose=2 "$volume/penumbra.app"

echo "== the bundle"
ditto "$volume/penumbra.app" "$app"
detach
codesign --verify --deep --strict --verbose=2 "$app"
plist=$app/Contents/Info.plist
plutil -lint "$plist"
version=$(plutil -extract CFBundleShortVersionString raw "$plist")
minimum=$(plutil -extract LSMinimumSystemVersion raw "$plist")
case $(basename "$dmg") in
  "penumbra-$version-macos-"*) ;;
  *) fail "the app says version $version, the image is $(basename "$dmg")" ;;
esac
newest=$(for file in penumbra penumbra-cli libpyhost.dylib; do
  vtool -show-build "$app/Contents/MacOS/$file" | awk '$1 == "minos" { print $2 }'
done | sort -V | tail -1)
[ "$minimum" = "$newest" ] || fail "Info.plist asks for macOS $minimum, the programs for $newest"
[ -s "$resources/$(plutil -extract CFBundleIconFile raw "$plist").icns" ] || fail "no icon"
for file in LICENSE-MIT LICENSE-APACHE CLAUDE.md assets/screenshot.png; do
  [ -s "$resources/$file" ] || fail "no $file"
done
echo "version $version, macOS $minimum or newer"

# Ten seconds of clicks at 120 bpm, for the beat network.
python3 - "$work/clicks.wav" <<'PY'
import math, struct, sys, wave
rate = 44100
with wave.open(sys.argv[1], "wb") as out:
    out.setnchannels(1)
    out.setsampwidth(2)
    out.setframerate(rate)
    for i in range(rate * 10):
        t = (i % (rate // 2)) / rate
        out.writeframesraw(struct.pack("<h", int(28000 * math.exp(-t * 60) * math.sin(t * 2 * math.pi * 1000))))
PY

example=$(cd "$resources/examples" && for d in */project.ron; do dirname "$d"; done | sed -n 1p)
# method and params of everything asked
requests() {
  jq -nc --arg wav "$work/clicks.wav" --arg inside "$resources/examples/$example" --arg example "$example" '
    {method: "ping", params: {}},
    {method: "project.examples", params: {}},
    {method: "comp.library", params: {}},
    {method: "help.open", params: {kind: "tex.noise", open: false}},
    {method: "app.about", params: {}},
    {method: "beats.analyze", params: {file: $wav}},
    {method: "script.info", params: {}},
    {method: "project.example", params: {name: $example}}'
}

echo "== start"
# LaunchServices hands on the environment of `open`, so it gets the one Finder has.
env -i HOME="$HOME" USER="${USER:-$(id -un)}" PATH=/usr/bin:/bin:/usr/sbin:/sbin \
  open -n -g --env XDG_DATA_HOME="$work/data" --stdout "$work/app.log" --stderr "$work/app.log" \
  "$app" --args --port "$port" || echo "open failed"
ctl() { "$app/Contents/MacOS/penumbra-cli" --port "$port" ctl "$@"; }
window=no
for _ in $(seq 60); do
  if [ -n "$(app_pid)" ] && ctl ping >"$replies/ping" 2>/dev/null; then window=yes; break; fi
  sleep 1
done

if [ "$window" = yes ]; then
  pid=$(app_pid)
  echo "the app runs (process $pid) and answers penumbra-cli ctl ping: $(tr -d '\n' <"$replies/ping")"
  folder=$(lsof -a -p "$pid" -d cwd -Fn | sed -n 's/^n//p')
  echo "working directory: $folder"
  [ "$folder" = / ] || fail "not started as Finder does: the working directory is $folder"
  # The window counts as open once the UI answers.
  ctl ui.elements >"$replies/ui" || fail "the control channel answers, the window does not"
  requests | while read -r request; do
    method=$(jq -r .method <<<"$request")
    ctl "$method" "$(jq -c .params <<<"$request")" >"$replies/$method" ||
      fail "$method: $(cat "$replies/$method")"
  done
  # An example inside the app must not open in place: the app would write into itself.
  if ctl project.open "$(jq -nc --arg d "$resources/examples/$example" '{dir: $d}')" >"$replies/inside"; then
    fail "a project inside the app opened"
  fi
  grep -q "project.example" "$replies/inside" || fail "project.open: $(cat "$replies/inside")"
else
  message="the app window did not start here; checked with a headless run instead, which has no control channel for penumbra-cli"
  echo "${GITHUB_ACTIONS:+::warning::}$message"
  cat "$work/app.log" 2>/dev/null || true
  pid=$(app_pid)
  [ -z "$pid" ] || kill "$pid"
  requests >"$work/script.jsonl"
  (cd / && env -i HOME="$HOME" PATH=/usr/bin:/bin:/usr/sbin:/sbin XDG_DATA_HOME="$work/data" \
    "$app/Contents/MacOS/penumbra" --headless "$work/script.jsonl") >"$work/headless.out" 2>"$work/app.log" ||
    { cat "$work/headless.out"; fail "the headless run failed"; }
  requests | jq -r .method | while read -r method; do
    sed -n "s/^$method: //p" "$work/headless.out" >"$replies/$method"
  done
fi

echo "== what the app finds"
# A reply of ctl has the answer in `result`; a headless run prints the answer alone.
answer() { jq -r "(.result? // .) | $2" "$replies/$1"; }
same() { [ "$2" = "$3" ] || fail "$1: expected $3, got $2"; echo "$1: $2"; }

same examples "$(answer project.examples .dir)" "$resources/examples"
same "number of examples" "$(answer project.examples '.examples | length')" \
  "$(find "$resources/examples" -mindepth 2 -maxdepth 2 -name project.ron | wc -l | tr -d ' ')"
library=$(answer comp.library '[.. | objects | select(.place? == "penumbra") | .file] | .[]')
[ -n "$library" ] || fail "the library is empty"
if grep -vF "$resources/library/" <<<"$library"; then fail "library files from elsewhere"; fi
echo "library: $(wc -l <<<"$library" | tr -d ' ') components in $resources/library"
same docs "$(answer help.open .file)" "$resources/docs/penumbra.html"
same licences "$(answer app.about .notices.file)" "$resources/THIRD-PARTY-NOTICES.html"
same "beat analysis complete" "$(answer beats.analyze .complete)" true
same "beat analysis error" "$(answer beats.analyze .error)" null
[ "$(answer beats.analyze .beats)" -gt 0 ] || fail "the beat network found no beats"
echo "beats: $(answer beats.analyze .beats) at $(answer beats.analyze .bpm) bpm"
same "example opened from a copy" "$(answer project.example .dir)" "$work/data/penumbra/examples/$example"
echo "python for script nodes: $(tr -d '\n' <"$replies/script.info" | cut -c1-400)"

echo "== after the run"
codesign --verify --deep --strict --verbose=2 "$app" || fail "the app was changed while it ran"
echo "OK: $(basename "$dmg"), window: $window"
