# The real app on a Mac: a click on the page and typing, in Visual and in Source.
sw_vers -productVersion
export PATH=/Library/TeX/texbin:$PATH
which lualatex; mkdir -p out proj
hdiutil attach dmg/*.dmg -mountpoint /tmp/vol -nobrowse > /dev/null
cp -R "/tmp/vol/Realtime Tex Desktop.app" /Applications/
xattr -dr com.apple.quarantine "/Applications/Realtime Tex Desktop.app"
python3 - <<'P'
p = "\n\n".join("Paragraph %d of the test has plain words that go on for some lines, so that a click anywhere on the page finds text to put the caret in, and typing has a place to go." % i for i in range(1, 25))
open("proj/main.tex", "w").write("\\documentclass{article}\n\\begin{document}\n" + p + "\n\\end{document}\n")
P
cp proj/main.tex before.tex
(cd /tmp && lualatex -interaction=batchmode "$OLDPWD/proj/main.tex" | tail -2)
open -n "/Applications/Realtime Tex Desktop.app" --env RTD_LOG=1 --env RTD_LOG_INPUT=1 --stderr "$PWD/app.err" --stdout "$PWD/app.out" --args "$PWD/proj/main.tex"
sleep 12
pid=$(pgrep -f MacOS/realtime-tex-desktop | head -1); echo "pid $pid"
se() { osascript -e "tell application \"System Events\" to tell (first process whose unix id is $pid) to $1"; }
se 'get {name, position, size} of every window'
se 'set frontmost to true'
se 'set position of window 1 to {0, 30}'; se 'set size of window 1 to {1000, 700}'
n=0
shot() { n=$((n+1)); screencapture -x "out/$n-$1.png"; }
shot start
for i in $(seq 30); do grep -q LayoutUpdate app.err && break; sleep 4; done
sleep 8; shot ready
se 'get {name, position, size} of every window'
state() { echo "$1: input lines $(grep -c '^input:' app.err), edits $(grep -c '^-> .*"cmd":"edit"' app.err), changed $(cmp -s before.tex proj/main.tex && echo no || echo yes)"; }
try() { # name x y letters
  state "before $1"
  cliclick "c:$2,$3"; sleep 1; shot "$1-clicked"
  osascript -e "tell application \"System Events\" to keystroke \"$4\""; sleep 3
  state "after $1"; shot "$1-typed"
}
try visual 450 400 qqq
try visual2 450 480 www
osascript -e 'tell application "System Events" to keystroke "e" using {command down, shift down}'; sleep 5; shot source
try page 750 400 zzz
try code 250 400 xxx
try page2 750 480 vvv
diff before.tex proj/main.tex | grep -o '[qwzxv]\{3\}' | sort | uniq -c
grep '^input:' app.err | cut -c1-150 | head -20
