# Status

Progress against [ideal.md](ideal.md). Newest first.

## 0.2.0 — speed, a resident server and `patina apply` (13 December 2026)

Goal set for this round: the fastest and most reliable texturing tool for an AI to drive, with texturing
in milliseconds. Measured on a 20-thread Windows desktop.

![The tree from 0.1.1 textured again with one patina apply command, rendered in Blender.](images/tree_apply.jpg)

- [x] **Speed.** Persistent thread pool; noise filled row by row from precomputed gradient tables; one
      shared cell table for `cells`, `voronoi` and `cracks`; checks read a 256x256 sample grid (the
      seam check stays full size); PNGs compressed in parallel pieces; preview spheres sampled on demand.
      `mossy_stone.pat` at 512 px, from nothing: evaluate 58 → 26 ms, check 27 → 4 ms, write 65 → 15 ms.
      At 1024 px: 197 → 70, 122 → 5, 343 → 42 ms.
- [x] **Steps are cached by their inputs.** Each value carries a key made from the expression that built
      it, so an edit recomputes only what it feeds. `patina watch` and `patina serve` keep the cache.
- [x] **MCP server** (`patina serve`): `patina_spec`, `patina_check` (returns the preview as an image),
      `patina_bake`, `patina_apply`. An edited script comes back in 8–9 ms, an unchanged one in 4 ms.
- [x] **`patina apply`**: triplanar projection baked into the model's own UVs, tangent-space normals,
      padded island edges, texel-density and UV warnings. The tree: two parts at 1024 px in 172 ms,
      where 0.1.1 needed a one-off Python script with the branches typed in.
- [x] **Reliability.** Same output hash with 1, 7 and 20 threads (tested); a cached result is
      bit-identical to a fresh one (tested); `apply` on a generated cube keeps geometry, embeds three
      PNGs and is byte-identical run to run (tested); the cache stays within its memory budget (tested).
- Not yet: fuzzing for panics and hangs, CI on Linux and macOS, a timing comparison with Blender's
  baking, and mesh-aware masks (`up`, `edge`, `crevice`) inside scripts.

## 0.1.1 — first real test: texturing a Sculta tree (13 December 2026)

![A stylised tree modelled in Sculta and textured with Patina, rendered in Blender: full view and a close-up of the trunk.](images/tree_textured.jpg)

- [x] New `leaves(leaf=0.06)` recipe and a `foliage` kind with its own range checks; `examples/leaves.pat`.
- [x] A basic tree modelled in Sculta (Trunk and Canopy parts) got Patina bark and leaf textures:
      colour, packed roughness/metal and normal maps embedded in the GLB, rendered in Blender.
- [x] Mapping that worked: bark wrapped around each branch's own axis (one texture per turn, as tall as
      the branch is round), so plates follow every limb; leaves by box projection, one texture per metre.
- Time from "do it" to the first render: about 1.5 minutes. Baking both textures at 1024 px: under a
  second each. Applying them to the model: under a second. A 900 px Cycles render: about 6 seconds.
- The step that put textures on the model was a one-off script with the tree's branches typed in. That
  is the gap to close next: a `patina apply` command that reads the mesh (and Sculta's part names),
  picks a projection per part, and writes the textured GLB.

## 0.1.0 — first prototype (13 December 2026)

Built in one session to test the two intentions: **fast iteration** and **native to AI**.

**Works**
- [x] Pipe language with numbers, strings, fields, colours and materials; `def` recipes with defaults;
      `|` chaining; line continuation; broadcasting arithmetic.
- [x] Periodic patterns that tile by construction and always span 0..1: `noise`, `ridged` (fractal,
      stretchable with `sx`/`sy`), `cells`, `voronoi`, `cracks`, `stripes`, plus non-tiling `gradient`.
- [x] Field operations: `invert remap levels threshold contrast pow clamp blur warp max min mix`, and
      shape-aware masks from height: `cavity` (crevices) and `peaks` (exposed edges).
- [x] Materials: colour, roughness, metalness and height, with normals derived from height;
      `layer`, `wet`, getters.
- [x] Recipes written in Patina itself, with sizes in metres: `stone moss bark plaster iron rust`.
- [x] Report after every run, as text or JSON: albedo brightness and saturation, physical validity,
      roughness, metal, height range, a robust seam score, and layer coverage.
- [x] Per-kind range checks (stone, moss, bark, plaster, matte, wood, rust, metal, polished), applied
      only to the parts not covered by layers.
- [x] Strict mode: refuses invalid albedo, large part-metal areas and seams; writes nothing; exit 3.
- [x] Error messages with line numbers and "did you mean" suggestions.
- [x] Outputs: albedo, roughness, metallic, 16-bit height, OpenGL normal and a preview sheet with the
      material on spheres under two lights. Dependency-free PNG writer with real compression.
- [x] `spec`, `prelude`, `check`, `bench` commands. Five tests, including every example.

**Measured** (Windows, release build, `examples/mossy_stone.pat`, best of 3)

| Size | Evaluate | Check | Write 5 maps |
|---|---|---|---|
| 256 px | 21 ms | 6 ms | 21 ms |
| 512 px | 58 ms | 27 ms | 65 ms |
| 1024 px | 197 ms | 122 ms | 220 ms |

Clean release build: about 3 seconds. A full `eval` at 512 px with preview, including process start:
about 0.25 s.

**Known weaknesses**
- Bark reads as stretched plates (pine-like); long continuous fissures need a better pattern.
- Placement uses the material's own height only; there is no mesh yet, so no `up`, `edge` or
  `near_ground`.
- The "kind" ranges are hand-set from typical values, not yet measured from a scanned library.
- `layer` coverage is reported for every layer call, including ones inside recipes.

## Next

1. **Agent loop test**: give an agent only `patina spec` and a set of target descriptions; record
   attempts, tokens and pass rate (benchmark §2.6).
2. **Photo matching**: compare a material's maps and lit renders with a CC0 scanned material
   (benchmark §2.1).
3. **Mesh-aware masks**: compute orientation, curvature and occlusion on the mesh during `apply` and
   resolve `up`, `edge`, `crevice`, `near_ground` and `along` in scripts (moss only on tops, wear on edges).
4. **Export**: MaterialX/OpenPBR alongside the GLB material.
5. **Hardening**: fuzz scripts and GLBs; CI on Windows, Linux and macOS.
6. **Measured kind ranges** from a CC0 scanned library (MatSynth, ambientCG, Poly Haven).
7. **Image-model detail layer**: accept a delit painted texture as one masked layer.
