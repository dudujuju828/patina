# Patina

**An AI-native procedural material language.** An agent writes a few lines of text; Patina bakes
tileable PBR texture maps in milliseconds and prints numbers the agent can check without looking:
whether the colours are physically valid, whether the tile has a seam, how much of it a moss layer
covers, and whether the "moss" is actually moss-like. Physically impossible materials are refused, with
the reason.

> Patina is to surfaces what [Sculta](https://github.com/wrong-nebula/sculta) is to shapes. Sculta
> made modelling AI-native; nothing yet does the same for texturing. Patina is a prototype of that
> idea. It is not affiliated with Sculta.

![Five Patina materials: stone, mossy stone, bark, matte plaster and rusty iron. Each row shows colour, roughness, height and normal maps, then the material on a sphere under two different lights.](docs/images/previews.jpg)

*Each row: colour · roughness · height · normal · sphere under a soft key light · sphere under a low
raking light. Top to bottom: `stone.pat`, `mossy_stone.pat`, `bark.pat`, `plaster.pat`,
`rusty_iron.pat`.*

## Try it

```bash
cargo build --release          # no dependencies; a few seconds
./target/release/patina eval examples/mossy_stone.pat --out out/mossy
```

```
OK [eval 22.0ms, check 4.5ms, write 24.7ms] 512px, tile 1m, output 'out/mossy', hash aed30688e8450e5c
kind=stone
- color: L 67..112 mean 96 (sRGB)  sat<=0.53  valid 100.0%
- rough: 0.72..0.86 mean 0.77
- metal: mean 0.00  part-metal 0.0%
- height: range 0.59
- tiling: seam 0.41 (<=1.0 seamless)
- layer moss: covers 11.2%
wrote albedo.png roughness.png metallic.png height.png normal.png preview.png in out/mossy
```

The script that made it:

```python
rock = stone(scale=4, seed=2)
growth = moss(clump=0.03)                      # clumps 3 cm across

# Moss goes where the stone is lower than its surroundings, broken into patches.
where = cavity(rock | height_of, 0.04) * 0.7 + noise(3, octaves=3, seed=9) * 0.3
  | threshold(0.45, soft=0.1)

out = rock | layer(growth, where) | wet(0.15)
```

When something is wrong, nothing is written and the exit code is 3:

```
$ patina eval examples/mistakes.pat
REFUSED [eval 9.1ms, check 11.0ms, write 0.0ms] 512px, tile 1m, output 'out'
ERROR [albedo_range] 53% of non-metal colour is outside sRGB 15..245, which 98% of real scanned materials stay within (shading painted into the colour?); brighten the darkest ramp stop or darken the brightest
ERROR [seam] tile edges don't match (seam score 262.2; 1.0 or less is seamless); a non-repeating pattern such as gradient() was used, so the texture will show lines when it repeats
WARN [kind_rough] moss usually has roughness 0.80..1.00; this averages 0.20
WARN [kind_saturation] moss is rarely this saturated (top 1% saturation 0.92, usual max 0.85)
nothing written (strict). Fix the ERROR lines, or pass --no-strict to write anyway.
```

### Say the number, not the ramp

An agent told "dark granite, slightly polished, olive moss" should not have to guess which ramp stop
gives a mean brightness of 65. `fit` sets a material's numbers and keeps its pattern:

```python
rock = stone() | fit(brightness=65, rough=0.45)   # mean sRGB brightness, mean roughness
growth = moss() | fit(color="#6b7a3a")            # mean colour; also saturation= (top 1%)
```

```
FIT fit stone: brightness 106 -> 65, roughness 0.83 -> 0.45
FIT fit moss: mean colour #6b7a3a (asked #6b7a3a)
```

Given a photo of the surface instead, match it:

```python
wall = brick(course=0.15, length=0.45, joint=0.2) | fit(like="photo.jpg", width=2)
```

```
FIT fit brick like photo.jpg: mean colour #a28f76 (asked #a28f76), spread 52 -> 104 (picture 104),
    median saturation 0.58 -> 0.32 (picture 0.26), features match: picture about 5 cm, this about 6 cm
```

Each pixel takes the photo's colour at its own brightness rank, so dark brick stays brick-coloured and
bright mortar takes the mortar's beige, while the pattern stays the recipe's. With `width` (metres the
photo shows across), the report compares feature sizes and says how much to scale the recipe.
Patina reads PNG and baseline JPEG itself; `patina inspect photo.jpg` prints what it reads.

![Three Poly Haven scans (left) and Patina recipes fitted to them (right): brick, gravel, willow bark.](docs/images/fit_like.jpg)

Each number lands exactly as the checks then measure it. `fit()` with no targets moves whatever is
outside the kind's [measured band](docs/measured_ranges.md) just inside it, and every range warning
names the call that fixes it: *stone usually has mean brightness 55..170; this is 224; `| fit()`
moves it inside, or fit(brightness=158)*.

## Texture a model

```bash
patina apply tree.glb --map Trunk=bark.pat --map Canopy=leaves.pat
```

```
OK [evaluate 57.6ms, bake 62.8ms, encode 40.2ms, write 11.4ms = 172.0ms] wrote tree_patina.glb
- Canopy <- leaves.pat (foliage): 2014 triangles, 61% of the texture used, 132 px/m (material 1024 px/m)
- Trunk <- bark.pat (bark): 4222 triangles, 54% of the texture used, 260 px/m (material 819 px/m)
```

![The same tree textured by one patina apply command (172 ms for both parts at 1024 px), rendered in Blender.](docs/images/tree_apply.jpg)

Parts are matched by node, mesh or material name (`*` matches every other part). Each material is
projected from world X, Y and Z and blended by which way the surface faces, then baked into the part's
own UV layout:

- no seams where the projections meet, and none along UV island edges (edges are padded 8 texels);
- texture scale is in real metres whatever the UVs look like, and "up" in the texture is up in the
  world, so bark fissures run up the trunk;
- normal maps are converted into each part's tangent space, so they shade correctly in any glTF
  viewer or engine. Geometry is never changed;
- ambient occlusion is baked into the red channel of each part's ORM texture (occlusion, roughness,
  metal: the glTF and Unreal packing) from rays against the whole model, out to a twentieth of the
  model's size (`--ao M` to set it, `--no-ao` for none).

It warns when UVs overlap or fall outside 0..1, and when the bake has more pixels per metre than the
material (the result would look soft). A wrong part name is answered with the names the model has.

## Materials that know the shape

A script can say where things go in words about the surface, which `patina apply` measures on the model:

| Word | Means |
|---|---|
| `up()` | how much the surface faces up (0 on walls and undersides, 1 on flat tops) |
| `edge(width)` | near convex edges and corners, fading out over `width` metres (sharp edges from the mesh, rounded ones by rays at that scale) |
| `crevice(width)` | in inside corners and folds, where steps meet walls (likewise) |
| `near_ground(height)` | near the model's lowest point |
| `piece(seed)` | one random value for each separate piece (each board, each stone) |
| `sheltered(distance)` | how much of the open sky other surfaces block within `distance` metres: gaps between boards, under ledges, where one solid meets another (rays against the whole model) |

and `project = "pieces"` gives every separate piece its own frame, long side along the pattern's x, so
wood grain runs along each board and no two boards are alike. Words combine with patterns like any
other value:

```python
# examples/mossy_monument.pat
rock = stone(scale=6, seed=2)
growth = moss(clump=0.03)
settle = up() * 0.75 + crevice(0.05) + near_ground(0.4) * 0.8
where = settle * (0.4 + noise(4, octaves=3, seed=9) * 0.6) | threshold(0.5, soft=0.12)
out = rock | layer(growth, where) | wet(near_ground(0.25) * 0.5)
```

```
OK [evaluate 112.0ms, bake 62.4ms, encode 33.2ms, write 9.4ms = 217.0ms] wrote Monument_moss.glb
- PedestalMonument <- mossy_monument.pat (stone): 456 triangles in 1 piece, 61% of the texture used, 261 px/m
  - layer moss by up+crevice+near_ground: covers 35.7% of PedestalMonument
```

![A stone monument with moss on its tops, along the ledges where the steps meet, and creeping up from the ground; the walls stay clean.](docs/images/monument_moss.jpg)

![A garden bench in wood: grain along every board and up the legs, boards in two shades, corners worn pale.](docs/images/bench_shape_aware.jpg)

*Above: `examples/mossy_monument.pat`. Below: `examples/wood_bench.pat` (`project = "pieces"`, `piece()` for
two shades of board, `edge()` for wear) on a bench with 14 separate pieces.* The report gives each layer's
real coverage on each part, so an agent can aim for "moss on about a third of it" without looking.
`patina check` still runs such scripts: the words read as 0 there, and a note says so.

![An old grey bench with moss where the back boards meet the posts, at the tops of the legs under the seat, in the gaps between slats and at the feet.](docs/images/bench_sheltered.jpg)

*`examples/old_bench.pat`: moss by `sheltered(0.08)`, `crevice()` and `near_ground()`. The rays see every
part of the model, so the leg tops tucked under the seat and the boards' ends against the posts are found
even though they are separate solids.* 

![A steel block with fully rounded edges on a slab: rust wear along the rounded edges, strongest at the corners, and a rust ring where the block meets the slab.](docs/images/rounded_edges.png)

*`examples/rounded_block.pat`: the block's edges are rounded and smooth-shaded, so the mesh has no
sharp edges to find. `edge()` and `crevice()` also cast rays at their own width, which find rounded
folds and the crease where two separate parts meet (the ring at the block's foot).*

### Against Blender

Baking a procedural material into a model's UVs is what Blender users do with a Cycles bake. On the bench
above (three parts; colour, roughness and normal; same machine, whole processes, best of several runs;
`python bench/compare.py <blender> <patina>`):

| Size | Blender 5.1 Cycles bake | `patina apply` | Faster |
|---|---|---|---|
| 1024 px | 3.76 s | 169 ms | 22x |
| 2048 px | 16.3 s | 691 ms | 24x |

The Blender material (Voronoi, noise, colour ramp, bump; 1 sample per texel, CPU; the GPU was no faster
at these sizes) is simpler than Patina's `stone()`, and Patina's time includes its checks. Blender
evaluates its nodes exactly at every texel, while Patina samples a tile computed once at
`--material-size`.

## For agents

### Make a whole model: the `make-model` skill

[`skills/make-model/SKILL.md`](skills/make-model/SKILL.md) is an agent skill that takes a description
("a weathered wooden crate with iron corner brackets") to a finished, textured `.glb` using only
[Sculta](https://github.com/wrong-nebula/sculta) for the shape and Patina for the materials: plan the
real size and the parts, build and check the shape from Sculta's render, `patina inspect` the export,
write materials that put weathering where the shape says, check the preview, and finish with a
picture. To install it for Claude Code, copy the folder to `~/.claude/skills/make-model/` (or a
project's `.claude/skills/`) and make sure `sculta` and `patina` are on PATH.

### A resident server (MCP)

```bash
claude mcp add --scope user patina -- /path/to/patina serve   # or any MCP client: command "patina", args ["serve"]
```

Point it at a copy of the binary outside `target/` if you also build Patina, so a running server does
not lock the file you are rebuilding.

`patina serve` speaks the Model Context Protocol on stdin/stdout. Tools: `patina_spec`, `patina_check`
(report plus the preview as an image, writes nothing), `patina_inspect` (a model's parts, or what a
reference picture shows), `patina_bake` and `patina_apply` (report plus the preview of the textured
model as an image). The server keeps
every computed step between calls, keyed by its exact inputs, so an edit recomputes only the steps that
the edited line feeds. Measured on `mossy_stone.pat` at 512 px (20-thread desktop, round trip including
JSON):

| Call | Round trip |
|---|---|
| First check | 22 ms |
| Edit the moss colour, check again | 9 ms (4 of 42 steps recomputed) |
| Edit the moss threshold | 8 ms |
| Same script again | 4 ms |
| The same, with the preview image returned | +11 ms |
| Bake all maps at 1024 px | 170 ms |

Texturing a model is the same loop. `patina_apply` keeps the model's geometry and its `sheltered()`
rays between calls, and with `"write": false` (CLI: `apply --check`) it only reports and previews.
Measured on a two-part crate (476 triangles, two scripts with `sheltered`, 1024 px, a busy desktop):

| Call | Round trip |
|---|---|
| First apply, report and preview | about 550 ms; about 800 ms when the scripts use `edge`/`crevice` (their rays, cast once per model) |
| Change a `cover()` share, apply again | about 250 ms (evaluate 40, bake 100, preview 85) |
| Final apply, writing the model | about 300 ms |

For a person editing by hand, `patina watch file.pat --out DIR` does the same on every save.

## Commands

| Command | What it does |
|---|---|
| `patina eval FILE [--out DIR] [--size PX] [--tile M] [--json] [--no-strict] [--no-preview] [--fast]` | Bake maps + preview, print the report |
| `patina check FILE [--json]` | Report only, write nothing (the fast loop) |
| `patina inspect MODEL.glb [--json]` | The model's parts (the names `--map` takes), sizes, heights and UVs |
| `patina inspect PHOTO.jpg [--json]` | A reference picture's mean colour, brightness, spread, saturation and feature size: what `fit(like=)` matches |
| `patina apply MODEL.glb --map PART=FILE [--map ...] [--out OUT.glb] [--size PX] [--material-size PX] [--no-preview] [--picture P.png] [--check]` | Texture a model's parts (surface words measured on it); writes `OUT_preview.png`, and with `--picture` one plain view for a catalogue; `--check` reports and previews only |
| `patina serve` | MCP server for agents, with the step cache |
| `patina watch FILE [--out DIR]` | Re-run on every save, reusing unchanged steps |
| `patina bench FILE` | Timings at 256, 512, 1024 and 2048 px |
| `patina spec` | The whole language on one screen, for an agent's context |
| `patina prelude` | The built-in recipes, which are written in Patina |

`FILE` may be `-` to read from stdin. Outputs: `albedo.png` (sRGB), `roughness.png`, `metallic.png`,
`height.png` (16-bit), `normal.png` (OpenGL, green up) and `preview.png`. `--profile` lists time per
step; `--fast` writes uncompressed PNGs (about 3x faster to write, much larger). Every run prints a hash
of the output pixels: the same script gives the same hash on any machine and any number of threads.

### Speed

`patina bench examples/mossy_stone.pat`, best of 5 with an empty cache each run (so this is the cost of a
script never seen before):

| Size | Evaluate | Check | Write 6 PNGs |
|---|---|---|---|
| 256 px | 9 ms | 3 ms | 7 ms |
| 512 px | 26 ms | 4 ms | 15 ms |
| 1024 px | 70 ms | 5 ms | 42 ms |
| 2048 px | 258 ms | 13 ms | 140 ms |

All work is split across a persistent thread pool; results are bit-identical with any thread count
(`PATINA_THREADS`, tested). The cache holds up to `PATINA_CACHE_MB` (default 2048) and drops what the
last run did not use when full.

## The language in brief

- **Fields** (grayscale images), **colours** and **materials**; arithmetic broadcasts between them.
- `a | f(x)` means `f(a, x)`, so chains read left to right.
- **Patterns** tile by construction and always span 0..1: `noise`, `ridged`, `cells`, `voronoi`,
  `cracks`, `stripes` (`gradient` exists, and is refused by the seam check).
- **Shape-aware placement** from the material's own height: `cavity` (crevices) and `peaks` (exposed
  edges).
- **Materials**: `material(color, rough, metal, height, normal, kind)`, `layer(base, top, mask)`,
  `wet(m, amount)`, `fit(m, brightness, rough, color, saturation, spread, like, width, region)`.
- **Recipes** with sizes in metres: `stone` (cobbles), `rock(blotch=0.15, streaks=0.5)` (a solid rock
  face, no joints), `moss(clump=0.03)`, `bark(plate=0.08, along=4)`,
  `plaster(matte=0.92)`, `iron`, `black_iron`, `rust`, `leaves`, `wood(ring=0.04)`,
  `brick(course=0.075, length=0.225)`. Define your own with `def name(param=default) = expr`.
- **Kinds** turn on range checks: `stone moss bark plaster matte wood rust metal polished foliage scale brick
  concrete ground fabric asphalt snow`. Most bands are
  [measured from 2,799 CC0 scans](docs/measured_ranges.md). Layers are checked as their own kind,
  so rust on iron doesn't fail iron's checks.

Mistakes get pointed answers: `mos()` → *did you mean 'moss'?*; `moss(clumps=…)` → *did you mean
'clump'?*; `a * 0.5` on a material → *combine them with layer(base, top, mask) or mix(a, b, t)*.

## Why it is built this way

| Sculta's principle | Patina |
|---|---|
| Short text | One-line recipes; `patina spec` fits on a screen |
| Named by meaning | `cavity`, `peaks`, `along`, kinds; sizes in metres |
| A report after every step | Validity, seam, coverage and per-kind ranges, as text or `--json` |
| Strict | Impossible materials are refused with reasons; exit code 3 |
| Fast | No dependencies, 3-second build, ~0.1 s check and ~0.25 s full bake at 512 px |

The reasoning is written up in [docs/conversation.md](docs/conversation.md) (every question that led
here, with the answer and the direction), [docs/ideal.md](docs/ideal.md) (the finished design),
[docs/benchmarks.md](docs/benchmarks.md) (how to measure it) and [docs/status.md](docs/status.md)
(what exists and what's next). For agents: [AGENTS.md](AGENTS.md).

## Licence

MIT. See [LICENSE](LICENSE).

The reference photograph `examples/pictures/brick_wall_02.jpg` and the scans shown in
`docs/images/fit_like.jpg` are from [Poly Haven](https://polyhaven.com), which publishes them as CC0.
