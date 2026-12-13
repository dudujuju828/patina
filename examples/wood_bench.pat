# Bench wood for `patina apply`: grain along each board, boards in two shades, corners worn pale.
project = "pieces"          # each separate piece gets its own frame: grain along its long side
honey = wood(seed=4)
umber = wood(seed=4, light="#a9825a", dark="#50351f")
boards = layer(honey, umber, piece(seed=3) | threshold(0.5, soft=0.25))
# Hands and weather rub the corners: paler, smoother wood along convex edges, in patches.
worn = material(color = ramp(noise(96, octaves=3, sx=0.03, seed=8), "#cdab80", "#bb9670"), rough = 0.45, normal = 0.2, kind = "wood")
rub = edge(0.007) * (0.35 + noise(scale=10, octaves=3, seed=6) * 0.65)
out = boards | layer(worn, rub | threshold(0.55, soft=0.15))
