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
cargo build --release          # no dependencies; about 3 seconds
./target/release/patina eval examples/mossy_stone.pat --out out/mossy
```

```
OK [eval 60.0ms, check 29.4ms, write 157.8ms] 512px, tile 1m, output 'out'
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
REFUSED [eval 2.4ms, check 3.5ms, write 0.0ms] 512px, tile 1m, output 'out'
ERROR [albedo_range] 13% of non-metal colour is outside sRGB 30..240 (too dark or too bright to be a real surface); brighten the darkest ramp stop or darken the brightest
ERROR [seam] tile edges don't match (seam score 511.0; 1.0 or less is seamless); a non-repeating pattern such as gradient() was used, so the texture will show lines when it repeats
WARN [kind_rough] moss usually has roughness 0.80..1.00; this averages 0.20
WARN [kind_saturation] moss is rarely this saturated (top 1% saturation 0.92, usual max 0.85)
nothing written (strict). Fix the ERROR lines, or pass --no-strict to write anyway.
```

## Commands

| Command | What it does |
|---|---|
| `patina eval FILE [--out DIR] [--size PX] [--tile M] [--json] [--no-strict] [--no-preview]` | Bake maps + preview, print the report |
| `patina check FILE [--json]` | Report only, write nothing (the fast loop) |
| `patina bench FILE` | Timings at 256, 512 and 1024 px |
| `patina spec` | The whole language on one screen, for an agent's context |
| `patina prelude` | The built-in recipes, which are written in Patina |

`FILE` may be `-` to read from stdin. Outputs: `albedo.png` (sRGB), `roughness.png`, `metallic.png`,
`height.png` (16-bit), `normal.png` (OpenGL, green up) and `preview.png`.

## The language in brief

- **Fields** (grayscale images), **colours** and **materials**; arithmetic broadcasts between them.
- `a | f(x)` means `f(a, x)`, so chains read left to right.
- **Patterns** tile by construction and always span 0..1: `noise`, `ridged`, `cells`, `voronoi`,
  `cracks`, `stripes` (`gradient` exists, and is refused by the seam check).
- **Shape-aware placement** from the material's own height: `cavity` (crevices) and `peaks` (exposed
  edges).
- **Materials**: `material(color, rough, metal, height, normal, kind)`, `layer(base, top, mask)`,
  `wet(m, amount)`.
- **Recipes** with sizes in metres: `stone`, `moss(clump=0.03)`, `bark(plate=0.08, along=4)`,
  `plaster(matte=0.92)`, `iron`, `rust`. Define your own with `def name(param=default) = expr`.
- **Kinds** turn on range checks: `stone moss bark plaster matte wood rust metal polished`. Layers are
  checked as their own kind, so rust on iron doesn't fail iron's checks.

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
