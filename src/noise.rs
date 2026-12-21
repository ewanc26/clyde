//! Deterministic value noise. A port of `generateNoisePixels` from
//! `@ewanc26/noise` 0.1.5 with its default HSL colour mode, so the same seed
//! gives the same pixels as the TypeScript bot that first uploaded an avatar.

/// djb2-style hash over UTF-16 code units, as the TypeScript version hashes.
pub fn hash32(s: &str) -> u32 {
    let mut h: u32 = 5381;
    for c in s.encode_utf16() {
        h = 33u32.wrapping_mul(h) ^ u32::from(c);
    }
    h
}

/// Seeded LCG returning floats in [0, 1).
pub struct Prng(u32);

impl Prng {
    pub fn new(seed: u32) -> Self {
        Prng(seed)
    }

    pub fn next_f64(&mut self) -> f64 {
        self.0 = 1_664_525u32
            .wrapping_mul(self.0)
            .wrapping_add(1_013_904_223);
        f64::from(self.0) / 4_294_967_296.0
    }
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> [u8; 3] {
    let a = s * l.min(1.0 - l);
    let f = |n: f64| {
        let k = (n + h * 12.0) % 12.0;
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    [
        (f(0.0) * 255.0).round() as u8,
        (f(8.0) * 255.0).round() as u8,
        (f(4.0) * 255.0).round() as u8,
    ]
}

fn smoothstep(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

struct ValueNoise {
    grid_size: usize,
    stride: usize,
    grid: Vec<f64>,
}

impl ValueNoise {
    fn new(grid_size: usize, rng: &mut Prng) -> Self {
        let stride = grid_size + 1;
        let grid = (0..stride * stride).map(|_| rng.next_f64()).collect();
        ValueNoise {
            grid_size,
            stride,
            grid,
        }
    }

    fn at(&self, gx: usize, gy: usize) -> f64 {
        self.grid[gy * self.stride + gx]
    }

    fn sample(&self, nx: f64, ny: f64) -> f64 {
        let fx = nx * self.grid_size as f64;
        let fy = ny * self.grid_size as f64;
        let gx = fx.floor();
        let gy = fy.floor();
        let tx = smoothstep(fx - gx);
        let ty = smoothstep(fy - gy);
        let (gx, gy) = (gx as usize, gy as usize);
        (1.0 - ty) * ((1.0 - tx) * self.at(gx, gy) + tx * self.at(gx + 1, gy))
            + ty * ((1.0 - tx) * self.at(gx, gy + 1) + tx * self.at(gx + 1, gy + 1))
    }
}

/// Renders `width` x `height` RGBA pixels, row-major, with the same defaults as
/// the TypeScript function: persistence 0.5, lacunarity 2, HSL colour mode with
/// hue range 60, saturation 45-70 and lightness 40-70.
pub fn generate_noise_pixels(
    width: usize,
    height: usize,
    seed: &str,
    grid_size: usize,
    octaves: usize,
) -> Vec<u8> {
    let persistence = 0.5_f64;
    let base_hue = f64::from(hash32(seed) % 360);
    let samplers: Vec<ValueNoise> = (0..octaves)
        .map(|i| {
            let mut rng = Prng::new(hash32(&format!("{seed}|oct{i}")));
            ValueNoise::new(grid_size * 2usize.pow(i as u32), &mut rng)
        })
        .collect();

    let mut pixels = vec![0u8; width * height * 4];
    for py in 0..height {
        for px in 0..width {
            let nx = px as f64 / width as f64;
            let ny = py as f64 / height as f64;
            let mut value = 0.0;
            let mut amplitude = 1.0;
            let mut max_amplitude = 0.0;
            for sampler in &samplers {
                value += sampler.sample(nx, ny) * amplitude;
                max_amplitude += amplitude;
                amplitude *= persistence;
            }
            value /= max_amplitude;

            let hue = (base_hue + value * 60.0) % 360.0;
            let sat = 45.0 + value * (70.0 - 45.0);
            let light = 40.0 + value * (70.0 - 40.0);
            let [r, g, b] = hsl_to_rgb(hue / 360.0, sat / 100.0, light / 100.0);

            let idx = (py * width + px) * 4;
            pixels[idx] = r;
            pixels[idx + 1] = g;
            pixels[idx + 2] = b;
            pixels[idx + 3] = 255;
        }
    }
    pixels
}
