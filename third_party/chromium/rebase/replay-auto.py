#!/usr/bin/env python3
"""Settles the conflict hunks a rule settles, in $CARRY_STATE/work: both sides added at one place (the
base side empty) -> both, the new tag's first, the patch's after; the patch only added lines beside a
block the new tag changed -> that block with the added lines. Says each in resolve.log."""
import os, sys
W = os.environ['CARRY_STATE']
commit = open(W + '/conflict.commit').read().strip()
left = 0
for root, _, names in os.walk(W + '/work'):
    for name in names:
        path = os.path.join(root, name); rel = os.path.relpath(path, W + '/work')
        try: lines = open(path, encoding='utf-8').read().split('\n')
        except UnicodeDecodeError: left += 1; continue
        out, i, n = [], 0, 0
        while i < len(lines):
            if lines[i].startswith('<<<<<<< '):
                b = next(j for j in range(i, len(lines)) if lines[j].startswith('||||||| '))
                m = next(j for j in range(b, len(lines)) if lines[j] == '=======')
                e = next(j for j in range(m, len(lines)) if lines[j].startswith('>>>>>>> '))
                ours, base, theirs = lines[i+1:b], lines[b+1:m], lines[m+1:e]
                if not [l for l in base if l.strip()]:
                    out += ours + theirs; n += 1
                    open(W + '/resolve.log', 'a').write(f'{commit[:10]} {rel}: both added at one place, both kept ({len(ours)}+{len(theirs)} lines)\n')
                elif (at := next((k for k in range(len(theirs) - len(base) + 1) if theirs[k:k+len(base)] == base), None)) is not None:
                    # The patch only added lines beside a block the new tag changed.
                    out += theirs[:at] + ours + theirs[at+len(base):]; n += 1
                    open(W + '/resolve.log', 'a').write(f'{commit[:10]} {rel}: the patch added beside a block upstream changed: upstream\'s block ({len(ours)} lines) with the added lines ({len(theirs)-len(base)})\n')
                else:
                    out += lines[i:e+1]; left += 1
                i = e + 1
            else:
                out.append(lines[i]); i += 1
        open(path, 'w', encoding='utf-8').write('\n'.join(out))
print('left', left); sys.exit(1 if left else 0)
