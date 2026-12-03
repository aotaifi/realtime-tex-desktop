# Shows failing tests as annotations, which can be read without signing in to GitHub.
import re, sys

log = open(sys.argv[1], errors="replace").read()
parts = re.findall(r"^---- (\S+) stdout ----\n(.*?)(?=^---- |^failures:|\Z)", log, re.S | re.M)
if not parts:
    parts = [("build", log[-3000:])]
names = " ".join(n for n, _ in parts)
out = [("all: %d" % len(parts), names)]
size = 1 + len(parts) // 8
for i in range(0, len(parts), size):
    group = parts[i:i + size]
    out.append((group[0][0], "\n\n".join(n + "\n" + t[:3600 // size] for n, t in group)))
for title, text in out:
    text = text.replace("%", "%25").replace("\r", "").replace("\n", "%0A")
    print("::error title=%s::%s" % (title.replace(":", "."), text))
