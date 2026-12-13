# Deliberately wrong: a gradient does not tile, the colour is too dark to be real, and
# "moss" this shiny and neon is not moss. Strict mode refuses to write this and says why.
out = material(
  color = gradient("y") | ramp("#000000", "#050505", "#39ff14"),
  rough = 0.2,
  kind = "moss")
