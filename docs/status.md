# Status

Progress against [ideal.md](ideal.md). Newest first.

## 0.10.0 — fitting to a photo (13 December 2026)

- [x] **`fit(m, like="photo.jpg", width=2, region="x0,y0,x1,y1")`** gives a material a photo's colours
      and keeps its pattern: each pixel takes the photo's colour at its own brightness rank (the
      material's darkest pixels get the photo's darkest colours, and so on), then one small scale makes
      the mean colour exact. Spread and saturation follow from the photo's colours, and the report
      says how close they came. Matching global statistics instead (mean, contrast, top-1% saturation)
      was tried first and rejected on real scans: a red brick recipe brought to a beige photo's mean
      turned its mortar cyan, and a photo's top 1% of saturation (a few vivid grains and JPEG colour
      noise) made gravel garish.
- [x] **Feature size**: measured as the distance at which brightness stops going together
      (correlation 0.5), after taking out shading broader than half the photo; tiles and lit photos of
      the same pattern measure within 5% of each other. With `width` (metres the photo shows across)
      the report compares it with the material's and says how much to scale the recipe. The scale is
      the recipe's to change, so fit() reports it rather than resampling the pattern.
- [x] **`spread=` target** (brightness p90 - p10). Several colour targets are solved in turns: the
      mean first, then spread and saturation, each aimed past its target by what the next step will
      undo, with contrast and saturation keeping the channel means when a mean colour is held. All the
      search runs on the 256 x 256 check grid in linear light; the full image is computed once.
- [x] **Picture reading, dependency-free**: PNG (every colour type and bit depth, interlaced,
      palettes and transparency) and baseline JPEG (any chroma subsampling, restart markers, grey,
      Adobe RGB). Checked against Pillow on all 869 Poly Haven and 400 ambientCG scans and on a set of
      synthetic files: 8 x 8 cell means agree within 0.07 levels on average (worst cell 0.86 of 255).
      Large pictures are read at about 1500 px (pixels averaged, inverse DCTs in parallel), which also
      bounds the memory a damaged or hostile file can claim; a fuzz test feeds damaged files. Progressive
      JPEGs are refused with a message saying to save as PNG or baseline JPEG.
- [x] **`patina inspect photo.jpg`** (and `patina_inspect` over MCP, which now also lists a model's
      parts) prints what fit(like=) reads off a picture.
- [x] Relative picture paths are looked for beside the script, then in the folder patina runs in.
      The step cache keys a picture fit on the file's path, length and modification time, so an edited
      photo is read again.
- **Speed**: reading a 1024 px JPEG about 40 ms, a 4000 x 3000 photo about 0.2 s (once per process;
      the server keeps it); fitting to it 35–65 ms on a 1024 px material. Single-number fits are
      unchanged at 12–25 ms.
- [x] **`rock(blotch, streaks)`**: a solid rock face without joints (blotches, fine grain, dark streaks
      running down), because `stone()` is cobbles and a cliff photo needs neither cells nor cracks.
- **Agent test** ([agent_test.md](agent_test.md)): given a photo and no mention of `fit`, a fresh agent
  found `patina inspect photo.jpg` and `fit(like=)` from the help and spec and matched the photo's
  colours on its first apply (7 calls, none failing). Its complaint: every number matched while the
  pattern (cobbles) did not, which `rock()` answers for rock; and no side-by-side with the photo.
- **Limits**: colours by brightness rank cannot change structure. If the photo's bright share is
      mortar and the recipe's is pale brick, pale bricks take the mortar's colour; widen the recipe's
      joints. A photo shows no roughness or height, so set `rough=` yourself.

## 0.9.0 — fitting: say the number, not the ramp (13 December 2026)

- [x] **`fit(m, brightness, rough, color, saturation)`** sets a material's mean brightness, mean
      roughness, mean colour or top-1% saturation, keeping its pattern. Each is one monotone adjustment
      (colour scaled in linear light, roughness offset, pixels moved toward or away from their grey)
      solved by bisection on the very pixels the checks read, so the check that follows agrees: the
      tests hold every target to within half a brightness step, 0.005 roughness and 0.01 saturation.
      About 15–25 ms on a 1024 px material, and cached like any other step.
- [x] **`fit()` with no targets** moves whatever is outside the material kind's measured band just
      inside it, and leaves the rest alone.
- [x] **Every range warning names its fix**: *…this is 224; `| fit()` moves it inside, or
      fit(brightness=158)*. The `check` and `apply` reports (text and JSON) say what each fit moved.
- [x] **Each part's finished surface in the `apply` report**: mean brightness, roughness and metal
      with layers included, to check a brief's numbers against.
- **Agent test** ([agent_test.md](agent_test.md)): a fresh agent given numbers in its brief used `fit`
  from its first script without being told of it, and hit every number in 9 calls, none failing. Its one
  complaint, that nothing measured the finished surface, is the line above.

## 0.8.0 — measured ranges, rounded edges (13 December 2026)

- [x] **Kind ranges measured from 2,799 CC0 scans** (ambientCG and Poly Haven), measured the way
      Patina measures its own materials: [measured_ranges.md](measured_ranges.md). Stone, wood,
      bark, plaster, rust and metal roughness moved to the measured bands (stone's saturation cap of 0.45
      failed nearly half of real stone); six new kinds (`brick`, `concrete`, `ground`, `fabric`,
      `asphalt`, `snow`). The overall brightness rule now refuses only colour outside sRGB 15..245
      (98% of real scans pass; the old 30..240 refused 5.6% of them) and warns outside 30..240.
- [x] **`edge()` and `crevice()` on rounded and smooth meshes.** Rays cast at the word's own width find
      folds that have no sharp edge, and the crease where two separate parts meet; sharp edges still come
      exactly from the mesh. The rays are cast once per model (about 0.3 s on a 28-piece crate) and kept
      with the model's other maps.
- [x] **`cover()` hits its share on faint masks**: its soft edge now scales with the spread of the mask's
      values on the part, so a mask spanning 0..0.05 covers 15% when asked for 15% (it covered 44%).
- [x] **The `apply` report repeats each material's range warnings** (roughness, brightness, saturation,
      metal for its kind), so an agent texturing a model sees what `check` would say.
- [x] **Bricks**: `bricks()` (mortar joints of a running bond), `brick_tone()` (one tone per brick) and a
      `brick()` recipe in metres (75 mm courses, 225 mm bricks), checked against the measured brick band.
- `patina spec` writes its kind ranges from the table the checks use, so the two cannot drift apart.

![A steel block with rounded edges on a slab: rust along the rounded edges and a ring where it meets the slab.](images/rounded_edges.png)

## 0.7.0 — baked occlusion, and a direction (13 December 2026)

- [x] **Baked ambient occlusion** in each ORM texture's red channel, with glTF's `occlusionTexture`
      pointing at it: the same rays as `sheltered()` (and the same cache), out to a twentieth of the
      model's size by default (`--ao M`, `--no-ao`). Every texturing tool delivers this; Patina wrote a
      blank channel before.
- [x] **A research survey** of where agent texturing is going
      ([research/procedural_texturing_2026.md](research/procedural_texturing_2026.md)): compact
      material programs checked by a deterministic engine are what works for agents; the tool should
      solve the numbers; no vendor offers agents a procedural texturing tool; no benchmark measures
      material authoring. The Next list below is ranked from it.

## 0.6.0 — the fast loop (13 December 2026)

An agent texturing a model applies, looks, changes a number and applies again, on the same model.
That loop is what got faster:

- [x] **The model is worked out once.** A resident server keeps each part's `sheltered()` map,
      keyed by the model file's bytes, the part, the bake size and the distance; an unchanged model
      never casts its rays twice. Written textures are byte-identical with and without the cache (test).
- [x] **Check-only applies**: `apply --check` / `patina_apply` `"write": false` report and preview
      without encoding or writing anything.
- [x] **Materials no sharper than can be seen**: the automatic material size aims at 1024 px/m (a
      texel about 1 mm, the usual first-person density) however densely a small part bakes. Tiny parts
      no longer force 2048 px materials (4x the evaluation) or a warning.
- Measured on a two-part crate over MCP, on a busy desktop: first apply about 500 ms; each change
  after it about 270 ms (it was about 500 ms and wrote a model every time).
- `PATINA_TIMING=1` prints where an apply's time goes, per script and per part.

## 0.5.0 — agents test it, and a skill that makes whole models (13 December 2026)

![A crate made from one sentence by an agent following skills/make-model: Sculta shape, Patina materials.](images/crate_picture.png)

- [x] **Agent-loop test** ([agent_test.md](agent_test.md)): four fresh agents, four real models, only
      the CLI and its help. Round 2, after the fixes below: 10 applies down to 7, coverage on target at
      the first apply that ran in every brief (one in four before).
- [x] **`apply` writes a preview** (`src/view.rs`, a software rasteriser, about 50 ms): the textured
      model from two sides, and each layer painted in a colour the report names. `patina_apply` returns
      it as an image. `--picture` adds one plain, evenly lit view for a catalogue.
- [x] **`cover(mask, share)`**: the threshold that makes a mask cover that share of each part, measured
      on the part. Says so when a mask is too flat to reach it.
- [x] **`patina inspect model.glb`**: part names, triangles, UVs, sizes and heights in metres.
- [x] Material size chosen from the parts' texel density; the softness warning only where it shows.
- [x] Layer coverage is the mask's own share even where a later layer hides it (it was the visible
      share, which disagreed with `cover()`).
- [x] `black_iron()` and a `scale` kind (dark oxide on forged iron, a non-metal); `rust()` colours;
      the spec states each word's range, coverage, `layer`, `wet`, the report and the kind ranges.
- [x] **[`skills/make-model`](../skills/make-model/SKILL.md)**: an agent skill that goes from a
      description to a textured `.glb` with Sculta and Patina only. Tested on a fresh agent (a crate:
      20 planks, 8 brackets, 9 tool calls after reading the specs).
- Not yet: a granite recipe; the material checks in the `apply` report; a per-part material size.

## 0.4.0 — sheltered places (13 December 2026)

![examples/old_bench.pat: moss where the solids of a bench meet.](images/bench_sheltered.jpg)

- [x] **`sheltered(distance)`**: the share of the sky above each texel that the model blocks within
      `distance` metres, from 32 fixed cosine-weighted rays against a BVH of every part (`src/bvh.rs`).
      Rays are cast on a sparse grid spaced about distance/8 on the surface (spacing measured per part)
      and blended to every texel from samples nearby that face the same way, so values never leak across
      UV seams. On the bench: about 40 ms a part at 1024 px.
- [x] Fixes the gap left in 0.3: moss can now find where separate solids touch (leg tops under a seat).
- [x] Bake speed back to 0.2 levels with the words in place (bilinear taps shared by every map of a
      material): 191 ms against 193 ms for the bench at 2048 px, same bytes out.
- [x] `examples/old_bench.pat`; tests for rays, corners against open ground, and a lone box never being
      sheltered; the fuzzers include the word.
- Not yet: curvature on smooth meshes; per-texel ray caching across runs (the BVH and rays are rebuilt
  every apply).

## 0.3.0 — materials that know the shape (13 December 2026)

![A garden bench textured with examples/wood_bench.pat.](images/bench_shape_aware.jpg)

- [x] **Surface words**: `up()`, `edge(width)`, `crevice(width)`, `near_ground(height)`, `piece(seed)`.
      They build small expressions; `layer()` with one builds a tree of materials, which `apply`
      evaluates once per texel on the real surface. Edges and inside corners come from the mesh's
      feature edges (dihedral angle over 25 degrees, convex or concave), measured as distance in metres.
- [x] **`project = "pieces"`**: separate pieces (triangles connected through shared corners) each get a
      frame from their principal axes, long side along x, plus a random offset. Grain runs along every
      board and up every leg; the first bench showed horizontal grain on the legs and one grain pattern
      across the whole seat.
- [x] **Per-part report** of each layer as "kind by words" with its real coverage, and the number of pieces.
- [x] **`wood()`** recipe; `examples/wood_bench.pat`, `examples/mossy_monument.pat`.
- [x] **Against Blender**: a Cycles bake of a simpler procedural material onto the same bench takes
      3.76 s at 1024 px and 16.3 s at 2048 px; `patina apply` takes 169 ms and 691 ms (22–24x).
- [x] **Reliability**: written files (PNG and GLB) are now byte-identical for any thread count, not just
      their pixels (PNG pieces had a thread-dependent size); tests for each word, piece frames and
      messages; the damaged-model fuzzer now runs a script with every word and per-piece frames.
- [x] Parts without UVs matched only by `*` are skipped with a warning instead of stopping the run.
- Cost: the per-texel tree walk makes a bake without words about 15% slower than 0.2 (same pixels).
- Not yet: occlusion (`sheltered`), so moss can't find where separate solids touch (a rail under a seat);
  curvature on smooth, finely divided meshes (only sharp feature edges count as edges).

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

Ranked from the [December 2026 research survey](research/procedural_texturing_2026.md):

1. ~~Measured kind ranges~~ (0.8.0, from ambientCG and Poly Haven). Still to do: height spread per
   kind, more moss and foliage scans, and the same set as the targets for 2 and 5.
2. **Let Patina solve the numbers**: `cover()` (0.5.0) and `fit()` (0.9.0) solve shares, brightness,
   roughness, colour and saturation; `fit(like=)` (0.10.0) a photo's colours, with feature sizes
   compared. Still to do: the photo beside the material in the preview; searching seeds and scales
   automatically to match the photo's features; progressive JPEG; roughness or height from a photo pair.
3. ~~Edges and crevices on smooth meshes~~ (0.8.0, by rays) and baked occlusion (0.7.0).
4. **Previews and statistics per step** over MCP. (The material checks in the `apply` report shipped
   in 0.8.0.)
5. **PatinaBench**: a published harness on CC0 targets (matching, placement, edit success, attempts).
6. **Vocabulary**: bricks, tiles, planks, weave, scatter, streaks and drips that follow gravity;
   granite, concrete, chipped paint, fabric recipes, written as retrievable worked examples.
7. **Engine delivery presets**: DirectX normals, mip chains, colour-space tags, `KHR_materials_*`,
   optional KTX2.
8. **OpenPBR / MaterialX export** next to the baked maps.
9. **Checks under several lights** in the `apply` report.
10. **Image-model detail layer**: a delit painted texture as one masked layer.

Also: CI on Windows, Linux and macOS (the workflow is written; pushing it needs a token with the
`workflow` scope).
