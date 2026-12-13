# Benchmarks

How to tell whether Patina works, for the tool and for AI agents using it. Most tasks are chosen so they
have a known right answer and can be marked automatically. Status of each item is in
[status.md](status.md).

## 1. The tool on its own

| Measure | What it shows | Prototype |
|---|---|---|
| Bake time at 512, 1K, 2K, including start-up (`patina bench`) | Agents can try, check and fix in a fast loop | ✅ measured |
| Same script → identical bytes | Results can be repeated and compared | ✅ by construction (seeded hashes, no clock or threads in values) |
| Seam score at tile edges | "Tileable" really tiles | ✅ in every report |
| Share of outputs with physically valid values | Strict checks work | ✅ in every report |
| Same material looks the same in Blender, Unreal and Unity | Output files are portable | ⬜ needs GLB/MaterialX export |
| Share of a public material library it can recreate, and script length | The language can express real materials | ⬜ |

## 2. An AI doing texturing jobs with it

1. **Photo matching under several lights.** Scanned libraries (Poly Haven, ambientCG, the MatSynth
   dataset of ~4,000 CC0 materials) come with true colour, roughness and normal maps. The agent sees only
   a photo. Score each map against the truth, and compare renders under several lights to catch lighting
   baked into colour. *The single most useful benchmark.*
2. **Placing effects by rule.** "Moss only on up-facing surfaces and in crevices", "rust where water would
   collect", "wear on edges". Scored automatically as precision and recall against the region masks the
   tool computes.
3. **Editing.** "20% more worn", "bigger bricks, nothing else". Check the asked-for property changed by
   the right amount and nothing else moved.
4. **Consistency across a set.** Ten assets in one style; measure the spread of colour, roughness and
   texel density.
5. **Text-to-material.** "Weathered sandstone with lichen": blind pairwise ratings by artists.
6. **Cost and reliability.** Tokens written, attempts, wall time, first-try pass rate, pass rate after k
   tries.

## 3. Baselines

Run every task three ways: Patina; an agent writing Blender node trees through Python; and image-model
texturing (Meshy, TRELLIS.2, Hunyuan3D). Expected: procedural wins on tiling, editing, consistency and
physically correct values; image models win on unique detail. Report both.

## 4. Checking the checks

Have artists rate a sample blind and confirm the automatic scores agree. If they don't, the benchmark
measures the wrong thing.

## Pitfalls

- **Prior exposure:** public material libraries are likely in models' training data; include new,
  unpublished scans.
- **Judge gaming:** if an AI judge marks results, tools can be tuned to please the judge.
- **Self-reported numbers:** publish the harness and the tasks so anyone can rerun them.
