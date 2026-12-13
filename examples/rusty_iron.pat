# Iron with rust spreading from blotches. Metal and rust are both all-or-nothing; only the
# edges between them are part-metal.
metal = iron(polish=0.3)
spread = noise(3, octaves=5, seed=4) | warp(noise(4, octaves=3, seed=8), 0.04) | threshold(0.55, soft=0.02)
out = metal | layer(rust(), spread)
