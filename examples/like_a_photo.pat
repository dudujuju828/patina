# fit(like=): take a material's colours from a photo, keeping its pattern. Each pixel gets the
# photo's colour at its own brightness rank (darkest to darkest, mortar-bright to mortar-bright), so
# the mean colour, spread and saturation follow the photo. width= is how many metres the photo
# shows across; with it, the report compares feature sizes and says how much to scale the recipe.
# The photo: Poly Haven "brick_wall_02" (CC0), 2 m across, at 512 px.
out = brick(course=0.15, length=0.45, joint=0.2) | fit(like="pictures/brick_wall_02.jpg", width=2)
