# Weathered stone with moss where moss really grows: on tops that catch rain, in the inside corners
# where steps meet, and creeping up from the ground. Broken into patches by large noise.
rock = stone(scale=6, seed=2)
growth = moss(clump=0.03)
settle = up() * 0.75 + crevice(0.05) + near_ground(0.4) * 0.8
where = settle * (0.4 + noise(4, octaves=3, seed=9) * 0.6) | threshold(0.5, soft=0.12)
out = rock | layer(growth, where) | wet(near_ground(0.25) * 0.5)
