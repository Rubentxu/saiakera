#!/usr/bin/env python3
"""SAI-025 analysis: CPU oracle (evidence/*.json) vs Bevy integer-ID GPU
spike output (spike/evidence/sai025-*.jsonl). Run from the saiakera repo
root (the worktree):

    python3 spike/analyze025.py
"""
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent  # saiakera repo root (worktree)
EV = ROOT / 'spike' / 'evidence'


def load_pairs(name):
    startup, pairs = None, {}
    for line in (EV / name).read_text().splitlines():
        if not line.strip():
            continue
        r = json.loads(line)
        if r['row'] == 'startup':
            startup = r
        elif r['row'] == 'pair':
            pairs[(r['end_cm'], r['frame'])] = r
    return startup, pairs


def load_rows(name):
    return [json.loads(l) for l in (EV / name).read_text().splitlines() if l.strip()]


# CPU oracle: F71-F73 samples at 500 (near) and 550 (after).
cpu = {}
for end, name in [(500, 'near'), (550, 'after')]:
    d = json.loads((ROOT / 'evidence' / f'{name}.json').read_text())
    for s in d['samples']:
        if s['frame'] in (71, 72, 73):
            cpu[(end, s['frame'])] = s

_, seq = load_pairs('sai025-sequential.jsonl')
_, reo = load_pairs('sai025-reordered.jsonl')
sweep = load_rows('sai025-sweep12.jsonl')
two = [r for r in load_rows('sai025-two-obstacles.jsonl') if r['row'] == 'two_obstacles'][0]
lims = [r for r in load_rows('sai025-limitations.jsonl') if r['row'] == 'limitation']
plan = json.loads((ROOT / 'evidence' / 'plan.json').read_text())
cpu_cand = {c['end_cm']: c for c in plan['candidates']}


def pct(i, v):
    return 100.0 * v / i if i else 0.0


print('AC1 | CPU vs GPU (integer-ID mask), F71-F73 x 500/550 cm')
print('end F | CPU iso/vis % | GPU iso/vis % | dIso dVis dpp | CPU occ depth_cm | GPU occ depth cm')
maxdp = 0.0
maxdd = 0.0
for end in (500, 550):
    for f in (71, 72, 73):
        c = cpu[(end, f)]
        g = seq[(end, f)]
        cp, gp = pct(c['isolated_px'], c['visible_px']), g['pct']
        maxdp = max(maxdp, abs(gp - cp))
        cdep = c['occlusion']['depth_cm'] if c.get('occlusion') else None
        gdep = g['occ_depth_cm']
        if cdep is not None and gdep is not None:
            maxdd = max(maxdd, abs(gdep - cdep))
        print(f"{end} {f} | {c['isolated_px']} {c['visible_px']} {cp:.4f} | "
              f"{g['iso_px']} {g['vis_px']} {gp:.4f} | {g['iso_px']-c['isolated_px']:+d} "
              f"{g['vis_px']-c['visible_px']:+d} {gp-cp:+.4f} | {cdep} | {gdep}")
unk = sum(g['unknown_iso'] + g['unknown_vis'] for g in seq.values())
print(f"max |dpp| = {maxdp:.4f} pp; max |depth diff| = {maxdd:.1f} cm; unknown-ID pixels (6 pairs) = {unk}")
print('background ID 0 vs actors 1/2/3: by construction; unknown=0 proves exact byte decoding')

print()
print('AC2 | twelve Puerto variants: CPU (evidence/plan.json) vs GPU sweep12')
print('end | CPU passed reveal_min% (frame) | GPU passed reveal_min% (frame) | dpp at F72 | depth CPU/GPU cm')
gpu_sweep = {r['end_cm']: r for r in sweep if r['row'] == 'sweep_end'}
gpu_valid = [r['end_cm'] for r in sweep if r['row'] == 'sweep_end' and r['passed']]
summary = [r for r in sweep if r['row'] == 'sweep_summary'][0]
maxdp2 = 0.0
for end in sorted(cpu_cand):
    c = cpu_cand[end]
    g = gpu_sweep[end]
    cpu_f72 = c['reveal_min_pct']  # plan reports the minimum at frame 72 for all 12
    gpu_f72 = pct(g['f72_iso'], g['f72_vis'])
    maxdp2 = max(maxdp2, abs(gpu_f72 - cpu_f72))
    cdep = c['first_failure_occlusion']['depth_cm'] if c.get('first_failure_occlusion') else None
    print(f"{end} | {c['passed']} {c['reveal_min_pct']:.4f} (F{c['reveal_min_pct_frame']}) | "
          f"{g['passed']} {g['reveal_min_pct']:.4f} (F{g['reveal_min_frame']}) | "
          f"{gpu_f72-cpu_f72:+.4f} | {cdep}/{g['f72_occ_depth_cm']} | failed CPU/GPU {c['failed_frames']}/{g['failed_frames']}")
cpu_valid = sorted(e for e, c in cpu_cand.items() if c['passed'])
print(f"valid CPU {cpu_valid} vs GPU {gpu_valid}: equal={cpu_valid == gpu_valid}")
print(f"GPU choice {summary['choice_cm']} (CPU patch 550); 500 cm: GPU failed_frames="
      f"{gpu_sweep[500]['failed_frames']} first={gpu_sweep[500]['first_failure']} "
      f"(CPU {cpu_cand[500]['failed_frames']}/{cpu_cand[500]['first_failure']})")
print(f"max |dpp| at F72 over 12 ends = {maxdp2:.4f} pp")

print()
print('AC3 | reordered vs sequential identity (take-end, frame) -> (iso, vis, occ, depth)')
same = all(
    (seq[k]['iso_px'], seq[k]['vis_px'], seq[k]['occ_pier_px'], seq[k]['occ_depth_cm'])
    == (reo[k]['iso_px'], reo[k]['vis_px'], reo[k]['occ_pier_px'], reo[k]['occ_depth_cm'])
    for k in seq)
print(f"all 6 pairs identical under reordering: {same}")
for lim in lims:
    print(f"limitation: {lim['kind']} status={lim['status']}")

print()
print('AC4 | two obstacles (F72 @500 cm): front-ID breakdown, no double count')
occ_front = two['occ_a_front_px'] + two['occ_b_front_px']
print(f"iso={two['iso_px']} vis={two['vis_px']} occA_front={two['occ_a_front_px']} "
      f"occB_front={two['occ_b_front_px']} sum={two['vis_px'] + occ_front} sum_ok={two['sum_ok']}")
print(f"alone: A={two['occ_a_alone_px']} B={two['occ_b_alone_px']} both-cover overlap="
      f"{two['overlap_both_cover_px']}; naive sum={two['occ_a_alone_px'] + two['occ_b_alone_px']} "
      f"vs front-partition occluded={occ_front} (overlap counted once, to nearer B)")
print(f"alone identity ok={two['alone_minus_overlap_ok']}; depths cm A={two['depth_a_cm']} "
      f"B={two['depth_b_cm']} (B nearer); unknown={two['unknown_iso']}/{two['unknown_vis']}")

print()
su, _ = load_pairs('sai025-sequential.jsonl')
print(f"arranque_ms={su['arranque_ms']:.1f} sphere_tris={su['sphere_tris']} "
      f"cuboid_tris={su['cuboid_tris']} budget={su['tri_budget_per_asset']} "
      f"adapter={su['adapter']['name']} {su['adapter']['driver_info']}")
