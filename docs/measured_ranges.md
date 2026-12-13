# Measured material ranges

Patina warns when a material's numbers fall outside what its `kind` usually has: mean roughness, mean
brightness, top-1% saturation, metalness. Until 0.8.0 those bands were set by hand. They are now
measured from real scanned materials.

## Where the numbers come from

Every CC0 material of two public libraries, at 1K:

- **ambientCG** (ambientcg.com): 2,032 materials downloaded (of 2,062 listed; the rest offer no
  1K PNG), 1,934 measured; colour, roughness and metalness maps.
- **Poly Haven** (polyhaven.com): 875 textures, 865 measured; diffuse, roughness and metal maps.

Both are CC0 (public domain); thanks to both projects. The scans are not part of this repository:
[tools/fetch_scans.py](../tools/fetch_scans.py) downloads them (about 32 GB of downloads, 4.9 GB
kept on disk), and
[tools/measure_scans.py](../tools/measure_scans.py) measures them and writes the table below and the
rows in `src/report.rs`.

MatSynth (4,000+ materials on Hugging Face) was left out: it is about 430 GB, and most of it is these
same two libraries.

## How they are measured

Each material is measured exactly as Patina measures its own: colour on a 256 x 256 grid, brightness
as sRGB luma x 255, saturation as (max - min) / max per pixel, roughness as the roughness map's mean.

Overlay decals (fingerprints, scratches, imperfections) and cut-outs (leaves, signs, grates: pure
black wherever an opacity map hides them) are left out: they are not surface colour. That leaves
2,799 materials.

A material's kind comes from the words of its own name (`Rock030`, `bark_willow_02`,
`forest_leaves_02`), with exclusions so that `cobblestone_moss` is not moss and `WoodFloor041` is not
raw wood. Tags were tried first and were too loose (a cobblestone tagged "moss" is not moss).

A kind's band is the **5th to 95th percentile** across its scans for roughness and brightness, and the
**90th percentile** for the saturation cap, rounded outward: nine in ten real scans of that kind pass.
Kinds with fewer than 20 scans, and the generic kinds (`matte`, `polished`, `scale`), keep their
hand-set bands.

## The table

| Kind | Scans | Brightness p5 / p50 / p95 (sRGB) | Roughness p5 / p50 / p95 | Top-1% saturation, p90 |
|---|---|---|---|---|
| stone | 167 | 57 / 105 / 169 | 0.44 / 0.66 / 0.90 | 0.63 |
| brick | 199 | 68 / 120 / 166 | 0.50 / 0.65 / 0.95 | 0.75 |
| concrete | 144 | 63 / 109 / 175 | 0.51 / 0.77 / 0.95 | 0.52 |
| plaster | 32 | 102 / 139 / 212 | 0.54 / 0.85 / 0.95 | 0.52 |
| wood | 232 | 36 / 100 / 164 | 0.36 / 0.57 / 0.89 | 0.83 |
| bark | 39 | 63 / 108 / 158 | 0.53 / 0.71 / 0.96 | 0.69 |
| moss | 4 | 71 / 83 / 122 | 0.53 / 0.61 / 0.62 | 0.86 |
| foliage | 13 | 66 / 114 / 151 | 0.28 / 0.70 / 0.86 | 0.81 |
| ground | 167 | 70 / 124 / 187 | 0.46 / 0.59 / 0.94 | 0.72 |
| sand | 17 | 80 / 106 / 134 | 0.74 / 0.90 / 0.98 | 0.58 |
| rust | 21 | 50 / 80 / 123 | 0.50 / 0.82 / 0.93 | 0.94 |
| metal | 107 | 69 / 172 / 247 | 0.08 / 0.28 / 0.62 | 0.62 |
| fabric | 170 | 29 / 94 / 213 | 0.40 / 0.69 / 0.88 | 0.93 |
| asphalt | 93 | 58 / 70 / 132 | 0.52 / 0.71 / 0.92 | 0.54 |
| snow | 31 | 127 / 221 / 237 | 0.37 / 0.71 / 0.91 | 0.35 |
| (all non-metal) | 2606 | 50 / 117 / 201 | 0.21 / 0.62 / 0.93 | 0.80 |

Brightness is the material's mean; the percentiles are across the scans of that kind. "Top-1%
saturation" is each scan's 99th-percentile saturation; the band's cap is its 90th percentile.

## What it changed

- **Stone** was 45..200 sRGB and roughness 0.55..1.0; real stone is 55..170 and 0.40..0.90. Its
  saturation cap was 0.45, which nearly half of real stone scans exceed; it is now 0.65.
- **Wood** 40..200 became 35..165 (real wood is darker than the old band assumed); **bark** 25..140
  became 60..160; **plaster** 100..240 became 100..215, roughness down to 0.50; **rust** 35..160 became
  45..125.
- **Metal** roughness 0.05..0.8 became 0.05..0.65. Its brightness floor (sRGB 120) is kept on
  physical grounds: every bare metal reflects over half the light; scanned metal reads darker only
  where dirt and oxide are still marked as metal.
- **New kinds**: `brick`, `concrete`, `ground` (soil, mud, forest floor), `fabric` (cloth, carpet,
  leather), `asphalt`, `snow`.
- **Kept hand-set**: `moss` (4 scans) and `foliage` (13), `sand` not added (17), and the generic
  `matte`, `polished`, `scale`.
- **The overall brightness rule.** The old rule refused any material with over 10% of its non-metal
  colour outside sRGB 30..240. Measured, 5.6% of real non-metal scans would have been refused: black
  rubber, leather and tiles, white porcelain, office ceilings, snow. Now only colour outside **15..245**
  on over 10% is refused (98% of real scans pass: what fails is shading painted into the colour), and
  outside 30..240 on over 10% warns.
- Every built-in recipe and example passes the new bands unchanged (`examples/mistakes.pat`, which
  exists to be refused, was made darker so that it still is).

## Limits

- Library roughness maps are partly authored and partly derived from the scan; they are the best
  public evidence, not measurements of the surface.
- Scanned colour maps keep some baked shadow in cracks, so they read a little darker than true albedo.
- The libraries over-represent some surfaces (pavements, floors) and under-represent others (moss,
  foliage): a kind with few scans has a less certain band.
