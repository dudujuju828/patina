# fit(): say what the numbers should be and let Patina set them, instead of guessing ramp stops.
# Here: a darker, smoother stone than the recipe, and moss of one given colour. With no targets,
# fit() moves whatever is outside the material kind's measured band just inside it.
rock = stone(scale=4, seed=2) | fit(brightness=95, rough=0.75)
growth = moss() | fit(color="#4d5a2c")
where = cavity(rock | height_of, 0.04) * 0.7 + noise(3, octaves=3, seed=9) * 0.3 | threshold(0.5, soft=0.1)
out = rock | layer(growth, where)
