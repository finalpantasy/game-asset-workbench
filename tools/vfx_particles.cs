using System;
using System.Globalization;

namespace GawVfx
{
    // Baked particle births, layer styles, and trail poses in effect space.
    public static class GawParticles
    {
        private static readonly string[] Rows = {
            /* PARTICLE_ROWS */
        };

        private static readonly double[][] Data = Array.ConvertAll(Rows, Parse);

        private static readonly double[][] Vortex = Array.ConvertAll(new string[] {
            /* VORTEX_ROWS */
        }, Parse);
        private static readonly double[][] SizeCurves = Array.ConvertAll(new string[] {
            /* SIZE_ROWS */
        }, Parse);
        private static readonly double[][] OpacityCurves = Array.ConvertAll(new string[] {
            /* OPACITY_ROWS */
        }, Parse);

        public enum Shape { Spark, Glow, Ribbon, Ring }

        public struct LayerInfo
        {
            public readonly string Name;
            public readonly Shape Geometry;
            public readonly bool Additive;
            public readonly int BirthRgb, FadeRgb;
            public readonly double Trail;

            internal LayerInfo(string name, Shape geometry, bool additive, int birthRgb, int fadeRgb, double trail)
            {
                Name = name;
                Geometry = geometry;
                Additive = additive;
                BirthRgb = birthRgb;
                FadeRgb = fadeRgb;
                Trail = trail;
            }
        }

        private static readonly LayerInfo[] Layers = {
            /* LAYER_INFO_ROWS */
        };

        public static int Count { get { return Data.Length; } }
        public static int LayerCount { get { return Layers.Length; } }

        public static LayerInfo GetLayer(int index)
        {
            return Layers[index];
        }

        public struct Sample
        {
            public int Layer;
            public double X, Y, Z, Size, Progress, Opacity;
        }

        // Fill a caller-owned buffer from oldest point to newest. No per-call allocation.
        public static bool TrySampleTrail(int index, double seconds, Sample[] points, int count)
        {
            if (points == null || count < 2 || count > points.Length) return false;
            Sample head;
            if (!TrySample(index, seconds, out head)) return false;
            double start = Math.Max(Data[index][1], seconds - Layers[head.Layer].Trail);
            double step = (seconds - start) / (count - 1);
            for (int i = 0; i < count - 1; i++)
                TrySample(index, start + step * i, out points[i]);
            points[count - 1] = head;
            return true;
        }

        private static double[] Parse(string row)
        {
            if (row.Length == 0) return new double[0];
            return Array.ConvertAll(row.Split(','), value => double.Parse(value, CultureInfo.InvariantCulture));
        }

        private static double SampleCurve(double[] curve, double age, double fallback)
        {
            if (curve.Length == 0) return fallback;
            for (int i = 2; i < curve.Length; i += 2)
            {
                if (age <= curve[i])
                    return curve[i - 1] + (curve[i + 1] - curve[i - 1]) * (age - curve[i - 2]) /
                        (curve[i] - curve[i - 2]);
            }
            return curve[curve.Length - 1];
        }

        private static double VortexTravel(double age, double decay)
        {
            double x = age * decay;
            if (x < 0.00001) return age * (1 - x / 2 + x * x / 6);
            return (1 - Math.Exp(-x)) / decay;
        }

        public static bool TrySample(int index, double seconds, out Sample sample)
        {
            sample = new Sample();
            if (index < 0 || index >= Count || double.IsNaN(seconds)) return false;
            double[] p = Data[index];
            if (seconds < p[1] || seconds >= p[1] + p[2]) return false;
            double age = seconds - p[1];
            double localAge = age, gravityY = p[12];
            int origin = 5, velocity = 8;
            for (int i = p.Length - 8; i >= 14; i -= 8)
            {
                if (age < p[i]) continue;
                localAge -= p[i];
                origin = i + 1;
                velocity = i + 4;
                gravityY = p[i + 7];
                break;
            }
            double drag = p[4], power = localAge * drag;
            double travel, fall;
            if (power < 0.001)
            {
                travel = localAge * (1 - power / 2 + power * power / 6);
                fall = localAge * localAge * (0.5 - power / 6 + power * power / 24);
            }
            else
            {
                travel = (1 - Math.Exp(-power)) / drag;
                fall = (localAge - travel) / drag;
            }
            int layer = (int)p[0];
            double progress = age / p[2];
            double x = p[origin] + p[velocity] * travel + p[11] * fall;
            double z = p[origin + 2] + p[velocity + 2] * travel + p[13] * fall;
            double[] vortex = Vortex[layer];
            if (vortex.Length > 0 && vortex[2] != 0)
            {
                double radians = 2 * Math.PI * vortex[2] * VortexTravel(age, vortex[3]);
                double sine = Math.Sin(radians), cosine = Math.Cos(radians);
                double dx = x - vortex[0], dz = z - vortex[1];
                x = vortex[0] + dx * cosine - dz * sine;
                z = vortex[1] + dx * sine + dz * cosine;
            }
            sample = new Sample {
                Layer = layer,
                X = x,
                Y = p[origin + 1] + p[velocity + 1] * travel + gravityY * fall,
                Z = z,
                Size = p[3] * SampleCurve(SizeCurves[layer], progress, 1),
                Progress = progress,
                Opacity = SampleCurve(OpacityCurves[layer], progress, (1 - progress) * (1 - progress))
            };
            return true;
        }
    }
}
