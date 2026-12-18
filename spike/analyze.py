#!/usr/bin/env python3
"""SAI-024 analysis: CPU oracle (evidence/*.json) vs Bevy GPU spike output
(spike/evidence/*.jsonl). Run from the saiakera repo root:

    python3 spike/analyze.py
"""
import json
import statistics
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent  # saiakera repo root (worktree)
EV = ROOT / 'spike' / 'evidence'

cpu = {}
for end, name in [(500, 'near'), (550, 'after')]:
    d = json.loads((ROOT / 'evidence' / f'{name}.json').read_text())
    for s in d['samples']:
        if s['frame'] in (71, 72, 73):
            cpu[(end, s['frame'])] = (s['isolated_px'], s['visible_px'])


def load(path):
    out, startup = {}, None
    for line in Path(path).read_text().splitlines():
        if not line.strip():
            continue
        r = json.loads(line)
        if r['row'] == 'startup':
            startup = r
        elif r['row'] == 'pair':
            out[(r['end_cm'], r['frame'])] = r
    return startup, out


su1, seq = load(EV / 'sequential.jsonl')
su2, seq2 = load(EV / 'sequential-repeat.jsonl')
_, iso = load(EV / 'isolated-f72.jsonl')
_, reo = load(EV / 'reordered.jsonl')

print('repeat sequential identical to first:', all(
    (seq[k]['iso_red'], seq[k]['vis_red']) == (seq2[k]['iso_red'], seq2[k]['vis_red'])
    for k in seq))

def pct(i, v):
    return 100.0 * v / i

print()
print('end frame | CPU iso vis % | GPU iso vis % | dIso dVis dpct_pp | marginCPU marginGPU (px vs 90%)')
maxdp = 0.0
for end in (500, 550):
    for f in (71, 72, 73):
        ci, cv = cpu[(end, f)]
        gi, gv = seq[(end, f)]['iso_red'], seq[(end, f)]['vis_red']
        cp, gp = pct(ci, cv), pct(gi, gv)
        maxdp = max(maxdp, abs(gp - cp))
        cm = (100 * cv - 90 * ci) / 100
        gm = (100 * gv - 90 * gi) / 100
        print(f'{end} F{f} | {ci} {cv} {cp:.4f} | {gi} {gv} {gp:.4f} | '
              f'{gi-ci:+d} {gv-cv:+d} {gp-cp:+.4f} | {cm:+.0f}px {gm:+.0f}px')
print('max |dpct| pp:', round(maxdp, 4))

print()
print('F72 across modes (iso, vis):')
for end in (500, 550):
    for name, m in [('seq', seq), ('seq-repeat', seq2), ('isolated', iso), ('reordered', reo)]:
        r = m[(end, 72)]
        print(f'  {end} {name}: {r["iso_red"]}, {r["vis_red"]}')

print()
for label, su in [('sequential-1', su1), ('sequential-repeat', su2)]:
    print(label, 'arranque_ms:', round(su['arranque_ms'], 1),
          '(construct', round(su['construct_ms'], 1),
          '+ first_update', round(su['first_update_ms'], 1),
          '+ preroll3', round(su['preroll3_ms'], 1), ')')

for kind in ('iso', 'vis'):
    for t in ('submit_ms', 'gpu_wait_ms', 'read_ms'):
        vals = [r[f'{kind}_{t}'] for r in seq.values()]
        print(f'{kind} {t}: mean {statistics.mean(vals):.3f} ms, max {max(vals):.3f} ms')

print()
print('occluded px (iso-vis): CPU vs GPU')
for end in (500, 550):
    for f in (71, 72, 73):
        ci, cv = cpu[(end, f)]
        gi, gv = seq[(end, f)]['iso_red'], seq[(end, f)]['vis_red']
        print(f'  {end} F{f}: CPU {ci-cv} GPU {gi-gv} d={gi-gv-(ci-cv):+d}')
