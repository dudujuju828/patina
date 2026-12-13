# How Patina came about: the conversation

Patina started as a conversation with an AI coding agent (Claude Code, 13 December 2026), beginning
with a viral headless 3D modelling engine and ending with the idea for this project. Every question is
recorded here in order, with a summary of the answer and the direction it set. The design that came out
of it is in [ideal.md](ideal.md); how to measure it is in [benchmarks.md](benchmarks.md).

---

## Part 1: Sculta, an AI-native modelling engine

### 1. "What's the name of the new viral 3D modelling software that can create shapes, a sculptor or something?"
**Answer.** First guesses were Nomad Sculpt, SculptGL, Womp, Shapelab and the AI generators Meshy and
Tripo. After the clarification "people are saying it replaces Blender... Sculta, maybe", it was identified
as **Sculta** ([github.com/wrong-nebula/sculta](https://github.com/wrong-nebula/sculta)): a GPL-3.0,
pure-Rust, headless 3D modelling engine for AI agents, with a CLI, a WASM build and an MCP server. The
repository was created on 2 December 2026 and had about 22,600 stars eleven days later.
**Direction.** Sculta is not a sculpting app for people. It is an engine that agents drive with text.

### 2. "Could you clone that and build it?"
**Answer.** It was cloned and its build scripts and dependencies reviewed (no `build.rs`; only serde,
serde_json, thiserror and smallvec). It built in release mode in 77 seconds, producing two 4.6 MB
binaries. The README's example (a plate with five holes) evaluated in 6 ms.
**Direction.** A small dependency tree is part of why it builds and starts quickly.

### 3. "Yes, connect it."
**Answer.** `sculta-mcp` answered an MCP handshake over stdio with four tools (`eval`, `inspect`, `tx`,
`export`) and was registered with Claude Code for all projects.

### 4. "Let's test it. Render a cube."
**Answer.** `box(2, 2, 2)` built in 0.5 ms (39 ms for the whole run), with a four-view PNG and a GLB.

### 5. "Explain how it works, really simply."
**Answer.** A model is corner points joined into faces. Sculta lets you describe a shape in words instead
(`box`, `cyl`), chain operations with `|`, cut and join shapes, check after each step that the result is
still sealed (watertight), and render or export it. It is fast because it is one small compiled program.
It suits agents because everything going in and coming out is text.

### 6. "Render me the body of a character, a very basic one."
**Answer.** A mannequin from nine primitives, 1.72 m tall, built in 32 ms.

### 7. "How were you able to do that so quickly?"
**Answer.** The description was about 15 lines; `sculta spec` fits the whole language on one screen; the
build took milliseconds; and the text report (sizes, sealed or not) let the result be checked without
looking at it, so one attempt was enough.
**Direction.** *Short to write + instant to run + checkable by numbers* is the formula.

### 8. "Make it a bit better."
**Answer.** A lofted torso, tapered limbs, joints, an oval head and rounded feet. A large close-up render
exposed shoulder "pads", flat rings at the hips and a ledge at the neck; each was fixed with one number.

### 9. "So rendering is also quicker than Blender?"
**Answer.** Only for quick previews. Sculta's renderer is deliberately simple (facing-angle shading, a
little crease shadow, outlines). Blender's Eevee and Cycles do lighting, shadows, reflections and
materials. Sculta's own speed claims are about building models, not rendering.

### 10. "How about rigging?"
**Answer.** Sculta doesn't rig, by design: its roadmap lists rigging as a companion app (BoneDry), and it
drops skeletons from imported files. The options are BoneDry (unverified for characters), Tripo's
auto-rig, or Blender. A mannequin built from parts can use a rigid rig instead.

### 11. "Create the models in this scene using Sculta." (a foggy graveyard picture)
**Answer.** Nine models were made from cut-outs of the picture, each compared against its cut-out: a domed
cross monument, a pedestal monument, arched, pointed and broken headstones, a grave cross, a slab tomb, an
iron fence section and a bare tree. Two Sculta limits came up: a cap of 2,048 macro calls (tree branches
were built level by level from tuple lists instead) and lines that continue only with `|`.
**Direction.** Hard-surface shapes work well. Organic detail (foliage) and **surfaces** do not: every model
came out a flat colour.

---

## Part 2: from modelling to texturing

### 12. "Simple 3D modelling has been solved by AI, but texturing, animating and rendering haven't. What AI solutions exist, and what are people working on?"
**Answer.** A four-strand research report (texturing, rigging and animation, rendering and lighting,
agent pipelines). Main texturing findings:
- Hosted generators (Meshy, Tripo, Rodin, Hunyuan3D) all advertise PBR maps and lighting removal.
- Adobe removed generative AI from Substance 3D Sampler in 5.1.2 (November 2025).
- Researchers are having language models build editable material graphs (VLMaterial, MultiMat for
  Substance Designer, MaterialApprentice in July 2026), but **no shipped product does it**.
- Getting metallic and roughness right for relighting is still listed as unsolved.

### 13. "How does Sculta work differently? Is it just predefined shapes and a language for 3D models?"
**Answer.** Mostly, but the shapes and the idea of modelling in code are not new: Blender has primitives,
and OpenSCAD has done code modelling since 2010. Sculta contains no AI; the AI is whoever writes the
script. What is new is that every choice favours an AI author: compact text, parts named by meaning
(`top_rim`, not edge 12), a report after every step, refusing broken results, and millisecond runs.

### 14. "So it's chaining the models that lets it work?"
**Answer.** Chaining is notation. What works is constructive solid geometry (complex shapes from joining
and cutting simple ones), with the hard engineering inside the boolean operations, plus the report that
lets an AI check each step without seeing it.

### 15. "Can't the same idea apply to textures, with simple noise or patterns?"
**Answer.** Yes. It already exists as **procedural texturing** (Substance Designer, Blender shader nodes,
Houdini): noise, cells, stripes and gradients combined with mix, mask, warp and threshold, and driven by
the model's shape ("moss on up-facing surfaces and in crevices"). It falls short on one-off detail
(inscriptions, faces), on checking (no number says "looks like stone") and on fitting the model (UVs).
**Direction.** For stone, moss, wood and metal, an AI writing procedural recipes is probably the most
reliable texturing route. Image models stay useful for unique details.

### 16. "How could that be made AI-native the way Sculta was? What deficits does it need to fill?"
**Answer.** Copy Sculta's five choices; each exposes a gap in today's tools:
1. **Short text, not node graphs.** Today's files are huge XML or verbose Python.
2. **Places named by meaning**: `up`, `crevice`, `edge`, `sheltered`, `along` (the branch direction).
3. **A report after every step**, the biggest gap: valid physical values, seam and tiling scores, mask
   coverage, texel density, and a match score against a reference photo.
4. **Strictness**: refuse physically wrong materials and say why.
5. **Speed**: bake in well under a second, with no licensed desktop app.

Plus two texture-specific gaps: getting onto the surface (UVs, or triplanar projection to avoid them) and
unique detail (let an image model paint decals at named spots). Output standard PBR maps and MaterialX.
**Direction.** The hard part is not drawing patterns. It is giving an AI a reliable way to tell, without
looking, whether a surface is right.

### 17. "What kind of benchmarks would a tool like this need?"
**Answer.** Two kinds: the tool on its own (bake speed, determinism, seam error, PBR validity,
cross-renderer agreement, how much of a material library it can express) and agents doing jobs with it
(match a scanned material from a photo and score it under several lights; place effects by rule and score
coverage; edits that change one property only; consistency across a set; text-to-material rated by
artists; tokens, attempts and pass rate). Run the same tasks through Blender nodes and image-model
texturing as baselines, validate the scores against blind artist ratings, and publish the harness.
**Direction.** If only one benchmark: **photo matching scored under several lights**.

### 18. "How would it account for different textures, like moss, tree bark, or more matte textures?"
**Answer.** Every material is the same few channels (colour, roughness, metalness, height/normal,
occlusion, sometimes translucency). What differs is which patterns feed which channel, at what scale, and
where:
- **Matte** is a setting (high roughness), not a pattern.
- **Moss** is clumpy at two scales, very rough, and placed by rules (up, crevice, shade, near the ground,
  with soft edges).
- **Bark** runs *along* the branch: stretched plates and deep fissures, so it needs the branch direction,
  which a code-built model knows.

A language would ship named recipes (`moss(clump=0.03)`), take sizes in metres, layer materials with
placement rules, and check each kind against typical ranges from scanned libraries. Close up, moss and
bark become geometry (fur shells, displacement), which textures alone can't do.

### 19. "Could you build a quick prototype, after documenting every question, answer and direction, and the ideal case? The only intentions: fast iteration and native to AI. Public GitHub repo, in Rust so it builds quickly."
**Answer.** This repository. The prototype is described in the [README](../README.md); its progress is
tracked in [status.md](status.md).
