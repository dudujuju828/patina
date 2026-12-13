# An old bench left outside: grey weathered wood, moss and grime where it is sheltered and damp.
project = "pieces"
grey = wood(seed=4, light="#9a9284", dark="#4f4a42")
growth = moss(clump=0.015)
damp = sheltered(0.08) * 2.2 + crevice(0.015) * 0.8 + near_ground(0.15) * 0.9 + up() * 0.15
out = grey | layer(growth, damp * (0.3 + noise(10, octaves=3, seed=5) * 0.7) | threshold(0.42, soft=0.08)) | wet(sheltered(0.08) * 0.8)
