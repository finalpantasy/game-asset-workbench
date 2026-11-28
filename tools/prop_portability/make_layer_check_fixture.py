"""Build an original triangle fixture for Blender layer review."""
import sys
from pathlib import Path

import bpy


def make():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    armature = bpy.data.armatures.new("Fixture skeleton")
    rig = bpy.data.objects.new("Fixture rig", armature)
    scene.collection.objects.link(rig)
    bpy.context.view_layer.objects.active = rig
    rig.select_set(True)
    bpy.ops.object.mode_set(mode="EDIT")
    joint = armature.edit_bones.new("Joint")
    joint.head = (0, 0, 0)
    joint.tail = (0, 1, 0)
    bpy.ops.object.mode_set(mode="OBJECT")

    def triangle(role, points, skinned=False):
        collection = bpy.data.collections.new(role)
        scene.collection.children.link(collection)
        mesh = bpy.data.meshes.new(role)
        mesh.from_pydata(points, [], [(0, 1, 2)])
        obj = bpy.data.objects.new(role, mesh)
        collection.objects.link(obj)
        if skinned:
            obj.vertex_groups.new(name="Joint").add([0, 1, 2], 1, "REPLACE")
            obj.modifiers.new("Fixture deformation", "ARMATURE").object = rig

    triangle("Body", [(-2, -2, 0), (2, -2, 0), (0, 2, 0)])
    triangle("Face", [(-0.5, -1, -1), (-0.5, 1, -1), (-0.5, 0, 1)])
    triangle("Hair", [(0.5, -1, 1), (0.5, 1, 1), (0.5, 0, 3)], skinned=True)
    triangle("Armor", [(0, -1, 0), (0, 1, 0), (0, 0, 1)])
    bone = rig.pose.bones["Joint"]
    for frame, height in [(1, 0), (5, -2), (9, 0)]:
        bone.location.z = height
        bone.keyframe_insert(data_path="location", frame=frame)
    rig.animation_data.action.name = "Fixture bend"
    scene.frame_set(5)
    bpy.ops.wm.save_as_mainfile(filepath=str(Path(sys.argv[-1]).resolve()))


if __name__ == "__main__":
    make()
