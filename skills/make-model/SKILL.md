---
name: make-model
description: Makes a finished, textured 3D model (.glb) from a description, using only Sculta (shape, in code) and Patina (procedural PBR textures placed by the shape). Writes the Sculta script, exports the parts with UVs, writes Patina materials that put moss, rust, wear and grain where the shape says they belong, checks both from their own renders, and hands back the model, its scripts and a picture. Use when the user asks for a 3D model, prop or asset to be made ("make a model of", "model a", "I need a 3D ...") or invokes /make-model with a description.
---

# Make a textured 3D model with Sculta and Patina

The request after the command is the brief: what to make, and anything about its look, size or
condition. Two tools do all of the work:

- **Sculta** builds the shape from a script (`.sculta`) and exports it as `.glb`.
- **Patina** textures that `.glb` from material scripts (`.pat`): colour, roughness, metal and
  normal maps baked into each part's UVs, with layers placed by the real surface.

Use nothing else to model or texture (no Blender, no image generators, no downloaded assets).

## Where the tools are

If a file `tools.local.md` sits beside this skill, it says where `sculta` and `patina` are on this
machine: use those. Otherwise use them from PATH; failing that, release builds in their repositories
(`<repo>/target/release/sculta(.exe)`, `patina(.exe)`). If none is there, ask the user where they are
rather than installing anything.

Both have MCP servers (`sculta-mcp`, `patina serve`). The CLI commands below always work. If the
`patina_apply` tool is available, prefer it for the texturing loop in step 3: it keeps the model's
geometry and the materials' unchanged steps between calls, returns the preview as an image, and with
`"write": false` only reports, so each adjustment comes back in a few hundred milliseconds.

## 0. Before starting

- If your instructions keep a model library (a folder or index of finished models), look there first
  for something to reuse or adapt, and follow its rules for filing the result at the end.
- Make a working folder named for the model. Everything below goes in it.
- Read the two references once, in full: `sculta spec` (and `sculta spec <topic>` only when you need
  that topic: curves, deform, uv, remesh, scene) and `patina spec` plus `patina prelude`.

## 1. Plan the object

Write down, before any code:

1. **Real size in metres** (height, width, depth) and the main proportions. Use what the object is
   in life: a bench seat is about 0.45 m high, a door about 2 m, a mug about 0.1 m.
2. **Parts by material.** One Sculta part per material or per separately textured thing (for
   example `Frame`, `Seat`, `Cushion`). Patina maps materials by part name, so name parts for what
   they are made of.
3. **Separate pieces inside a part.** Boards, slats, bricks or stones that should each get their
   own grain or tone must not touch inside one part (Sculta unions touching shapes into one solid).
   Leave a small gap (a few millimetres), or put them in different parts.
4. **The look**, per part: base material, and what weathers where (moss on tops and in crevices,
   rust low down and in seams, worn paint on edges, grime where sheltered).

## 2. Build the shape with Sculta

- Sculta is Z-up and in metres. The exported `.glb` (and so `patina inspect`) is Y-up: Sculta's z,
  the height, is the `.glb`'s y.
- Every exported part ends with `| unwrap()` so it has UVs. A part without UVs cannot be textured.
- Prefix helper shapes (cutters, guides) with `_`, so they stay out of the export.
- Use `smooth(angle)` on rounded parts and leave flat-sided ones flat.
- A comprehension takes one `for`. For a grid or a set of placements, loop over a list of tuples.
  A list of shapes is their union wherever one shape is expected.

A small complete script, to copy the shape of (a stool: three parts, one per material):

```
# Z is up, metres.
H = 0.45
S = 0.40
leg = 0.04
def corner(x, y) = box(leg, leg, H - 0.03, at=(x, y, (H - 0.03) / 2))
spots = [(-1, -1), (1, -1), (-1, 1), (1, 1)]
Seat = box(S, S, 0.03, z0=H - 0.03) | bevel(top_rim, 0.006) | unwrap()
Legs = [corner(sx * (S / 2 - 0.04), sy * (S / 2 - 0.04)) for (sx, sy) in spots] | unwrap()
_ring = box(S - 0.06, S - 0.06, 0.02, z0=0.12)
Bands = _ring | cut(box(S - 0.068, S - 0.068, 0.04, z0=0.11)) | unwrap()
```

The four legs do not touch, so Patina sees them as four pieces (each gets its own grain). If the
brief leaves a choice open (a lid or not, how many boards), take the common form and say what you
chose when you report.

Build and look:

```
sculta eval --scene --out model.glb --render shape.png --view quad model.sculta
```

Check the report: every part `WT=ok NM=0`, and the sizes match your plan. Open `shape.png` and
compare it with the brief: proportions, parts present, nothing floating or intersecting by mistake.
Fix and re-run until it is right. Shape problems are cheaper to fix now than after texturing.

## 3. Texture it with Patina

1. `patina inspect model.glb`: the part names to map, each part's size and height, and whether it
   has UVs. Every part you want textured must say "has UVs".
2. Write one `.pat` per material, starting from the prelude recipes (`stone` for cobbles, `rock` for solid rock, `moss`, `bark`,
   `wood`, `plaster`, `iron`, `black_iron`, `rust`, `leaves`, `brick`). Set `kind` (recipes do) so the
   range checks apply. When the brief names a colour or tone ("dark granite", "pale oak", "olive
   moss"), keep the recipe and state the number with `fit`: `stone() | fit(brightness=70)`,
   `wood() | fit(color="#c8a77e")`, `moss() | fit(color="#556b2f")`; also `rough=` and
   `saturation=`. Each lands exactly, and the report says what moved. Put `fit` on the recipe, before
   layers placed by surface words. Given a photo of the surface, match it instead:
   `brick() | fit(like="photo.jpg", width=2)` takes the photo's colours (`width` = metres it shows
   across; the report then says how much to scale the recipe so its features are the photo's size).
   `patina inspect photo.jpg` shows what it reads. A photo shows no roughness, so set `rough=` too.
3. Place weathering with surface words, not by hand: `up()`, `edge(w)`, `crevice(w)`,
   `near_ground(h)`, `sheltered(d)`, `piece(seed)`. Multiply by a `noise(...)` so it breaks into
   patches, and wrap the mask in `cover(mask, share)` to say how much of the part it covers:

   ```
   rock = stone(scale=4, seed=2)
   settle = (up() + crevice(0.05) * 0.8 + near_ground(0.3) * 0.6) * (0.4 + noise(5, octaves=3, seed=9) * 0.6)
   out = rock | layer(moss(), cover(settle, 0.25)) | wet(near_ground(0.25) * 0.5)
   ```

   `edge` and `crevice` find rounded and smooth-shaded folds too, and where separate parts touch
   (a post on a slab), but fainter than a sharp edge: give them a `cover()`.
   The `apply` report repeats each material's range warnings (roughness, brightness, saturation,
   metal for its kind). Fix them with `fit`, not by guessing ramp stops: `stone() | fit()` moves
   whatever is outside the kind's band just inside it, and the warning names the exact call.
   For wood, planks or anything with a grain, put `project = "pieces"` at the top so the grain runs
   along every separate piece (it applies to the whole script); `piece(seed)` gives each piece its own
   tone. Keep `wood()`'s default ring spacing (0.04 m) unless the brief asks for fine-grained wood:
   smaller values make the grain busy.

   The report lists each layer with its own mask's share of the part, which is what `cover()` aims
   at. A later layer drawn over an earlier one hides part of it, so the share you see of the earlier
   layer can be smaller; the bottom row of the preview shows both.
4. Apply and look:

   ```
   patina apply model.glb --map Seat=wood.pat --map Frame=iron.pat --out model_textured.glb
   ```

   Read the report: each layer's coverage per part, warnings (fix every one; each says how), and the preview
   file it names. **Open the preview.** The top row shows the textured model from two sides; the
   bottom row paints each layer in the colour the report names, so you can see exactly where moss,
   rust or wear landed. Check it against the brief: right places, right amount, grain direction,
   colours that read as the material.
5. Adjust and re-apply. Most fixes are one number: a `cover` share, a word's width, a noise scale.
   While tuning, add `--check` (or pass `"write": false` to `patina_apply`): the same report and
   preview, without writing the model. Iterate until it is right, typically in 2 to 5 applies.

If a script is refused (exit 3), the report says which check failed and why; fix the material
rather than switching off strict mode.

## 4. Finish

Make the final picture with the final apply:

```
patina apply model.glb --map ... --out model_textured.glb --picture picture.png
```

`picture.png` shows the model alone, one view, evenly lit, on a plain background. Look at it once
more. Then leave in the working folder:

- `model.sculta`: the shape script.
- The `.pat` material scripts.
- `model_textured.glb`: the finished model (and `model.glb`, the untextured export).
- `picture.png` and the last `*_preview.png`.

If your instructions keep a model library, file the model there now, following its rules, with
the Sculta and Patina scripts as the scripts that made it and `picture.png` as its picture.

## Report

Tell the user, briefly: what was made and its size in metres, the parts and their materials, each
weathering layer and how much of its part it covers, where the files are, and what you would
improve next. Show the picture. Say plainly anything you did not check or could not get right.
