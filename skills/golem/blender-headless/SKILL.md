---
name: blender-headless
description: Use when making a 3D model, scene, render or GLB/STL/OBJ file with Blender via a Python script, no window. CZ: 3D model, scéna, vykreslení v Blenderu.
version: 1
origin: human
---
# Blender ze skriptu, bez okna

Ověřeno s Blenderem 4.2 na Windows (scéna, náhled 960×540 a GLB za 14 s na procesoru).

## Postup
1. Najdi program: `Get-ChildItem "C:\Program Files\Blender Foundation\*\blender.exe"`. Když chybí, řekni to uživateli, sám nic neinstaluj.
2. Napiš skript `scena.py` podle kostry níž. Rozměry v metrech, osa Z je nahoru.
3. Spusť ho (výstupní složka je za `--`):
   `& "C:\Program Files\Blender Foundation\Blender 4.2\blender.exe" -b --factory-startup --python-exit-code 1 -P scena.py -- .`
4. Prohlédni `nahled.png` nástrojem `read`. Zkontroluj, že je vidět celý objekt, že části sedí na sobě a nic se neprolíná. Oprav skript a spusť znovu, nejvýš třikrát.
5. Ohlas soubory: `scena.blend` (úpravy v Blenderu), `scena.glb` (web a hry), `nahled.png`.

## Kostra
```python
import bpy, math, sys
from pathlib import Path
from mathutils import Vector

out = Path(sys.argv[sys.argv.index("--") + 1]).resolve()
bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene

def material(name, color, rough=0.6, metal=0.0):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    p = m.node_tree.nodes["Principled BSDF"]
    p.inputs["Base Color"].default_value = (*color, 1)
    p.inputs["Roughness"].default_value = rough
    p.inputs["Metallic"].default_value = metal
    return m

def made(name, mat):  # pojmenuje právě vytvořený objekt a dá mu materiál
    o = bpy.context.object
    o.name = name
    o.data.materials.append(mat)
    return o

# --- model: sem patří tvoje scéna ---
bpy.ops.mesh.primitive_cube_add(size=2, location=(0, 0, 1))
made("zdi", material("omitka", (0.8, 0.7, 0.5)))
bpy.ops.mesh.primitive_cone_add(vertices=4, radius1=1.8, depth=1.2, location=(0, 0, 2.6), rotation=(0, 0, math.pi / 4))
made("strecha", material("tasky", (0.5, 0.1, 0.06)))
# --- konec modelu ---

model = [o for o in scene.objects if o.type == "MESH"]
points = [o.matrix_world @ Vector(c) for o in model for c in o.bound_box]
low = Vector(min(p[i] for p in points) for i in range(3))
high = Vector(max(p[i] for p in points) for i in range(3))
center, radius = (low + high) / 2, (high - low).length / 2

bpy.ops.mesh.primitive_plane_add(size=radius * 40, location=(center.x, center.y, low.z))
ground = made("podlaha", material("podlaha", (0.35, 0.35, 0.35), 0.9))
bpy.ops.object.light_add(type="SUN", rotation=(0.8, 0.2, 0.6))
bpy.context.object.data.energy = 3
scene.world = bpy.data.worlds.new("obloha")
scene.world.use_nodes = True
scene.world.node_tree.nodes["Background"].inputs[0].default_value = (0.6, 0.7, 0.85, 1)

# kamera sama zarámuje celý model
bpy.ops.object.camera_add()
cam = scene.camera = bpy.context.object
scene.render.resolution_x, scene.render.resolution_y = 960, 540
half = math.atan(math.tan(cam.data.angle / 2) * 540 / 960)
side = Vector((1, -1.2, 0.6)).normalized()
cam.location = center + side * (radius * 1.1 / math.sin(half))
cam.rotation_euler = (-side).to_track_quat("-Z", "Y").to_euler()

scene.render.engine = "CYCLES"
scene.cycles.device = "CPU"  # grafiku drží jazykový model
scene.cycles.samples = 48
scene.cycles.use_denoising = True
scene.render.filepath = str(out / "nahled.png")
bpy.ops.render.render(write_still=True)
bpy.ops.wm.save_as_mainfile(filepath=str(out / "scena.blend"))
bpy.data.objects.remove(ground)
bpy.ops.export_scene.gltf(filepath=str(out / "scena.glb"), export_apply=True)
print("HOTOVO", len(model), "objektů")
```

## Co se plete
- `bpy.context.object` je poslední vytvořený objekt; po dalším `*_add` už ukazuje na nový.
- Zaoblené tvary: `bpy.ops.object.shade_smooth()` hned po vytvoření. Zkosené hrany: modifikátor
  `o.modifiers.new("hrany", "BEVEL")`, šířka `.width`.
- Díra nebo výřez: modifikátor `BOOLEAN` s `operation = "DIFFERENCE"`, řezací objekt pak
  `hide_render = True` a před exportem smazat.
- STL pro tisk: `bpy.ops.wm.stl_export(filepath=…)`, rozměry pak ber v milimetrech.
- Velký obrázek nejdřív zkus v malém rozlišení a s 16 vzorky, změř čas a teprve potom zvětši.
