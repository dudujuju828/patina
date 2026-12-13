# Planed wood, grain running along x. One texture covers 1 m.
# Growth rings cut lengthwise show as long bands. Two layers of noise stretched along the grain
# bend them, so the spacing varies and some rings sweep into the long arches of flat-sawn boards.
sweep = noise(scale=2, octaves=2, sx=0.3, seed=4)
wobble = noise(scale=6, octaves=3, sx=0.2, seed=5)
rings = stripes(freq=26, dir="y") | warp(sweep, 0.22) | warp(wobble, 0.03)
late = rings | pow(9)                                    # thin latewood lines
early = rings | pow(2)                                   # the softer band each line fades out of
fibre = noise(scale=96, octaves=3, sx=0.03, seed=8)      # fine fibres along the grain
tone = noise(scale=2, octaves=2, sx=0.2, seed=2)         # slow colour drift along the board
g = late * 0.45 + early * 0.2 + fibre * 0.2 + tone * 0.15
out = material(
  color = ramp(g, "#c9a074", "#b08356", "#8e6440", "#6a4528"),
  rough = 0.55 + late * 0.1 + fibre * 0.12,
  height = 0.5 - late * 0.08 + fibre * 0.12,
  normal = 0.35,
  kind = "wood")
