"""Measure scanned PBR materials the way Patina's checks measure a material, and summarise by kind.

    python tools/measure_scans.py --scans <folder from fetch_scans.py> --out <stats.json> [--table]

Overlay decals and cut-outs (over 5% pure black, hidden by an opacity map) are left out.
Per material (colour read on a 256 x 256 grid, like src/report.rs):
  L        mean brightness: sRGB luma x 255 (0.2126 R + 0.7152 G + 0.0722 B of the sRGB values)
  sat99    top-1% saturation, (max - min) / max per pixel
  rough    mean roughness; metal: mean metalness (0 when the library ships no metal map)
  dark/bright  share of non-metal pixels below sRGB 30 / above 240
Kinds are assigned from the words of each asset's name (KIND_TAGS below); a material can fall in none.
--table prints, per kind, the 5th / 50th / 95th percentiles across materials: the ranges a check
should accept so that nine in ten real scans pass.
"""
import argparse, glob, json, os, sys
import numpy as np
from PIL import Image

# Kinds come from the words of the asset's own name (ambientCG: "Rock030", "Moss002", "Planks012";
# Poly Haven: "bark_willow", "forest_leaves_02"), which name the surface far more reliably than tags
# (a cobblestone tagged "moss" is not moss). A material is a kind if its name has one of the words and
# none of the excluded ones.
KIND_TAGS = {
    "stone": ({"rock", "rocks", "stone", "cliff", "boulder", "granite", "sandstone", "limestone", "slate", "basalt", "cobblestone"}, {"tiles", "tile", "brick", "bricks", "painted", "marble", "paving", "pavingstones", "floor", "wall", "grass", "moss", "mossy", "sand", "ground", "mud"}),
    "brick": ({"brick", "bricks"}, {"painted", "floor"}),
    "concrete": ({"concrete"}, {"painted", "tiles", "metal", "moss"}),
    "plaster": ({"plaster", "stucco"}, {"painted", "tiles", "brick", "bricks"}),
    "wood": ({"wood", "planks", "plank", "timber", "log"}, {"painted", "bark", "floor", "parquet", "veneer", "metal", "tiles", "chips", "fine"}),
    "bark": ({"bark"}, {"painted"}),
    "moss": ({"moss"}, {"rock", "rocks", "stone", "brick", "bricks", "wood", "roof", "concrete", "cobblestone", "ground", "floor", "wall", "path"}),
    "foliage": ({"leaves", "leaf", "grass", "foliage", "hedge", "ivy"}, {"dry", "forest", "forrest", "path", "rock", "rocks", "gravel", "ground", "cobblestone", "sand", "mud", "aerial", "stone", "scattered", "floor"}),
    "ground": ({"ground", "soil", "dirt", "mud", "forest", "forrest"}, {"rock", "rocks", "brick", "tiles", "aerial"}),
    "sand": ({"sand"}, {"rock", "rocks", "stone", "sandstone", "paving", "concrete", "aerial"}),
    "rust": ({"rust", "rusty", "corroded"}, {"painted"}),
    "metal": ({"metal", "steel", "iron", "aluminium", "aluminum", "copper", "brass", "chrome", "gold", "silver", "bronze"}, {"rust", "rusty", "painted", "wood", "corroded", "plates"}),
    "fabric": ({"fabric", "cloth", "carpet", "leather", "denim", "wool", "linen", "velvet"}, {"metal", "wood"}),
    "asphalt": ({"asphalt", "tarmac", "road"}, {"lines", "aerial", "painted"}),
    "snow": ({"snow"}, set()),
}


def name_words(name):
    """'PavingStones138' -> {'paving', 'stones', 'pavingstones'}; 'bark_willow_02' -> {'bark', 'willow'}."""
    import re
    parts = re.findall(r"[A-Z]?[a-z]+|[A-Z]+(?![a-z])", name.replace("_", " ").replace("-", " "))
    words = {p.lower() for p in parts}
    for chunk in re.split(r"[_\-\s\d]+", name):
        if chunk:
            words.add(chunk.lower())
    return words


def lum(c):
    return (0.2126 * c[..., 0] + 0.7152 * c[..., 1] + 0.0722 * c[..., 2]) * 255.0


def load(path, mode):
    im = Image.open(path).convert(mode)
    n = 256
    return np.asarray(im.resize((n, n), Image.BOX), dtype=np.float32) / 255.0


def find(d, key):
    hits = [f for f in glob.glob(os.path.join(d, "*")) if key in os.path.basename(f) and not f.endswith(".json")]
    return hits[0] if hits else None


def kinds_of(name):
    t = name_words(name)
    return [k for k, (yes, no) in KIND_TAGS.items() if t & yes and not t & no]


# Overlay maps (decals of dirt, prints and scratches over another surface), not materials.
OVERLAYS = {"fingerprints", "surfaceimperfections", "imperfections", "scratches", "smear", "smears", "decal", "decals", "leaking", "chip", "chips", "footprint", "footprints", "stain", "stains"}


def measure(d):
    meta = json.load(open(os.path.join(d, "meta.json"), encoding="utf-8"))
    if name_words(meta["id"]) & OVERLAYS:
        return None
    col = find(d, "_Color")
    if not col:
        return None
    c = load(col, "RGB")
    L = lum(c)
    if (L < 1.5).mean() > 0.05:
        return None  # a cut-out (leaves, signs, grates): pure black wherever its opacity map hides it
    mx, mn = c.max(-1), c.min(-1)
    sat = np.where(mx > 1e-4, (mx - mn) / np.maximum(mx, 1e-4), 0.0)
    r = find(d, "_Roughness")
    m = find(d, "_Metalness")
    rough = float(load(r, "L").mean()) if r else None
    metal_map = load(m, "L") if m else np.zeros(L.shape, np.float32)
    nonmetal = metal_map < 0.5
    nm = max(int(nonmetal.sum()), 1)
    tags = list(meta.get("tags", [])) + ([meta["category"]] if isinstance(meta.get("category"), str) and meta["category"] else list(meta.get("category") or []))
    return {
        "library": meta["library"],
        "id": meta["id"],
        "kinds": kinds_of(meta["id"]),
        "L": round(float(L.mean()), 2),
        "L_p01": round(float(np.percentile(L, 1)), 2),
        "L_p99": round(float(np.percentile(L, 99)), 2),
        # The overall check fails a material when over 10% of its non-metal pixels are outside the
        # floor..ceiling: these are the values each scan would need.
        "L_p10": round(float(np.percentile(L[nonmetal], 10)), 2) if nonmetal.any() else None,
        "L_p90": round(float(np.percentile(L[nonmetal], 90)), 2) if nonmetal.any() else None,
        "sat99": round(float(np.percentile(sat, 99)), 3),
        "sat50": round(float(np.percentile(sat, 50)), 3),
        # Saturation of the pixels bright enough for it to mean something (L >= 40).
        "sat99_lit": round(float(np.percentile(sat[L >= 40], 99)), 3) if (L >= 40).any() else None,
        "chroma99": round(float(np.percentile(mx - mn, 99)), 3),
        "rough": None if rough is None else round(rough, 3),
        "metal": round(float(metal_map.mean()), 3),
        "dark": round(float(((L < 30) & nonmetal).sum() / nm), 4),
        "bright": round(float(((L > 240) & nonmetal).sum() / nm), 4),
        "tags": tags,
    }


def table(rows):
    def pct(v, q):
        return float(np.percentile(np.array(v, dtype=np.float64), q)) if v else float("nan")

    out = {}
    print(f"{'kind':10s} {'n':>4s} | {'L p5':>6s} {'p50':>6s} {'p95':>6s} | {'rough p5':>8s} {'p50':>5s} {'p95':>5s} | {'sat99 p95':>9s} | {'metal p50':>9s}")
    for k in list(KIND_TAGS) + ["(all non-metal)"]:
        if k == "(all non-metal)":
            rs = [r for r in rows if r["metal"] < 0.5]
        else:
            rs = [r for r in rows if k in r["kinds"]]
            if k != "metal":
                rs = [r for r in rs if r["metal"] < 0.5]
            else:
                rs = [r for r in rs if r["metal"] >= 0.5]
        Ls = [r["L"] for r in rs]
        ro = [r["rough"] for r in rs if r["rough"] is not None]
        sa = [r["sat99"] for r in rs]
        me = [r["metal"] for r in rs]
        out[k] = {"n": len(rs), "L": [pct(Ls, q) for q in (5, 50, 95)], "rough": [pct(ro, q) for q in (5, 50, 95)], "sat99_p90": pct(sa, 90), "sat99_p95": pct(sa, 95), "metal_p50": pct(me, 50)}
        o = out[k]
        print(f"{k:10s} {o['n']:4d} | {o['L'][0]:6.0f} {o['L'][1]:6.0f} {o['L'][2]:6.0f} | {o['rough'][0]:8.2f} {o['rough'][1]:5.2f} {o['rough'][2]:5.2f} | {o['sat99_p95']:9.2f} | {o['metal_p50']:9.2f}")
    nm = [r for r in rows if r["metal"] < 0.5]
    print(f"\nnon-metal pixels darker than sRGB 30: median material {pct([r['dark'] for r in nm], 50):.3%}, 95th pct material {pct([r['dark'] for r in nm], 95):.2%}")
    print(f"1st-percentile brightness per material: 5th pct {pct([r['L_p01'] for r in nm], 5):.0f}, median {pct([r['L_p01'] for r in nm], 50):.0f}")
    p10 = [r["L_p10"] for r in nm if r["L_p10"] is not None]
    p90 = [r["L_p90"] for r in nm if r["L_p90"] is not None]
    for q in (1, 2, 5):
        print(f"floor/ceiling that {100 - q}% of non-metal scans pass (<=10% of pixels outside): {pct(p10, q):.0f} .. {pct(p90, 100 - q):.0f}")
    passing = sum(1 for r in nm if r["dark"] + r["bright"] <= 0.10) / max(len(nm), 1)
    print(f"non-metal scans that pass Patina's sRGB 30..240 check (<=10% of pixels outside): {passing:.1%}")
    out["_overall_pass_30_240"] = passing
    out["_overall"] = {"floor": {q: pct(p10, q) for q in (1, 2, 5)}, "ceiling": {q: pct(p90, 100 - q) for q in (1, 2, 5)}}
    return out


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--scans", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--table", action="store_true")
    ap.add_argument("--markdown", help="also write the per-kind table as Markdown to this file")
    ap.add_argument("--rust", help="also write the kind rows for src/report.rs to this file")
    a = ap.parse_args()
    dirs = sorted(d for d in glob.glob(os.path.join(a.scans, "*", "*")) if os.path.exists(os.path.join(d, "meta.json")))
    rows = []
    for i, d in enumerate(dirs):
        try:
            r = measure(d)
        except Exception as e:
            print(f"skip {d}: {e}", file=sys.stderr)
            continue
        if r:
            rows.append(r)
        if (i + 1) % 250 == 0:
            print(f"  {i + 1}/{len(dirs)}", file=sys.stderr, flush=True)
    summary = table(rows) if (a.table or a.markdown or a.rust) else None
    if a.rust:
        import math
        down = lambda x, s: math.floor(x / s) * s
        up = lambda x, s: math.ceil(x / s) * s
        lines = []
        for k, o in summary.items():
            if k.startswith("_") or k.startswith("(") or o["n"] < 20:
                continue
            rlo, rhi = max(0.0, down(o["rough"][0], 0.05)), min(1.0, up(o["rough"][2], 0.05))
            llo, lhi = down(o["L"][0], 5), min(255, up(o["L"][2], 5))
            smax = min(1.0, up(o["sat99_p90"], 0.05))
            lines.append(f'    ("{k}", ({rlo:.2f}, {rhi:.2f}), ({llo:.1f}, {lhi:.1f}), {"true" if k == "metal" else "false"}, {smax:.2f}), // {o["n"]} scans')
        open(a.rust, "w", encoding="utf-8").write("\n".join(lines) + "\n")
    if a.markdown:
        libs = sorted({r["library"] for r in rows})
        md = [f"| Kind | Scans | Brightness p5 / p50 / p95 (sRGB) | Roughness p5 / p50 / p95 | Top-1% saturation, p90 |", "|---|---|---|---|---|"]
        for k, o in summary.items():
            if k.startswith("_"):
                continue
            if o["n"] == 0:
                continue
            md.append(f"| {k} | {o['n']} | {o['L'][0]:.0f} / {o['L'][1]:.0f} / {o['L'][2]:.0f} | {o['rough'][0]:.2f} / {o['rough'][1]:.2f} / {o['rough'][2]:.2f} | {o['sat99_p90']:.2f} |")
        open(a.markdown, "w", encoding="utf-8").write("\n".join(md) + "\n")
    json.dump({"materials": rows, "summary": summary}, open(a.out, "w"), indent=0)
    print(f"{len(rows)} materials measured -> {a.out}", file=sys.stderr)
