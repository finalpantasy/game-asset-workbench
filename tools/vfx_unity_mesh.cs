using System;
using System.Collections.Generic;
using UnityEngine;

namespace GawVfx
{
    // The host supplies one fresh mesh per requested layer and batch. It owns the
    // renderers, materials, cue timing, and the lifetime of those meshes.
    public sealed class GawUnityParticleMesh
    {
        private const int RibbonKeys = 13;
        private const int RingSegments = 48;
        public const int MaxVerticesPerBatch = 65535;
        private readonly GawParticles.Sample[] path = new GawParticles.Sample[RibbonKeys];
        private readonly List<Batch>[] layers;
        private readonly int[] current;
        private readonly Func<int, int, Mesh> createMesh;
        private readonly HashSet<Mesh> allocated = new HashSet<Mesh>();

        private sealed class Batch
        {
            internal readonly Mesh Mesh;
            internal readonly List<Vector3> Positions = new List<Vector3>();
            internal readonly List<Vector2> Uv = new List<Vector2>();
            internal readonly List<Color32> Colors = new List<Color32>();
            internal readonly List<int> Indices = new List<int>();

            internal Batch(Mesh mesh)
            {
                Mesh = mesh;
                Mesh.MarkDynamic();
            }

            internal void Clear()
            {
                Positions.Clear();
                Uv.Clear();
                Colors.Clear();
                Indices.Clear();
            }

            internal void Upload()
            {
                Mesh.Clear();
                if (Positions.Count == 0) return;
                Mesh.SetVertices(Positions);
                Mesh.SetUVs(0, Uv);
                Mesh.SetColors(Colors);
                Mesh.SetTriangles(Indices, 0);
            }
        }

        public GawUnityParticleMesh(Func<int, int, Mesh> createMesh)
        {
            if (createMesh == null) throw new ArgumentNullException("createMesh");
            this.createMesh = createMesh;
            layers = new List<Batch>[GawParticles.LayerCount];
            current = new int[layers.Length];
            for (int i = 0; i < layers.Length; i++) layers[i] = new List<Batch>();
        }

        private Batch BatchFor(int layer, int vertices)
        {
            var batches = layers[layer];
            int index = current[layer];
            if (index < batches.Count && batches[index].Positions.Count + vertices > MaxVerticesPerBatch)
                index = ++current[layer];
            if (index == batches.Count)
            {
                Mesh mesh = createMesh(layer, index);
                if (mesh == null || !allocated.Add(mesh))
                    throw new InvalidOperationException("Supply a separate mesh for every layer and batch.");
                batches.Add(new Batch(mesh));
            }
            return batches[index];
        }

        // Use an orthonormal camera basis in the same local space as the meshes.
        public void Sample(double seconds, float units, Vector3 cameraRight, Vector3 cameraUp, Vector3 cameraForward)
        {
            if (!(units > 0) || Single.IsInfinity(units)) throw new ArgumentOutOfRangeException("units");
            Array.Clear(current, 0, current.Length);
            foreach (var batches in layers)
                foreach (var batch in batches) batch.Clear();
            for (int particle = 0; particle < GawParticles.Count; particle++)
            {
                GawParticles.Sample head;
                if (!GawParticles.TrySample(particle, seconds, out head) || head.Opacity <= 0 || head.Size <= 0)
                    continue;
                GawParticles.LayerInfo layer = GawParticles.GetLayer(head.Layer);
                Vector3 center = Point(head, units);
                float size = (float)head.Size * units;
                Color32 color = Paint(layer, head);
                // Start a new batch before adding geometry that would exceed a 16-bit index buffer.
                int vertices = layer.Geometry == GawParticles.Shape.Ring ? 2 * (RingSegments + 1) :
                    layer.Geometry == GawParticles.Shape.Ribbon ? 2 * RibbonKeys : 4;
                Batch batch = BatchFor(head.Layer, vertices);
                if (layer.Geometry == GawParticles.Shape.Ring)
                {
                    for (int key = 0; key <= RingSegments; key++)
                    {
                        float u = (float)key / RingSegments;
                        double angle = 2 * Math.PI * u;
                        Vector3 direction = new Vector3((float)Math.Cos(angle), 0, (float)Math.Sin(angle));
                        float wave = 1f + (float)(Math.Sin(angle * 8 + head.Progress * 9) * (1 - head.Progress) * .021);
                        float width = size * .094f * (1 - (float)head.Progress * .55f);
                        Pair(batch, center + direction * (size * wave), direction * width, u, color, key > 0);
                    }
                }
                else if (layer.Geometry == GawParticles.Shape.Glow ||
                         !GawParticles.TrySampleTrail(particle, seconds, path,
                             layer.Geometry == GawParticles.Shape.Ribbon ? RibbonKeys : 2))
                {
                    Billboard(batch, center, cameraRight, cameraUp, size, color);
                }
                else
                {
                    int count = layer.Geometry == GawParticles.Shape.Ribbon ? RibbonKeys : 2;
                    if ((Point(path[0], units) - center).sqrMagnitude < 1e-10f &&
                        (Point(path[count / 2], units) - center).sqrMagnitude < 1e-10f)
                    {
                        Billboard(batch, center, cameraRight, cameraUp, size * .5f, color);
                        continue;
                    }
                    for (int key = 0; key < count; key++)
                    {
                        Vector3 before = Point(path[Math.Max(0, key - 1)], units);
                        Vector3 after = Point(path[Math.Min(count - 1, key + 1)], units);
                        Vector3 side = Vector3.Cross(cameraForward, after - before);
                        if (side.sqrMagnitude < 1e-10f) side = cameraUp;
                        float u = (float)key / (count - 1);
                        float width = count == 2 ? size * .5f : size * 2.2f * (.05f + .95f * (float)Math.Pow(u, .75));
                        Pair(batch, Point(path[key], units), side.normalized * width, u, color, key > 0);
                    }
                }
            }
            foreach (var batches in layers)
                foreach (var batch in batches) batch.Upload();
        }

        public void Clear()
        {
            foreach (var batches in layers)
                foreach (var batch in batches)
                {
                    batch.Clear();
                    batch.Mesh.Clear();
                }
        }

        private static void Billboard(Batch batch, Vector3 center, Vector3 right, Vector3 up, float size, Color32 color)
        {
            Pair(batch, center - right * size, up * size, 0, color, false);
            Pair(batch, center + right * size, up * size, 1, color, true);
        }

        private static void Pair(Batch batch, Vector3 center, Vector3 offset, float u, Color32 color, bool join)
        {
            int vertex = batch.Positions.Count;
            batch.Positions.Add(center - offset);
            batch.Positions.Add(center + offset);
            batch.Uv.Add(new Vector2(u, 0));
            batch.Uv.Add(new Vector2(u, 1));
            batch.Colors.Add(color);
            batch.Colors.Add(color);
            if (!join) return;
            var result = batch.Indices;
            result.Add(vertex - 2);
            result.Add(vertex - 1);
            result.Add(vertex);
            result.Add(vertex);
            result.Add(vertex - 1);
            result.Add(vertex + 1);
        }

        private static Vector3 Point(GawParticles.Sample p, float units)
        {
            return new Vector3((float)p.X * units, (float)p.Y * units, (float)p.Z * units);
        }

        private static Color32 Paint(GawParticles.LayerInfo layer, GawParticles.Sample p)
        {
            return new Color32(Channel(layer, p.Progress, 16), Channel(layer, p.Progress, 8),
                Channel(layer, p.Progress, 0), (byte)Math.Round(p.Opacity * 255));
        }

        private static byte Channel(GawParticles.LayerInfo layer, double progress, int shift)
        {
            int first = (layer.BirthRgb >> shift) & 255, last = (layer.FadeRgb >> shift) & 255;
            return (byte)Math.Round(first + (last - first) * progress);
        }
    }
}
