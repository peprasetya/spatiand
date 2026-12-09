#!/usr/bin/env python3
"""bsdnew.py <old map files> <new map files> <src> [--apply]: the BSD widenings of the new FreeBSD port that the old
one had not (same file, same line), placed in this tree as bsd-map.py places them, only on a line that is still
exactly Linux's (never widened twice). Prints each."""
import os,re,sys,importlib.util
spec=importlib.util.spec_from_file_location("bsdmap",os.path.join(os.path.dirname(os.path.abspath(__file__)),"bsd-map.py")); bm=importlib.util.module_from_spec(spec); spec.loader.exec_module(bm)
def pairs(files):
    out={}
    for name in sorted(os.listdir(files)):
        if not name.startswith("patch-"): continue
        path,hs=bm.hunks(open(os.path.join(files,name),errors="replace").read())
        if not path or not path.endswith((".cc",".h",".mm")): continue
        for old_block,new_block,start in hs:
            for old,new in bm.pairs_of(old_block,new_block):
                if "IS_BSD" not in new or "IS_BSD" in old: continue
                if re.search(r"IS_FREEBSD|IS_OPENBSD",new) or bm.BSD.sub("",new)!=old: continue
                out.setdefault(path,[]).append((old,new,start))
    return out
old=pairs(sys.argv[1]); new=pairs(sys.argv[2]); src=sys.argv[3]; apply="--apply" in sys.argv
n=0
for path in sorted(new):
    inui=path.startswith(bm.DIRS) and not path.startswith(bm.EXCLUDE)
    had=[o for o,_,_ in old.get(path,[])]
    target=os.path.join(src,path)
    if not os.path.exists(target): continue
    L=open(target).read().split("\n"); ch=False
    for o,nw,start in new[path]:
        if o in had: had.remove(o); continue      # the old map had it: decided at the time
        cands=[i for i,l in enumerate(L) if l==o]
        if not cands: continue                      # already widened, or not in this tree
        i=min(cands,key=lambda k:abs(k-start))
        macfirst=bool(bm.MAC_FIRST.search(o)) or bm.chain_takes_mac_first(L,i)
        tag="UI " if inui else "out"
        print(f"{tag}{' MACFIRST' if macfirst else ''} {path}:{i+1}: {o.strip()[:110]}")
        n+=1
        if apply and inui and not macfirst:
            L[i]=nw.replace("BUILDFLAG(IS_BSD)","BUILDFLAG(IS_MAC_LINUX_UI)"); ch=True
    if ch: open(target,"w").write("\n".join(L))
print(n,"new widenings")
