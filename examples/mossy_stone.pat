# Stone with moss growing in the cracks and low spots, a little damp.
rock = stone(scale=4, seed=2)
growth = moss(clump=0.03)

# Moss goes where the stone is lower than its surroundings (cavity), broken up by large noise
# so it grows in patches rather than evenly in every crack.
where = cavity(rock | height_of, 0.04) * 0.7 + noise(3, octaves=3, seed=9) * 0.3
  | threshold(0.45, soft=0.1)

out = rock | layer(growth, where) | wet(0.15)
