# The real app on a Mac: a click on the page and typing, in Visual and in Source.
sw_vers -productVersion; shasum -a 256 dmg/*.dmg
export PATH=/Library/TeX/texbin:$PATH
which lualatex; mkdir -p out proj
hdiutil attach dmg/*.dmg -mountpoint /tmp/vol -nobrowse > /dev/null
cp -R "/tmp/vol/Realtime Tex Desktop.app" /Applications/
xattr -dr com.apple.quarantine "/Applications/Realtime Tex Desktop.app"
python3 - <<'P'
def part(name, n):
    t = ["%s paragraph %d has plain %s words that go on for some lines, so that a click anywhere on the page finds text to put the caret in, and typing has a place to go." % (name, i, name.lower()) for i in range(1, n + 1)]
    open("proj/%s.tex" % name.lower(), "w").write("\\section{File %s}\n\n" % name + "\n\n".join(t) + "\n")
part("Alpha", 4); part("Beta", 4); part("Gamma", 12)
open("proj/main.tex", "w").write("\\documentclass{article}\n\\begin{document}\nWords of the main file.\n\n\\section{Introduction}\n\\input{alpha}\n\\input{beta}\n\\input{gamma}\n\n\\end{document}\n")
P
cp -R proj before
(cd /tmp && lualatex -interaction=batchmode "$OLDPWD/proj/main.tex" >/dev/null; cd "$OLDPWD/proj" && lualatex -output-directory=/tmp -interaction=batchmode main.tex | tail -2)
open -n "/Applications/Realtime Tex Desktop.app" --env RTD_LOG=1 --env RTD_LOG_INPUT=1 --stderr "$PWD/app.err" --stdout "$PWD/app.out" --args "$PWD/proj/${OPEN:-gamma.tex}"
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
state() { echo "$1: input $(grep -c '^input: replace' app.err), edits $(grep '^-> .*"cmd":"edit"' app.err | grep -o '"path":"[^"]*"' | sort | uniq -c | tr -s ' \n' ' ')"; }
try() { # name x y letters
  cliclick "c:$2,$3"; sleep 12; shot "$1-clicked"
  osascript -e "tell application \"System Events\" to keystroke \"$4\""; sleep 3
  state "$1"; shot "$1-typed"
}
cat > scroll.swift <<'P'
import CoreGraphics
import Foundation
for _ in 0..<15 {
  CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: 300, wheel2: 0, wheel3: 0)?.post(tap: .cghidEventTap)
  usleep(30000)
}
P
swiftc scroll.swift -o scroll
up() { cliclick "m:$1,500"; ./scroll; sleep 2; }
try own 400 295 qqq
up 400; shot top
try alpha 400 508 www
shot main-before
try main 250 377 vvv
osascript -e 'tell application "System Events" to keystroke "e" using {command down, shift down}'; sleep 5
up 750; shot source
try beside 800 508 zzz
osascript -e 'tell application "System Events" to keystroke "s" using command down'; sleep 3
state saved
for f in main alpha beta gamma; do echo "$f: $(diff before/$f.tex proj/$f.tex | grep '^>' | grep -o '[qwzv]\{3\}' | tr '\n' ' ')"; done
