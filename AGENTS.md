# Using Patina as an agent

1. Run `patina spec` once and keep it in context. It is the whole language.
2. Start from a recipe (`patina prelude` shows them) rather than raw noise.
3. Loop on `patina check file.pat --json` (or the `patina_check` tool of `patina serve`, which keeps
   unchanged steps between calls: an edit comes back in under 10 ms at 512 px). It writes nothing.
   - `"ok": false` with `"status": "REFUSED"` means a physical error: read `diagnostics` with
     `"severity": "error"` and fix those first.
   - `warn` diagnostics are about the material's kind (roughness, brightness, saturation, metal);
     they are checked only on the parts not covered by layers.
   - `layers[].coverage` tells you how much of the surface each layer covers; use it to hit targets
     like "moss on about 20%" without looking.
   - `seam` of 1.0 or less means the tile repeats invisibly.
4. When the numbers are right, run `patina eval file.pat --out DIR` and look at `DIR/preview.png`
   once: maps, then the material under two different lights. If it looks right under one light and
   wrong under the other, the colour has lighting painted into it or the roughness is off.

5. To put materials on a model: first `patina inspect model.glb` for its part names, sizes and
   heights in metres, then `patina apply model.glb --map PartName=file.pat` (or the `patina_apply`
   tool, where map values may be script text). Open the preview it writes (`<out>_preview.png`, or the
   image `patina_apply` returns): the textured model from two sides, and below, each layer painted in
   the colour the report names. Read the warnings: overlapping UVs, UVs outside 0..1, a mask too flat
   for its `cover()`. Parts need UVs; in Sculta, end a part with `| unwrap()`. `--picture P.png` adds
   one plain catalogue view.
6. To place layers by shape, use surface words as masks: `up()`, `edge(w)`, `crevice(w)`,
   `near_ground(h)`, `piece(seed)`, `sheltered(d)` (where other parts of the model block the sky:
   the word for where separate solids meet). Each part's report lists every layer as "kind by words" with its
   real coverage. Wrap a mask in `cover(mask, share)` to have it cover that share of each part
   (`cover(up() * noise(6), 0.25)` = a quarter), rather than tuning thresholds. For wood, planks or anything with a grain, set
   `project = "pieces"` so each separate piece gets its own frame. Members fused into one solid (a
   Sculta list that overlaps) count as one piece: keep them as separate parts or leave a gap.

To make a whole model from a description with Sculta and Patina, follow
[`skills/make-model/SKILL.md`](skills/make-model/SKILL.md).

Conventions: sizes in recipes are metres; `tile` is the metres one texture covers (default 1, set with
`--tile` or `tile = 2` in the script). Height 1.0 is 2% of the tile (2 cm on a 1 m tile) at
`normal=1`. Normal maps are OpenGL (green up). Colours are sRGB hex strings.

Exit codes: 0 ok, 2 script error (message names the line, often with a "did you mean"), 3 refused by
strict checks (nothing written).

# Working on Patina itself

- No dependencies: keep it that way unless a dependency removes a lot of code and builds fast.
- `cargo test --release` runs the tests, including every file in `examples/` (only `mistakes.pat` may
  fail the strict checks).
- New built-ins go in `BUILTINS` in `src/eval.rs` (drives argument checking and suggestions) and in
  `src/spec.txt`. New recipes go in `src/prelude.pat`, written in Patina.
- The same script must give the same output hash with any thread count: per-pixel work goes through
  `src/par.rs`, and reductions sort their partial results before joining.
- Every built-in result is cached by a key built from its name and its inputs' keys (`src/eval.rs`);
  a new built-in must depend only on its arguments and the size.
- `patina bench examples/mossy_stone.pat` before and after any change that could cost time.
- Surface words live in `src/surface.rs`: they build expressions (`Mask`, `MatNode`) that `apply`
  evaluates per texel (`src/apply.rs`, `shade`). Anything that needs a neighbourhood (blur, warp,
  cavity) works on patterns only and refuses masks with a message.
- `python bench/compare.py <blender> <patina>` reruns the Blender comparison.
- Record progress in `docs/status.md`.
