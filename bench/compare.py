"""Time a Blender Cycles bake against `patina apply` on the same model (whole processes, best of N).

usage: python bench/compare.py <blender.exe> <patina binary> [sizes...]
Run from the repository root. Blender bakes colour, roughness and normal for every part of
bench/models/bench.glb with a procedural node material (bench/blender_bake.py); Patina applies
bench/stone_like.pat to the same parts at the same size.
"""
import os, statistics, subprocess, sys, tempfile, time

blender, patina = sys.argv[1], sys.argv[2]
sizes = [int(s) for s in sys.argv[3:]] or [1024, 2048]
model = os.path.abspath("bench/models/bench.glb")
out = tempfile.mkdtemp(prefix="patina_bench_")


def wall(cmd, n):
    ts = []
    for _ in range(n):
        t = time.perf_counter()
        r = subprocess.run(cmd, capture_output=True, text=True)
        ts.append(time.perf_counter() - t)
        if r.returncode != 0:
            sys.exit(r.stderr[-800:] + r.stdout[-800:])
    return min(ts), statistics.median(ts)


print("| Size | Blender Cycles bake (process) | patina apply (process) | Faster |")
print("|---|---|---|---|")
for size in sizes:
    b = wall([blender, "-b", "-P", "bench/blender_bake.py", "--", model, os.path.join(out, f"b{size}"), str(size), "1", "CPU"], 3)
    p = wall([patina, "apply", model, "--map", "*=bench/stone_like.pat", "--no-preview", "--size", str(size), "--material-size", str(size), "--out", os.path.join(out, f"p{size}.glb")], 5)
    print(f"| {size} px | {b[0]:.2f} s | {p[0] * 1000:.0f} ms | {b[0] / p[0]:.0f}x |")
