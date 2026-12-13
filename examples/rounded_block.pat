# A rounded block on a slab: no sharp edges for the mesh to find, so edge() and crevice() come from rays.
worn = edge(0.05) | cover(0.15)
settled = crevice(0.08) | cover(0.06)
out = iron() | layer(rust(), settled) | layer(rust(seed=3), worn)
