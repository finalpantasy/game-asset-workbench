//! Hydraulic droplet erosion followed by thermal (talus) erosion, and flow accumulation.
//!
//! Droplets follow the classic particle model (inertia, sediment capacity from slope, speed and
//! water, erode and deposit rates, evaporation, gravity, a radial erosion brush). Internally the
//! heights are divided by the cell size, so slopes are unit-free and the defaults work for any
//! cell size. One core, one seeded generator: the same input and seed give the same bytes.
//!
//! A mask (0 to 1) scales every change at a cell. Where the mask is 0 a height is never written,
//! so it stays bit-identical. Material a droplet could not drop on a masked cell stays in the
//! droplet; thermal transfers between two cells scale by the smaller of their mask values.
use super::field::{Field, Rng};

#[derive(Clone, Debug)]
pub struct Params {
    pub seed: u64,
    /// Droplets to run; 0 means one per cell.
    pub droplets: usize,
    pub max_life: usize,
    pub inertia: f64,
    pub capacity: f64,
    /// Smallest slope used for capacity, so flat ground still carries a little.
    pub min_slope: f64,
    pub erode: f64,
    pub deposit: f64,
    pub evaporate: f64,
    pub gravity: f64,
    /// Erosion brush radius in cells.
    pub radius: f64,
    pub init_water: f64,
    pub init_speed: f64,
    /// Thermal: slopes steeper than this (degrees) slump.
    pub talus_deg: f64,
    pub thermal_iters: usize,
    /// Thermal: share of the excess moved per iteration (0 to 1).
    pub thermal_rate: f64,
}

impl Default for Params {
    fn default() -> Params {
        Params {
            seed: 1,
            droplets: 0,
            max_life: 80,
            inertia: 0.05,
            capacity: 2.0,
            min_slope: 0.01,
            erode: 0.25,
            deposit: 0.25,
            evaporate: 0.01,
            gravity: 4.0,
            radius: 3.0,
            init_water: 1.0,
            init_speed: 1.0,
            talus_deg: 35.0,
            thermal_iters: 40,
            thermal_rate: 0.5,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub droplets_run: usize,
    pub droplets_started_in_sea: usize,
    pub droplet_steps: u64,
    pub stopped_at_sea: usize,
    pub left_grid: usize,
    /// Cubic meters.
    pub hydraulic_eroded_m3: f64,
    pub hydraulic_deposited_m3: f64,
    pub lost_to_sea_m3: f64,
    pub lost_off_grid_m3: f64,
    pub thermal_moved_m3: f64,
}

pub struct Output {
    pub field: Field,
    pub stats: Stats,
}

struct Work<'a> {
    nx: usize,
    z: Vec<f32>,
    d: Vec<f32>,
    mask: Option<&'a [f32]>,
}

impl Work<'_> {
    #[inline]
    fn m(&self, k: usize) -> f32 {
        match self.mask {
            Some(m) => m[k].clamp(0.0, 1.0),
            None => 1.0,
        }
    }
    /// Adds `x` at cell k scaled by its mask; returns what was added.
    #[inline]
    fn add(&mut self, k: usize, x: f32) -> f32 {
        let m = self.m(k);
        if m <= 0.0 || x == 0.0 {
            return 0.0;
        }
        let a = x * m;
        self.z[k] += a;
        self.d[k] += a;
        a
    }
    /// Height and gradient at a fractional position (inside [0, n-1)).
    #[inline]
    fn hg(&self, px: f64, pz: f64) -> (f64, f64, f64) {
        let (ci, cj) = (px as usize, pz as usize);
        let (u, v) = (px - ci as f64, pz - cj as f64);
        let k = cj * self.nx + ci;
        let nw = self.z[k] as f64;
        let ne = self.z[k + 1] as f64;
        let sw = self.z[k + self.nx] as f64;
        let se = self.z[k + self.nx + 1] as f64;
        let gx = (ne - nw) * (1.0 - v) + (se - sw) * v;
        let gz = (sw - nw) * (1.0 - u) + (se - ne) * u;
        let h = nw * (1.0 - u) * (1.0 - v) + ne * u * (1.0 - v) + sw * (1.0 - u) * v + se * u * v;
        (h, gx, gz)
    }
}

/// Erodes `input` (heights in meters). `mask`, if given, has one value per cell.
pub fn erode(input: &Field, mask: Option<&[f32]>, p: &Params) -> Result<Output, String> {
    let (nx, nz) = (input.nx, input.nz);
    if let Some(m) = mask {
        if m.len() != nx * nz {
            return Err(format!("mask has {} values, the field has {}", m.len(), nx * nz));
        }
    }
    if !(0.0..=1.0).contains(&p.inertia) || !(0.0..1.0).contains(&p.evaporate) || p.radius < 1.0 {
        return Err("need inertia in 0..1, evaporate in 0..1 and radius >= 1".into());
    }
    let cell = input.cell;
    let inv = 1.0 / cell as f32;
    let mut w = Work { nx, z: input.h.iter().map(|&v| v * inv).collect(), d: vec![0.0; nx * nz], mask };
    let sea = input.sea_level.map(|s| s / cell);
    let mut st = Stats::default();
    let vol = (cell * cell * cell) as f64; // one normalized unit on one cell, in m3

    // Brush: offsets within the radius, weight falling linearly to the rim.
    let r = p.radius;
    let ri = r.ceil() as i64;
    let mut brush: Vec<(i64, i64, f32)> = Vec::new();
    for dj in -ri..=ri {
        for di in -ri..=ri {
            let dist = ((di * di + dj * dj) as f64).sqrt();
            if dist < r {
                brush.push((di, dj, (r - dist) as f32));
            }
        }
    }
    let brush_sum: f32 = brush.iter().map(|b| b.2).sum();

    let n = if p.droplets == 0 { nx * nz } else { p.droplets };
    let mut rng = Rng::new(p.seed);
    let (xmax, zmax) = ((nx - 1) as f64, (nz - 1) as f64);
    let inside = |x: f64, z: f64| x >= 0.0 && z >= 0.0 && x < xmax && z < zmax;
    let mut scratch: Vec<(usize, f32)> = Vec::with_capacity(brush.len());
    for _ in 0..n {
        let mut px = rng.f64() * xmax;
        let mut pz = rng.f64() * zmax;
        let (h0, _, _) = w.hg(px, pz);
        if sea.is_some_and(|s| h0 <= s) {
            st.droplets_started_in_sea += 1;
            continue;
        }
        st.droplets_run += 1;
        let (mut dx, mut dz) = (0.0f64, 0.0f64);
        let mut speed = p.init_speed;
        let mut water = p.init_water;
        let mut sed = 0.0f64;
        for _life in 0..p.max_life {
            st.droplet_steps += 1;
            let (ci, cj) = (px as usize, pz as usize);
            let (u, v) = (px - ci as f64, pz - cj as f64);
            let (h, gx, gz) = w.hg(px, pz);
            dx = dx * p.inertia - gx * (1.0 - p.inertia);
            dz = dz * p.inertia - gz * (1.0 - p.inertia);
            let len = dx.hypot(dz);
            if len < 1e-12 {
                break;
            }
            dx /= len;
            dz /= len;
            px += dx;
            pz += dz;
            if !inside(px, pz) {
                st.left_grid += 1;
                st.lost_off_grid_m3 += sed * vol;
                break;
            }
            let (nh, _, _) = w.hg(px, pz);
            let dh = nh - h;
            if let Some(s) = sea {
                if nh <= s {
                    // Reached the sea: drop the load around the new position, never above sea level.
                    st.stopped_at_sea += 1;
                    let (ni, nj) = (px.round() as i64, pz.round() as i64);
                    let mut dropped = 0.0f64;
                    for &(di, dj, bw) in &brush {
                        let (i, j) = (ni + di, nj + dj);
                        if i < 0 || j < 0 || i >= nx as i64 || j >= nz as i64 {
                            continue;
                        }
                        let k = j as usize * nx + i as usize;
                        let room = (s as f32 - w.z[k]).max(0.0);
                        let want = (sed as f32 * bw / brush_sum).min(room);
                        dropped += w.add(k, want) as f64;
                    }
                    st.hydraulic_deposited_m3 += dropped * vol;
                    st.lost_to_sea_m3 += (sed - dropped).max(0.0) * vol;
                    break;
                }
            }
            let cap = (-dh).max(p.min_slope) * speed * water * p.capacity;
            if sed > cap || dh > 0.0 {
                let amt = if dh > 0.0 { dh.min(sed) } else { (sed - cap) * p.deposit };
                let k = cj * nx + ci;
                let a = amt as f32;
                let mut done = 0.0f32;
                done += w.add(k, a * ((1.0 - u) * (1.0 - v)) as f32);
                done += w.add(k + 1, a * (u * (1.0 - v)) as f32);
                done += w.add(k + nx, a * ((1.0 - u) * v) as f32);
                done += w.add(k + nx + 1, a * (u * v) as f32);
                sed -= done as f64;
                st.hydraulic_deposited_m3 += done as f64 * vol;
            } else {
                let amt = ((cap - sed) * p.erode).min(-dh) as f32;
                scratch.clear();
                let mut wsum = 0.0f32;
                for &(di, dj, bw) in &brush {
                    let (i, j) = (ci as i64 + di, cj as i64 + dj);
                    if i < 0 || j < 0 || i >= nx as i64 || j >= nz as i64 {
                        continue;
                    }
                    let k = j as usize * nx + i as usize;
                    scratch.push((k, bw));
                    wsum += bw;
                }
                let mut taken = 0.0f32;
                for &(k, bw) in &scratch {
                    taken -= w.add(k, -amt * bw / wsum);
                }
                sed += taken as f64;
                st.hydraulic_eroded_m3 += taken as f64 * vol;
            }
            speed = (speed * speed - dh * p.gravity).max(0.0).sqrt();
            water *= 1.0 - p.evaporate;
        }
    }

    // Thermal: move part of the excess over the talus slope to lower neighbours.
    let tan = p.talus_deg.to_radians().tan() as f32;
    let nb: [(i64, i64, f32); 8] = [(-1, 0, 1.0), (1, 0, 1.0), (0, -1, 1.0), (0, 1, 1.0), (-1, -1, std::f32::consts::SQRT_2), (1, -1, std::f32::consts::SQRT_2), (-1, 1, std::f32::consts::SQRT_2), (1, 1, std::f32::consts::SQRT_2)];
    let mut delta = vec![0f32; nx * nz];
    let rate = p.thermal_rate.clamp(0.0, 1.0) as f32;
    for _ in 0..p.thermal_iters {
        delta.iter_mut().for_each(|x| *x = 0.0);
        let mut moved_iter = 0.0f64;
        for j in 0..nz {
            for i in 0..nx {
                let k = j * nx + i;
                let mk = w.m(k);
                if mk <= 0.0 {
                    continue;
                }
                let hk = w.z[k];
                let mut ex = [0f32; 8];
                let mut tot = 0.0f32;
                let mut big = 0.0f32;
                for (t, &(di, dj, dist)) in nb.iter().enumerate() {
                    let (ii, jj) = (i as i64 + di, j as i64 + dj);
                    if ii < 0 || jj < 0 || ii >= nx as i64 || jj >= nz as i64 {
                        continue;
                    }
                    let e = hk - w.z[jj as usize * nx + ii as usize] - tan * dist;
                    if e > 0.0 {
                        ex[t] = e;
                        tot += e;
                        big = big.max(e);
                    }
                }
                if tot <= 0.0 {
                    continue;
                }
                let amount = rate * big * 0.5;
                for (t, &(di, dj, _)) in nb.iter().enumerate() {
                    if ex[t] <= 0.0 {
                        continue;
                    }
                    let kk = (j as i64 + dj) as usize * nx + (i as i64 + di) as usize;
                    let m = mk.min(w.m(kk));
                    if m <= 0.0 {
                        continue;
                    }
                    let x = amount * ex[t] / tot * m;
                    delta[k] -= x;
                    delta[kk] += x;
                    moved_iter += x as f64;
                }
            }
        }
        if moved_iter == 0.0 {
            break;
        }
        st.thermal_moved_m3 += moved_iter * vol;
        for k in 0..nx * nz {
            if delta[k] != 0.0 {
                w.z[k] += delta[k];
                w.d[k] += delta[k];
            }
        }
    }

    let mut out = input.clone_header();
    out.h = input.h.iter().zip(&w.d).map(|(&h0, &d)| if d == 0.0 { h0 } else { h0 + d * cell as f32 }).collect();
    Ok(Output { field: out, stats: st })
}

/// Multiple-flow-direction accumulation: every cell starts with 1 and passes its total to its
/// lower neighbours in proportion to slope^1.1. Cells at or below sea level keep what they get.
/// Values are upslope cells (multiply by cell^2 for area).
pub fn flow_accumulation(f: &Field) -> Vec<f32> {
    let (nx, nz) = (f.nx, f.nz);
    let mut order: Vec<usize> = (0..nx * nz).collect();
    order.sort_by(|&a, &b| f.h[b].total_cmp(&f.h[a]).then(a.cmp(&b)));
    let mut acc = vec![1f32; nx * nz];
    let sea = f.sea_level.map(|s| s as f32);
    let nb: [(i64, i64, f32); 8] = [(-1, 0, 1.0), (1, 0, 1.0), (0, -1, 1.0), (0, 1, 1.0), (-1, -1, std::f32::consts::SQRT_2), (1, -1, std::f32::consts::SQRT_2), (-1, 1, std::f32::consts::SQRT_2), (1, 1, std::f32::consts::SQRT_2)];
    for &k in &order {
        let hk = f.h[k];
        if sea.is_some_and(|s| hk <= s) {
            continue;
        }
        let (i, j) = ((k % nx) as i64, (k / nx) as i64);
        let mut wts = [0f32; 8];
        let mut tot = 0.0f32;
        for (t, &(di, dj, dist)) in nb.iter().enumerate() {
            let (ii, jj) = (i + di, j + dj);
            if ii < 0 || jj < 0 || ii >= nx as i64 || jj >= nz as i64 {
                continue;
            }
            let drop = hk - f.h[jj as usize * nx + ii as usize];
            if drop > 0.0 {
                let s = (drop / dist).powf(1.1);
                wts[t] = s;
                tot += s;
            }
        }
        if tot <= 0.0 {
            continue;
        }
        let a = acc[k];
        for (t, &(di, dj, _)) in nb.iter().enumerate() {
            if wts[t] > 0.0 {
                acc[(j + dj) as usize * nx + (i + di) as usize] += a * wts[t] / tot;
            }
        }
    }
    acc
}
