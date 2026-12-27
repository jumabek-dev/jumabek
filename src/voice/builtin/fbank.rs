use std::f32::consts::PI;

pub const RATE: u32 = 16000;
pub const BINS: usize = 80;
const FRAME: usize = 400;
const SHIFT: usize = 160;
const FFT: usize = 512;
const PREEMPHASIS: f32 = 0.97;
const LOW_HZ: f32 = 20.0;

struct Filter {
    first: usize,
    weights: Vec<f32>,
}

fn mel(hz: f32) -> f32 {
    1127.0 * (1.0 + hz / 700.0).ln()
}

fn filters() -> Vec<Filter> {
    let low = mel(LOW_HZ);
    let delta = (mel(RATE as f32 / 2.0) - low) / (BINS + 1) as f32;
    let width = RATE as f32 / FFT as f32;
    (0..BINS)
        .map(|bin| {
            let left = low + bin as f32 * delta;
            let center = left + delta;
            let right = center + delta;
            let mut first = 0;
            let mut weights = Vec::new();
            for i in 0..FFT / 2 {
                let m = mel(width * i as f32);
                let w = ((m - left) / (center - left)).min((right - m) / (right - center));
                if w > 0.0 {
                    if weights.is_empty() {
                        first = i;
                    }
                    weights.push(w);
                }
            }
            Filter { first, weights }
        })
        .collect()
}

fn fft(re: &mut [f32; FFT], im: &mut [f32; FFT], twiddles: &[(f32, f32)]) {
    let shift = usize::BITS - FFT.trailing_zeros();
    for i in 0..FFT {
        let j = i.reverse_bits() >> shift;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= FFT {
        let step = FFT / len;
        for start in (0..FFT).step_by(len) {
            for k in 0..len / 2 {
                let (c, s) = twiddles[k * step];
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * c - im[b] * s;
                let ti = re[b] * s + im[b] * c;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len *= 2;
    }
}

pub fn features(wave: &[f32]) -> Vec<f32> {
    if wave.len() < FRAME {
        return Vec::new();
    }
    let frames = 1 + (wave.len() - FRAME) / SHIFT;
    let window: Vec<f32> = (0..FRAME)
        .map(|i| 0.54 - 0.46 * (2.0 * PI * i as f32 / (FRAME - 1) as f32).cos())
        .collect();
    let twiddles: Vec<(f32, f32)> = (0..FFT / 2)
        .map(|k| {
            let a = -2.0 * std::f64::consts::PI * k as f64 / FFT as f64;
            (a.cos() as f32, a.sin() as f32)
        })
        .collect();
    let filters = filters();
    let mut out = Vec::with_capacity(frames * BINS);
    for f in 0..frames {
        let mut re = [0.0f32; FFT];
        let mut im = [0.0f32; FFT];
        let frame = &mut re[..FRAME];
        frame.copy_from_slice(&wave[f * SHIFT..f * SHIFT + FRAME]);
        let mean = frame.iter().sum::<f32>() / FRAME as f32;
        for x in frame.iter_mut() {
            *x -= mean;
        }
        for i in (1..FRAME).rev() {
            frame[i] -= PREEMPHASIS * frame[i - 1];
        }
        frame[0] -= PREEMPHASIS * frame[0];
        for (x, w) in frame.iter_mut().zip(&window) {
            *x *= w;
        }
        fft(&mut re, &mut im, &twiddles);
        for filter in &filters {
            let energy: f32 = filter
                .weights
                .iter()
                .enumerate()
                .map(|(i, w)| {
                    let k = filter.first + i;
                    w * (re[k] * re[k] + im[k] * im[k])
                })
                .sum();
            out.push(energy.max(f32::EPSILON).ln());
        }
    }
    for bin in 0..BINS {
        let sum: f64 = out[bin..].iter().step_by(BINS).map(|&x| f64::from(x)).sum();
        let mean = (sum / frames as f64) as f32;
        for x in out[bin..].iter_mut().step_by(BINS) {
            *x -= mean;
        }
    }
    out
}
