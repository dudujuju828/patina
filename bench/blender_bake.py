# Blender: bake a procedural stone material (colour, roughness, normal) into every part's UVs, timed.
# usage: blender -b -P blender_bake.py -- model.glb out_dir size samples device
import bpy, sys, time, os
t_start = time.perf_counter()
a = sys.argv[sys.argv.index("--") + 1:]
model, out, size, samples, device = a[0], a[1], int(a[2]), int(a[3]), a[4]
os.makedirs(out, exist_ok=True)
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.gltf(filepath=model)
s = bpy.context.scene
s.render.engine = "CYCLES"
s.cycles.samples = samples
s.cycles.use_denoising = False
if device != "CPU":
    prefs = bpy.context.preferences.addons["cycles"].preferences
    prefs.compute_device_type = device
    prefs.get_devices()
    for d in prefs.devices:
        d.use = d.type == device
    s.cycles.device = "GPU"

def stone_material():
    m = bpy.data.materials.new("proc_stone")
    m.use_nodes = True
    nt = m.node_tree
    N = nt.nodes
    L = nt.links
    bsdf = N["Principled BSDF"]
    tc = N.new("ShaderNodeTexCoord")
    vor = N.new("ShaderNodeTexVoronoi"); vor.inputs["Scale"].default_value = 5.0; vor.feature = "DISTANCE_TO_EDGE"
    noi = N.new("ShaderNodeTexNoise"); noi.inputs["Scale"].default_value = 12.0; noi.inputs["Detail"].default_value = 6.0
    L.new(tc.outputs["Object"], vor.inputs["Vector"]); L.new(tc.outputs["Object"], noi.inputs["Vector"])
    mixn = N.new("ShaderNodeMath"); mixn.operation = "MULTIPLY_ADD"
    L.new(noi.outputs["Fac"], mixn.inputs[0]); mixn.inputs[1].default_value = 0.4; L.new(vor.outputs["Distance"], mixn.inputs[2])
    ramp = N.new("ShaderNodeValToRGB")
    ramp.color_ramp.elements[0].color = (0.09, 0.09, 0.08, 1); ramp.color_ramp.elements[1].color = (0.22, 0.23, 0.21, 1)
    L.new(mixn.outputs[0], ramp.inputs["Fac"]); L.new(ramp.outputs["Color"], bsdf.inputs["Base Color"])
    rough = N.new("ShaderNodeMapRange"); rough.inputs["To Min"].default_value = 0.75; rough.inputs["To Max"].default_value = 0.92
    L.new(noi.outputs["Fac"], rough.inputs["Value"]); L.new(rough.outputs["Result"], bsdf.inputs["Roughness"])
    bump = N.new("ShaderNodeBump"); bump.inputs["Strength"].default_value = 0.6
    L.new(mixn.outputs[0], bump.inputs["Height"]); L.new(bump.outputs["Normal"], bsdf.inputs["Normal"])
    return m

t_setup = time.perf_counter()
mat = stone_material()
meshes = [o for o in s.objects if o.type == "MESH"]
images = {}
for o in meshes:
    o.data.materials.clear(); o.data.materials.append(mat)
bake_s = 0.0
for o in meshes:
    for pas in ["DIFFUSE", "ROUGHNESS", "NORMAL"]:
        img = bpy.data.images.new(f"{o.name}_{pas}", size, size, float_buffer=False)
        node = mat.node_tree.nodes.new("ShaderNodeTexImage"); node.image = img
        mat.node_tree.nodes.active = node
        bpy.ops.object.select_all(action="DESELECT"); o.select_set(True); bpy.context.view_layer.objects.active = o
        t = time.perf_counter()
        if pas == "DIFFUSE":
            bpy.ops.object.bake(type="DIFFUSE", pass_filter={"COLOR"}, margin=8)
        else:
            bpy.ops.object.bake(type=pas, margin=8)
        bake_s += time.perf_counter() - t
        img.filepath_raw = os.path.join(out, f"{o.name}_{pas}.png"); img.file_format = "PNG"; img.save()
        mat.node_tree.nodes.remove(node)
print(f"PATINA_BENCH device={device} samples={samples} size={size} parts={len(meshes)} startup_import_s={t_setup - t_start:.3f} bake_s={bake_s:.3f} total_s={time.perf_counter() - t_start:.3f}")
