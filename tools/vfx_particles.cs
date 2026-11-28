using System;
using System.Globalization;

namespace GawVfx
{
    // Baked world-space particle births. Use your renderer and supplied layer styles.
    public static class GawParticles
    {
        private static readonly string[] Rows = {
            /* PARTICLE_ROWS */
        };

        private static readonly double[][] Data = Array.ConvertAll(Rows, Parse);

        public static int Count { get { return Data.Length; } }

        public struct Sample
        {
            public int Layer;
            public double X, Y, Z, Size, Progress, Opacity;
        }

        private static double[] Parse(string row)
        {
            return Array.ConvertAll(row.Split(','), value => double.Parse(value, CultureInfo.InvariantCulture));
        }

        public static bool TrySample(int index, double seconds, out Sample sample)
        {
            sample = new Sample();
            if (index < 0 || index >= Count || double.IsNaN(seconds)) return false;
            double[] p = Data[index];
            if (seconds < p[1] || seconds >= p[1] + p[2]) return false;
            double age = seconds - p[1];
            double drag = p[4], power = age * drag;
            double travel, fall;
            if (power < 0.001)
            {
                travel = age * (1 - power / 2 + power * power / 6);
                fall = age * age * (0.5 - power / 6 + power * power / 24);
            }
            else
            {
                travel = (1 - Math.Exp(-power)) / drag;
                fall = (age - travel) / drag;
            }
            sample = new Sample {
                Layer = (int)p[0],
                X = p[5] + p[8] * travel + p[11] * fall,
                Y = p[6] + p[9] * travel + p[12] * fall,
                Z = p[7] + p[10] * travel + p[13] * fall,
                Size = p[3],
                Progress = age / p[2],
                Opacity = (1 - age / p[2]) * (1 - age / p[2])
            };
            return true;
        }
    }
}
