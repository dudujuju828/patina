# The ideal case

What Patina should be when it is finished, and why. The reasoning behind it is in
[conversation.md](conversation.md); what exists today is in [status.md](status.md).

## One sentence

**Patina is to surfaces what Sculta is to shapes**: a tiny, fast, strict material language that an AI
agent writes as text, that bakes standard PBR texture maps in milliseconds, and that reports numbers
after every step so the agent can tell, without looking, whether the surface is right.

## Why procedural, and why now

- **Procedural materials are already programs.** Substance Designer graphs and Blender node trees are
  programs drawn as boxes. Research groups have shown language models can write them (VLMaterial,
  MultiMat, MaterialApprentice, LL3M), but no shipped product does it, and the existing formats are
  verbose XML or Python that agents get wrong.
- **A program avoids the open problems of diffusion texturing by construction.** Roughness and metalness
  are authored values, not guesses from lit pixels, so they relight correctly. Periodic noise has no
  seams. Parameters stay editable. One shared recipe keeps a whole asset set consistent in style.
- **It fits the same territory code-first modelling already wins**: hard-surface, environment and
  stylised assets, which is most of a game's asset count.

## The five principles (copied from Sculta)

| Principle | What it means for materials | Gap it fills today |
|---|---|---|
| **1. Short text** | A pipe language: `noise(8) \| ramp("#3d5a2a", "#6b7a3a")`. One screen of spec (`patina spec`). | Node graphs; huge XML; verbose Python |
| **2. Named by meaning** | Placement words from geometry: `up`, `crevice`, `edge`, `sheltered`, `near_ground`, `along` (branch direction), and Sculta's face tags (`top`, `bevel`, `side`). | Hand-painted masks; hand-wired curvature nodes |
| **3. A report after every step** | Physical validity, seam score, mask coverage, texel density, expected ranges per material kind, match against a reference photo, and renders under several lights. | Tools return a picture, and AIs judge pictures badly |
| **4. Strict** | Refuse a material that can't exist (albedo too dark or bright, half-metal surfaces, seams in a "tiling" texture) and say why, with a nonzero exit code and no files written. | Tools output anything |
| **5. Fast** | One small binary, no licence server, bake 1–2K maps in well under a second, deterministic output. | Licensed desktop apps, second-long start-ups |

## The language

```
# Comments start with #. Values: numbers, "strings"/"#hex colours", fields, colours, materials.
rock   = stone(scale=4, seed=2)                         # a named recipe from the standard library
growth = moss(clump=0.03)                               # sizes in metres
where  = cavity(rock | height_of, 0.04) | threshold(0.45, soft=0.08)
out    = rock | layer(growth, where) | wet(0.2)
```

- **Fields** are grayscale images (0..1); **colours** are RGB images; **materials** bundle colour,
  roughness, metalness and height (normals are derived). Arithmetic broadcasts between them.
- `a | f(x)` means `f(a, x)`, so chains read left to right.
- `def name(param=default) = expression` defines recipes; the standard library (stone, moss, bark,
  plaster, iron, rust...) is written in Patina itself, so agents can read and copy it.
- Every pattern is **periodic** (integer frequencies), so maps tile by construction, and every pattern
  output is normalised to 0..1, so agents can reason about ranges.

## Materials by kind

Every material is the same channels; the kind decides the patterns, scale, placement and **checks**:

- **Matte** is a value (roughness 0.75–1.0), not a pattern. Polished is 0.0–0.35. Wet lowers roughness
  and darkens colour.
- **Moss** is clumpy at two scales, very rough, slightly translucent, and placed by rules (up, crevices,
  shade, near the ground) with soft edges.
- **Bark** runs along the branch: plates and fissures stretched in one direction, strong height, lichen
  layers.
- **Metal** is all-or-nothing metalness with bright reflectance; rust is a rough non-metal layer on top.

Each kind carries expected ranges (from scanned material libraries) that the report checks: moss isn't
neon, matte stone isn't glossy, bark fissures follow the branch.

## Beyond flat tiles (the finished version)

1. **On models.** Read a mesh (GLB, or Sculta's output with its face tags), compute curvature, occlusion
   and orientation, and resolve placement words to real surfaces. Bake into the model's UVs (Sculta's
   `unwrap()`), or project triplanar to avoid UVs for stone and moss.
2. **Materials by meaning on parts**: "worn brass on every handle, oiled oak on the body", resolved
   through face tags or segmentation tools.
3. **A verifier that renders under several lights** (HDRIs), compares against a reference photo, and
   flags roughness or metal values that only look right under one light.
4. **Unique detail as one masked layer**: an image-model pass (delit) for logos, inscriptions or story
   wear becomes a layer inside the program, so the program stays the source of truth.
5. **Engine output**: PBR maps in a GLB, plus MaterialX/OpenPBR, which Unreal, Unity, Blender and
   film renderers read.
6. **Geometry where textures stop**: turn a thick-moss mask into fur shells or cards, and bark height into
   displacement, for close-up shots.
7. **An MCP server** with a handful of tools (`eval`, `inspect`, `export`), mirroring Sculta's.

## What it deliberately is not

- Not an image generator. Unique painted detail comes from image models, as a layer.
- Not a renderer. Previews are for checking; final images come from engines.
- Not a node-graph GUI. Text is the interface; a viewer may come later.
