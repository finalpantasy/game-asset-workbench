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
            sample = new Sample {
                Layer = (int)p[0],
                X = p[origin] + p[velocity] * travel + p[11] * fall,
                Y = p[origin + 1] + p[velocity + 1] * travel + gravityY * fall,
                Z = p[origin + 2] + p[velocity + 2] * travel + p[13] * fall,
                Size = p[3],
                Progress = age / p[2],
                Opacity = (1 - age / p[2]) * (1 - age / p[2])
            };
            return true;
        }
    }
}
