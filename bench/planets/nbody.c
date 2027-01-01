// Float speed: the n-body simulation, 20 million steps (same as nbody.bx).
#include <math.h>
#include <stdio.h>
#include <stdint.h>
#define N 5
static double energy(const double *m, const double *s) {
    double e = 0.0;
    for (int i = 0; i < N; i++) {
        int b = 6 * i;
        e = e + 0.5 * m[i] * (s[b+3]*s[b+3] + s[b+4]*s[b+4] + s[b+5]*s[b+5]);
        for (int j = i + 1; j < N; j++) {
            int c = 6 * j;
            double dx = s[b] - s[c], dy = s[b+1] - s[c+1], dz = s[b+2] - s[c+2];
            e = e - m[i] * m[j] / sqrt(dx*dx + dy*dy + dz*dz);
        }
    }
    return e;
}
static void advance(long steps, double dt, const double *m, double *s) {
    for (long t = 0; t < steps; t++) {
        for (int i = 0; i < N; i++) {
            int b = 6 * i;
            for (int j = i + 1; j < N; j++) {
                int c = 6 * j;
                double dx = s[b] - s[c], dy = s[b+1] - s[c+1], dz = s[b+2] - s[c+2];
                double d2 = dx*dx + dy*dy + dz*dz;
                double mag = dt / (d2 * sqrt(d2));
                s[b+3] = s[b+3] - dx * m[j] * mag;
                s[b+4] = s[b+4] - dy * m[j] * mag;
                s[b+5] = s[b+5] - dz * m[j] * mag;
                s[c+3] = s[c+3] + dx * m[i] * mag;
                s[c+4] = s[c+4] + dy * m[i] * mag;
                s[c+5] = s[c+5] + dz * m[i] * mag;
            }
        }
        for (int i = 0; i < N; i++) {
            int b = 6 * i;
            s[b] = s[b] + dt * s[b+3];
            s[b+1] = s[b+1] + dt * s[b+4];
            s[b+2] = s[b+2] + dt * s[b+5];
        }
    }
}
static long long show(double x) { return llround(x * 1e9); }
int main(void) {
    double pi = 3.141592653589793, days = 365.24, solar = 4.0 * pi * pi;
    double m[N] = {solar, 9.547919384243266e-4 * solar, 2.858859806661308e-4 * solar, 4.366244043351563e-5 * solar, 5.151389020466114e-5 * solar};
    double s[6 * N] = {
        0, 0, 0, 0, 0, 0,
        4.84143144246472090e+00, -1.16032004402742839e+00, -1.03622044471123109e-01,
        1.66007664274403694e-03 * days, 7.69901118419740425e-03 * days, -6.90460016972063023e-05 * days,
        8.34336671824457987e+00, 4.12479856412430479e+00, -4.03523417114321381e-01,
        -2.76742510726862411e-03 * days, 4.99852801234917238e-03 * days, 2.30417297573763929e-05 * days,
        1.28943695621391310e+01, -1.51111514016986312e+01, -2.23307578892655734e-01,
        2.96460137564761618e-03 * days, 2.37847173959480950e-03 * days, -2.96589568540237556e-05 * days,
        1.53796971148509165e+01, -2.59193146099879641e+01, 1.79258772950371181e-01,
        2.68067772490389322e-03 * days, 1.62824170038242295e-03 * days, -9.51592254519715870e-05 * days,
    };
    printf("%lld\n", show(energy(m, s)));
    advance(20000000, 0.01, m, s);
    printf("%lld\n", show(energy(m, s)));
    return 0;
}
