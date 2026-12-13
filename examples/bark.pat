# Tree bark with patches of lichen-like moss. Plates run down the texture (the branch direction).
trunk = bark(plate=0.1, along=4)
lichen = moss(clump=0.015, lush="#5d6b3a", dry="#8a8f5a")
patches = noise(2, octaves=3, seed=5, sy=0.5) | threshold(0.68, soft=0.08)
out = trunk | layer(lichen, patches * cavity(trunk | height_of, 0.02))
