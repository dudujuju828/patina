# Patina standard recipes. Written in Patina itself, so you can read, copy and change them.
# Sizes are in metres; `tile` is how many metres one texture covers (default 1).

# Stone blocks: cells give each stone its own tone, cracks run between them, fine noise roughens it.
def stone(scale=5, seed=1, dark="#55574f", light="#7d7f77", matte=0.88) = material(
  color = (cells(scale, seed=seed) * 0.45 + noise(scale * 4, octaves=4, seed=seed + 1) * 0.55)
    * (0.55 + 0.45 * invert(cracks(scale, 0.08, seed=seed)))
    | ramp(dark, light),
  rough = matte - noise(scale * 6, octaves=2, seed=seed + 2) * 0.1,
  height = invert(cracks(scale, 0.08, seed=seed)) * 0.65 + noise(scale * 6, octaves=4, seed=seed + 3) * 0.35,
  kind = "stone")

# Rock face: solid rock without joints. Broad blotches `blotch` metres across, fine grain, and dark
# streaks running up the texture (= up the world), where water runs down a cliff.
def rock(blotch=0.15, seed=5, dark="#4a4640", light="#8a857b", streaks=0.5, matte=0.85) = material(
  color = (noise(tile / blotch, octaves=6, seed=seed) * 0.55 + noise(tile * 6 / blotch, octaves=3, seed=seed + 1) * 0.45)
    * (1 - streaks * 0.6 * levels(noise(tile * 0.8 / blotch, octaves=4, seed=seed + 2, sy=0.15), 0.45, 0.9))
    | ramp(dark, light),
  rough = matte - noise(tile * 6 / blotch, octaves=2, seed=seed + 3) * 0.1,
  height = ridged(tile / blotch, octaves=5, seed=seed + 4) * 0.6 + noise(tile * 6 / blotch, octaves=3, seed=seed + 1) * 0.4,
  kind = "stone")

# Moss: clumps `clump` metres across, with fine fuzz inside each clump. Very rough, never shiny.
def moss(clump=0.03, seed=7, deep="#26361a", lush="#41592a", dry="#727b3f") = material(
  color = noise(tile / clump, octaves=3, seed=seed) * 0.65 + noise(tile * 3 / clump, octaves=2, seed=seed + 1) * 0.35
    | ramp(deep, lush, dry),
  rough = 0.95,
  height = noise(tile / clump, octaves=3, seed=seed) * 0.7 + noise(tile * 3 / clump, seed=seed + 1) * 0.3,
  kind = "moss")

# Bark: plates `plate` metres across, stretched `along` times down the texture (the branch direction),
# with deep fissures between them.
def bark(plate=0.08, seed=3, dark="#2b241e", light="#6e6153", along=4) = material(
  color = (cells(tile / plate, seed=seed, sy=1 / along) * 0.35 + ridged(tile / plate, octaves=4, seed=seed + 1, sy=1 / along) * 0.65)
    * (0.5 + 0.5 * invert(cracks(tile / plate, 0.2, seed=seed, sy=1 / along)))
    | ramp(dark, light),
  rough = 0.9,
  height = invert(cracks(tile / plate, 0.2, seed=seed, sy=1 / along)) * 0.55 + ridged(tile / plate, octaves=4, seed=seed + 1, sy=1 / along) * 0.45,
  kind = "bark")

# Matte plaster: soft blotchy tone, very fine grain, almost no relief.
def plaster(seed=11, dark="#bdb5a6", light="#d8d1c3", matte=0.92) = material(
  color = noise(tile * 2, octaves=6, seed=seed) | ramp(dark, light),
  rough = matte - noise(tile * 8, octaves=3, seed=seed + 1) * 0.06,
  height = noise(tile * 24, octaves=4, seed=seed + 2),
  normal = 0.3,
  kind = "plaster")

# Bare iron: fully metal, fine brushed variation in roughness.
def iron(seed=21, dark="#9a9da1", light="#b4b7bb", polish=0.35) = material(
  color = noise(tile * 6, octaves=4, seed=seed) | ramp(dark, light),
  rough = polish + noise(tile * 10, octaves=3, seed=seed + 1) * 0.15,
  metal = 1,
  height = noise(tile * 30, octaves=3, seed=seed + 2),
  normal = 0.04,
  kind = "metal")

# Rust: rough, not metal, orange-brown blotches.
def rust(seed=23, dark="#4a2513", mid="#8a4420", light="#a8642f") = material(
  color = noise(tile * 10, octaves=5, seed=seed) | ramp(dark, mid, light),
  rough = 0.9,
  height = noise(tile * 14, octaves=4, seed=seed + 1),
  kind = "rust")

# Leaves: a mat of overlapping leaves `leaf` metres across. Each leaf is one cell with its own tone and
# a domed surface; slightly waxy, so rougher than polished but smoother than moss.
def leaves(leaf=0.06, seed=31, deep="#1d3512", mid="#355a1f", light="#6a8a35") = material(
  color = (cells(tile / leaf, seed=seed) * 0.6 + noise(tile * 2, octaves=3, seed=seed + 1) * 0.4)
    * (0.55 + 0.45 * invert(voronoi(tile / leaf, seed=seed)))
    | ramp(deep, mid, light),
  rough = 0.62 + noise(tile / leaf, octaves=2, seed=seed + 2) * 0.15,
  height = invert(voronoi(tile / leaf, seed=seed)) * 0.75 + cells(tile / leaf, seed=seed) * 0.25,
  kind = "foliage")

# Planed wood with the grain along x: growth rings `ring` metres apart, cut lengthwise so they show as
# long wavering bands (some sweep into the arches of flat-sawn boards), thin dark latewood lines, fine
# fibres and a slow colour drift. With `project = "pieces"`, `patina apply` lays it along every board.
def wood(ring=0.04, seed=4, light="#c9a074", dark="#6a4528") = material(
  color = (stripes(tile / ring, dir="y") | warp(noise(tile * 2, octaves=2, sx=0.3, seed=seed), 0.22) | warp(noise(tile * 6, octaves=3, sx=0.2, seed=seed + 1), 0.03) | pow(9)) * 0.45
    + (stripes(tile / ring, dir="y") | warp(noise(tile * 2, octaves=2, sx=0.3, seed=seed), 0.22) | warp(noise(tile * 6, octaves=3, sx=0.2, seed=seed + 1), 0.03) | pow(2)) * 0.2
    + noise(tile * 96, octaves=3, sx=0.03, seed=seed + 4) * 0.2 + noise(tile * 2, octaves=2, sx=0.2, seed=seed + 2) * 0.15
    | ramp(light, dark),
  rough = 0.55 + (stripes(tile / ring, dir="y") | warp(noise(tile * 2, octaves=2, sx=0.3, seed=seed), 0.22) | warp(noise(tile * 6, octaves=3, sx=0.2, seed=seed + 1), 0.03) | pow(9)) * 0.1
    + noise(tile * 96, octaves=3, sx=0.03, seed=seed + 4) * 0.12,
  height = 0.5 - (stripes(tile / ring, dir="y") | warp(noise(tile * 2, octaves=2, sx=0.3, seed=seed), 0.22) | warp(noise(tile * 6, octaves=3, sx=0.2, seed=seed + 1), 0.03) | pow(9)) * 0.08
    + noise(tile * 96, octaves=3, sx=0.03, seed=seed + 4) * 0.12,
  normal = 0.35,
  kind = "wood")

# Black (forged) iron: the dark oxide scale that covers hot-worked iron. It is not bare metal (bare
# metal reflects most light, so it is bright): scale is a dark, slightly sheened non-metal, with
# hammer marks and a few bright worn flecks where bare iron shows through.
def black_iron(seed=41, dark="#1e1f21", light="#3c3d40") = material(
  color = (noise(tile * 6, octaves=4, seed=seed) * 0.6 + cells(tile * 14, seed=seed + 1) * 0.4) | ramp(dark, light),
  rough = 0.55 + noise(tile * 10, octaves=3, seed=seed + 2) * 0.2,
  height = cells(tile * 14, seed=seed + 1) * 0.5 + noise(tile * 30, octaves=3, seed=seed + 3) * 0.5,
  normal = 0.6,
  kind = "scale")

# Brick wall in running bond: courses `course` metres high, bricks `length` metres long, mortar joints
# `joint` wide as a share of a course. Each brick gets its own tone; the mortar is recessed and rougher.
def brick(course=0.075, length=0.225, joint=0.14, seed=31, dark="#7e412e", light="#ad684c", mortar="#a19b90", matte=0.85) = material(
  color = mix(
    brick_tone(tile / course, tile / length, seed=seed) * 0.45 + noise(tile / course * 2, octaves=4, seed=seed + 1) * 0.55
      | ramp(dark, light),
    noise(tile / course * 4, octaves=3, seed=seed + 2) | ramp("#87817a", mortar),
    bricks(tile / course, tile / length, joint, seed=seed)),
  rough = matte + bricks(tile / course, tile / length, joint, seed=seed) * 0.08 - noise(tile / course * 6, octaves=2, seed=seed + 3) * 0.06,
  height = invert(bricks(tile / course, tile / length, joint, seed=seed)) * 0.75 + noise(tile / course * 3, octaves=4, seed=seed + 4) * 0.25,
  kind = "brick")
