"""Import a fabrication GLB into Blender and check the part (issue #424).

Run it with Blender's Python, either the ``bpy`` module from PyPI::

    python scripts/check-glb-blender.py part.glb --unit mm --thickness 3

or Blender itself::

    blender --background --python scripts/check-glb-blender.py -- part.glb --unit mm --thickness 3

The file must be the asymmetric test plate,
``tests/fixtures/fabrication/plate-asymmetric.svg``: 120 x 60 mm with its top
right corner cut 20 x 15 mm and a 10 mm hole. Blender's own glTF importer reads
it (glTF is Y up, Blender is Z up), and the script checks what Blender made of
it, apart from docsvg's code: one mesh object named ``part`` carrying the
node's ``extras`` as custom properties, the plate's corners and no mirrored
corner, the hole's centre and radius, the size, a closed mesh (every edge
between two faces), faces pointing out of the material, and the volume. Lengths
are compared in the part's unit, converted with the ``metresPerUnit`` that the
file declares. The exit status is 1 when any check fails.
"""

import argparse
import math
import sys

import bpy  # first: with the bpy module from PyPI, bmesh and mathutils come with it
import bmesh
from mathutils import Matrix, Vector

# The plate in the part frame, in millimetres: x to the right, y up, from the
# lower left corner of its bounding box.
PLATE = [(0.0, 0.0), (120.0, 0.0), (120.0, 45.0), (100.0, 60.0), (0.0, 60.0)]
NOT_CORNERS = [(120.0, 60.0), (0.0, 45.0), (20.0, 60.0)]
HOLE = (30.0, 22.0)
RADIUS = 5.0
MM_PER_UNIT = {"mm": 1.0, "cm": 10.0, "m": 1000.0, "in": 25.4}
EXTRAS = ("partId", "recipe", "creationOperation", "metresPerUnit", "frameUnit")


def arguments():
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else sys.argv[1:]
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("glb")
    parser.add_argument("--unit", choices=sorted(MM_PER_UNIT), default="mm")
    parser.add_argument("--thickness", type=float, required=True, help="in the part's unit")
    return parser.parse_args(argv)


def main():
    args = arguments()
    failures = []

    def check(ok, message):
        print(("ok   " if ok else "FAIL ") + message)
        if not ok:
            failures.append(message)

    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.gltf(filepath=args.glb)
    meshes = [o for o in bpy.context.scene.objects if o.type == "MESH"]
    check(len(meshes) == 1, f"{len(meshes)} mesh object(s), expected 1")
    if len(meshes) != 1:
        return 1
    part = meshes[0]
    check(part.name == "part", f"object name {part.name!r}")
    for key in EXTRAS:
        check(key in part.keys(), f"custom property {key} from the node's extras")
    if "metresPerUnit" not in part.keys():
        return 1
    metres = float(part["metresPerUnit"])
    check(part["frameUnit"] == args.unit, f"frameUnit {part['frameUnit']} is {args.unit}")

    k = 1.0 / MM_PER_UNIT[args.unit]
    t = args.thickness
    tol = 0.01 * k + 1e-6 * max(120.0 * k, t)
    mesh = bmesh.new()
    mesh.from_mesh(part.data)
    mesh.transform(part.matrix_world)
    mesh.transform(_scale(1.0 / metres))
    points = [v.co.copy() for v in mesh.verts]

    lo = Vector(min(p[i] for p in points) for i in range(3))
    hi = Vector(max(p[i] for p in points) for i in range(3))
    size = (120.0 * k, 60.0 * k, t)
    for i, axis in enumerate("xyz"):
        check(abs(lo[i]) <= tol and abs(hi[i] - size[i]) <= tol, f"{axis} from {lo[i]:.6g} to {hi[i]:.6g}, expected 0 to {size[i]:.6g}")

    def near(x, y, z):
        return any(math.hypot(p.x - x, p.y - y) <= tol and abs(p.z - z) <= tol for p in points)

    for z in (0.0, t):
        for x, y in PLATE:
            check(near(x * k, y * k, z), f"corner ({x:g}, {y:g}) mm at z = {z:g}")
        for x, y in NOT_CORNERS:
            check(not near(x * k, y * k, z), f"no corner at ({x:g}, {y:g}) mm (mirrored or rotated) at z = {z:g}")

    hole = [p for p in points if abs(math.hypot(p.x - HOLE[0] * k, p.y - HOLE[1] * k) - RADIUS * k) <= tol]
    check(len(hole) >= 32, f"{len(hole)} vertices on the hole")
    if hole:
        cx = sum(p.x for p in hole) / len(hole)
        cy = sum(p.y for p in hole) / len(hole)
        check(math.hypot(cx - HOLE[0] * k, cy - HOLE[1] * k) <= tol, f"hole centre ({cx / k:.4f}, {cy / k:.4f}) mm")

    loose = [e for e in mesh.edges if not e.is_manifold]
    check(not loose, f"{len(loose)} edge(s) not shared by exactly two faces")
    flipped = [e for e in mesh.edges if e.is_manifold and not e.is_contiguous]
    check(not flipped, f"{len(flipped)} edge(s) between faces wound opposite ways")

    top = bottom = 0.0
    for face in mesh.faces:
        n = face.normal
        z = face.calc_center_median().z
        if abs(z - t) <= tol and abs(n.z) > 0.99:
            if n.z <= 0:
                check(False, f"a top face points down at {face.calc_center_median()[:]}")
            top += face.calc_area()
        elif abs(z) <= tol and abs(n.z) > 0.99:
            if n.z >= 0:
                check(False, f"a bottom face points up at {face.calc_center_median()[:]}")
            bottom += face.calc_area()
    area = (7200.0 - 150.0 - math.pi * RADIUS * RADIUS) * k * k
    # The hole is a polygon inside the circle, so the plate's area is a little
    # more than with a true circle: allow the flattening of the recipe.
    slack = 2.0 * math.pi * RADIUS * 0.01 * k * k
    for name, value in (("top", top), ("bottom", bottom)):
        check(area - 1e-6 <= value <= area + slack, f"{name} area {value:.6g}, expected {area:.6g} (+{slack:.3g})")
    volume = mesh.calc_volume(signed=True)
    check(area * t - 1e-6 <= volume <= (area + slack) * t, f"signed volume {volume:.6g}, expected {area * t:.6g}: positive means the faces point outwards")
    mesh.free()

    print(f"Blender {bpy.app.version_string}: {args.glb}: {len(failures)} failure(s)")
    return 1 if failures else 0


def _scale(s):
    return Matrix.Diagonal((s, s, s, 1.0))


if __name__ == "__main__":
    sys.exit(main())
