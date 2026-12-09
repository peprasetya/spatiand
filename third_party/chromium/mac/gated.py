#!/usr/bin/env python3
"""gated.py <base> [paths...]: for each C++ line added since <base> (work tree), the enclosing preprocessor
conditions that take Linux and not the Mac's Linux UI: IS_LINUX in it, no IS_MAC_LINUX_UI. Grouped per
file and condition."""
import re, subprocess, sys
base = sys.argv[1]
files = subprocess.run(["git","diff","--name-only",base,"--"]+sys.argv[2:],capture_output=True,text=True).stdout.split("\n")
ADD = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@")
def added(f):
    d = subprocess.run(["git","diff","-U0",base,"--",f],capture_output=True,text=True,errors="replace").stdout
    out=set()
    for l in d.split("\n"):
        m=ADD.match(l)
        if m: out.update(range(int(m.group(1)), int(m.group(1))+int(m.group(2) if m.group(2) is not None else "1")))
    return out
for f in files:
    if not re.search(r"\.(cc|h|mm|cpp|inc)$", f): continue
    try: src=open(f,errors="replace").read().split("\n")
    except OSError: continue
    add=added(f); stack=[]; groups={}
    i=0
    while i < len(src):
        line=src[i]; n=i+1
        full=line
        while full.rstrip().endswith("\\") and i+1 < len(src):
            i+=1; full=full.rstrip()[:-1]+" "+src[i]
        s=full.strip()
        m=re.match(r"#\s*(if|ifdef|ifndef|elif|else|endif)\b(.*)", s)
        if m:
            k,c=m.group(1),m.group(2).strip()
            if k in("if","ifdef","ifndef"): stack.append([k+" "+c])
            elif k=="elif" and stack: stack[-1].append("elif "+c)
            elif k=="else" and stack: stack[-1].append("else")
            elif k=="endif" and stack: stack.pop()
        elif n in add and s and not s.startswith("//"):
            bad=[]
            for chain in stack:
                cur=chain[-1]
                if cur=="else":
                    # else of a chain: Linux-only if... skip; report only if earlier branches all exclude linux? keep simple
                    continue
                if "IS_LINUX" in cur and "IS_MAC_LINUX_UI" not in cur and "!BUILDFLAG(IS_LINUX)" not in cur:
                    bad.append(cur)
            if bad: groups.setdefault(" && ".join(bad),[]).append(n)
        i+=1
    for k,v in groups.items():
        print(f"{f} [{k}] lines {v[0]}-{v[-1]} ({len(v)})")
