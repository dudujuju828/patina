# Agent-loop test

Patina is meant to be used by AI agents, so the honest test is to hand a fresh agent nothing but the
tool and a brief, and watch. This is that test, run twice on 13 December 2026: once on 0.4.0, then
again after fixing what the agents tripped on.

## How it was run

- Four briefs on four real models (three made with Sculta, one from a model library):
  - **Anvil** (parts `anvil`, `face`): dark forged iron, rust in crevices and low down on 15-35% of
    the body; a polished face plate with light rust at its edges.
  - **Bench** (`Slats`, `Legs`, `Rails`): painted dark green, worn through to bare wood along edges
    and corners on 8-20% of each part, grain along each board.
  - **Monument** (`PedestalMonument`): grey granite, moss on 20-35% (tops and crevices, not open
    walls), darker and damp near the ground.
  - **Tree** (`Trunk`, `Canopy`): bark with plates running up the trunk, moss on 5-20% of the trunk
    low down, leafy canopy in mixed greens.
- Each agent started cold. It could run Patina only through a wrapper that logged every call, was
  told not to read Patina's source, and learned only from `patina`, `patina spec`, `patina prelude`,
  error messages and reports. Two briefs went to a Sonnet-class model, two to a Haiku-class one.
- Each agent ended by listing everything that confused it, slowed it down or made it guess.

## Round 1 (0.4.0)

| Brief | Model | Patina calls | Failed | Applies | Coverage on target |
|---|---|---|---|---|---|
| Anvil | Sonnet | 6 | 0 | 3 | 25% after 3 tries |
| Bench | Haiku | 8 | 0 | 3 | 15-18% after 3 tries |
| Monument | Haiku | 7 | 0 | 3 | 24% after 3 tries |
| Tree | Sonnet | 4 | 0 | 1 | 13% (first try) |

![The four round-1 results rendered: anvil, bench, monument, tree.](images/agent_round1.jpg)

Every result was acceptable, and no call failed. What they said, by how many agents said it:

1. **No way to see the result on the model (4 of 4).** `apply` gave numbers but no picture, so
   grain direction, where rust landed or whether moss stayed off the walls went unchecked.
2. **Coverage by trial and error (3 of 4).** Hitting "20-35%" meant guessing a threshold, applying,
   reading the coverage, and guessing again.
3. **Unstated meanings (4 of 4).** What range each surface word returns and how it falls off; what
   "covers 24%" is measured over; which argument of `layer()` shows; what `wet()` does; what the
   report's "% of the texture used" and px/m mean.
4. **The material-size warning (2 of 4)** cost a re-run, and its suggested size didn't match the
   size that cleared it.
5. Smaller: `rust()` had fixed colours; the help text said version 0.1.0.

## What changed

- **`apply` writes a preview** (`<out>_preview.png`, about 50 ms): the textured model from two
  sides, and below it the same views with every layer painted in a colour the report names. Over
  MCP, `patina_apply` returns it as an image.
- **`cover(mask, share)`** picks the threshold on each part so the mask covers that share of its
  surface. When the mask is flat over too much of the part to reach the share, it says so.
- **Material size is chosen** from the parts' texel density (1024 or 2048) unless forced.
- **The spec states** each word's range and falloff, what coverage means, `layer` and `wet`, the
  report lines, the per-kind ranges, and scale in metres.
- `rust()` takes colours; the version comes from the build.

## Round 2

| Brief | Model | Patina calls | Failed | Applies | Coverage on target |
|---|---|---|---|---|---|
| Anvil | Sonnet | 5 | 1 (strict refusal) | 2 | 25% at the first apply that ran |
| Bench | Haiku | 5 | 0 | 1 | 14% on every part, first try |
| Monument | Haiku | 5 | 0 | 2 | 28% first try (second apply tuned colour) |
| Tree | Sonnet | 5 | 0 | 2 | 14% first try |

![Round 2, monument: the agent's preview, with its moss layer shown in red below.](images/agent_monument_preview.png)

Every agent used `cover()` and looked at the preview. Applies fell from 10 to 7, and coverage was on
target at the first apply that ran, against one brief in four before. The preview also exposed a
mistake that round 1 could not see: the tree agent found its moss had pooled on the root flare
rather than climbing the trunk.

What round 2 still asked for, and what came of it:

- **List a model's parts and sizes (3 of 4):** `patina inspect model.glb` now gives each part's
  names, triangles, UVs, size and height range in metres.
- **Dark forged iron (1):** bare metal is bright, so the agent's dark metallic iron was refused.
  Black iron is really oxide scale, a non-metal: the new `black_iron()` recipe and `scale` kind.
- **Not done yet:** a granite recipe (`stone()` reads as flagstone); the material checks in the
  `apply` report; a way to see `wet()` in numbers.

## The whole loop: a model from one sentence

The same day, a fresh agent was given only the new
[`make-model` skill](../skills/make-model/SKILL.md) and one sentence: a weathered wooden storage crate,
about 0.6 x 0.4 x 0.4 m, separate planks, dark iron corner brackets, grey aged wood that is darker and
a little mossy low down and where planks meet, rust in the brackets' seams.

| Sculta calls | Failed | Patina calls | Failed |
|---|---|---|---|
| 5 (spec + 4 builds) | 2 (syntax: two `for` in one comprehension) | 6 (spec, prelude, inspect, 3 applies) | 0 |

![The agent's preview: the crate from two sides, and below, rust (red), moss (blue) and dark wood (yellow) where they landed.](images/crate_preview.png)

It found three more rough edges, now fixed: the skill shows a worked Sculta script and says a
comprehension takes one `for`; layer coverage counted only the visible part of a layer under
another one (40% asked, 15% reported); and the softness warning pushed it to force 4096 px materials
for tiny brackets, making the apply eight times slower for nothing.

## Numbers in the brief: `fit` (0.9.0)

A fresh agent, given only the CLI and its help, was asked for "dark charcoal granite whose mean
brightness is about 65 and whose roughness averages about 0.45, with olive-green moss of mean colour
close to #6b7a3a on about 20% of the monument, on upward-facing surfaces and near the ground". The
brief did not mention `fit`.

| Patina calls | Failed | Used `fit` |
|---|---|---|
| 9 (help, spec, inspect, 4 applies, 2 checks) | 0 | from its first script, for all three numbers |

Every fitted number landed exactly (`fit stone: brightness 105 -> 55, roughness 0.83 -> 0.41`;
`fit moss: mean colour #6b7a3a (asked #6b7a3a)`), and `cover()` put the moss on 20.1%.

What it found:

- **No way to check the finished surface (fixed).** It read the brief's numbers as the whole surface,
  moss included, and worked the mix out by hand (0.8 x 55 + 0.2 x 114 = 67). The `apply` report now
  gives each part's finished brightness, roughness and metal, layers included: for its script,
  *surface: brightness 67, roughness 0.45*, as it had estimated.
- **`fit` sets one material, not the mix.** That is by design (the pattern under a layer is the
  material's own); the spec now says so and points to the surface line.
- Small: `--check` without `--out` names its preview after the model; `'*=file.pat'` needs quotes in
  bash.

## Matching a photo: `fit(like=)` (0.10.0)

A fresh agent got the monument, a photo of a rock face and the brief "texture the monument so its
stone looks like the rock in rock_photo.jpg, which shows 2.4 m of rock face across; moss on the
upward-facing surfaces, about 15%". The brief did not mention `fit`.

| Patina calls | Failed | Used `fit(like=)` |
|---|---|---|
| 7 (help, spec, inspect model, inspect photo, prelude, 1 apply) | 0 | in its first script, with `width=2.4` |

It found `patina inspect photo.jpg` and `fit(like=)` from the help and spec, and its first apply landed
the photo's colours: *mean colour #614631 (asked #614631), spread 16 -> 22 (picture 22), median
saturation 0.08 -> 0.49 (picture 0.49), features match*; the finished surface read brightness 75
against the photo's 74, and the moss covered 15.0%.

What it found:

- **The pattern was wrong while every number matched (partly fixed).** `stone()` draws cobbles with
  cracks between them; the photo is a solid rock face. There was no crack-free stone, so there is now
  `rock(blotch, streaks)`: blotches, fine grain, dark streaks running down. The numbers cannot tell a
  cobble from a cliff, so choosing the recipe stays the agent's job, from the pictures.
- **No side-by-side with the photo** in the preview, which made the comparison hard. Not done yet.
- With features this large, a 1 m texture visibly repeats across a 2.4 m photo; `tile = 2.4` in the
  script makes one texture cover it. The spec now says so.

## Reproducing it

The briefs above are the whole prompt each agent got, plus where its folder and model were and the
rules (wrapper only, no source, report what was hard).
