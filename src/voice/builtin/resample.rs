use std::f64::consts::PI;

const BETA: f64 = 5.0;
const HALF_WIDTH: usize = 10;

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn bessel_i0(x: f64) -> f64 {
    let mut term = 1.0;
    let mut sum = 1.0;
    let mut k = 1.0;
    while term > sum * 1e-17 {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        k += 1.0;
    }
    sum
}

fn lowpass(up: usize, down: usize) -> (Vec<f32>, usize) {
    let max = up.max(down);
    let half = HALF_WIDTH * max;
    let cutoff = 1.0 / max as f64;
    let mut taps: Vec<f64> = (0..=2 * half)
        .map(|i| {
            let m = i as f64 - half as f64;
            let x = PI * cutoff * m;
            let sinc = if m == 0.0 { 1.0 } else { x.sin() / x };
            let r = m / half as f64;
            let window = bessel_i0(BETA * (1.0 - r * r).max(0.0).sqrt()) / bessel_i0(BETA);
            cutoff * sinc * window
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    for t in &mut taps {
        *t *= up as f64 / sum;
    }
    (taps.into_iter().map(|t| t as f32).collect(), half)
}

pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to {
        return input.to_vec();
    }
    let g = gcd(from as usize, to as usize);
    let (up, down) = (to as usize / g, from as usize / g);
    let (taps, half) = lowpass(up, down);
    let len = (input.len() * up).div_ceil(down);
    (0..len)
        .map(|k| {
            let center = k * down + half;
            let first = center.saturating_sub(taps.len() - 1).div_ceil(up);
            let last = (center / up + 1).min(input.len());
            (first..last)
                .map(|n| input[n] * taps[center - n * up])
                .sum()
        })
        .collect()
}
