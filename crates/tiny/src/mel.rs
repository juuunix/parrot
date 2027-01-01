//! Turns sound into spectra on the mel scale. Each spectrum is one matrix product, with the window and every other linear step folded into the matrix.
use crate::math::{each, ln, Linear};
use std::f64::consts::TAU;

pub const BINS: usize = 80;
const WINDOW: usize = 400;
const STEP: usize = 160;
/// Frequencies kept from the 512-point spectrum
const TONES: usize = 256;

pub struct Mel {
    /// Window samples to the real parts of every frequency, then the imaginary parts
    turn: Linear,
    filters: Linear,
    tones: usize,
}

/// The matrix that takes `WINDOW` samples to `tones` frequencies of a `size`-point spectrum, where `weight(n, tone angle)` gives the (cos, sin) weight of sample n
fn spectrum(tones: usize, size: usize, weight: impl Fn(usize, f64) -> (f64, f64)) -> Vec<f32> {
    let mut w = vec![0.0; 2 * tones * WINDOW];
    let (re, im) = w.split_at_mut(tones * WINDOW);
    for k in 0..tones {
        for n in 0..WINDOW {
            let (c, s) = weight(n, TAU * k as f64 / size as f64);
            (re[k * WINDOW + n], im[k * WINDOW + n]) = (c as f32, s as f32);
        }
    }
    w
}

impl Mel {
    /// The features of Kaldi, which the speech models were trained on
    pub fn kaldi() -> Mel {
        let window: Vec<f64> = (0..WINDOW).map(|i| (0.5 - 0.5 * (TAU * i as f64 / (WINDOW - 1) as f64).cos()).powf(0.85)).collect();
        // Each sample loses 0.97 of the one before it (the first one, of itself)
        let wave = |n: usize, angle: f64| { let (s, c) = (angle * n as f64).sin_cos(); (window[n] * c, window[n] * s) };
        let mut turn = spectrum(TONES, 512, |n, angle| {
            let (mut c, mut s) = wave(n, angle);
            if n + 1 < WINDOW { let next = wave(n + 1, angle); c -= 0.97 * next.0; s -= 0.97 * next.1; }
            if n == 0 { let own = wave(0, angle); c -= 0.97 * own.0; s -= 0.97 * own.1; }
            (c, s)
        });
        // The mean of the samples is taken away first
        for row in turn.chunks_exact_mut(WINDOW) {
            let mean = (row.iter().map(|&v| f64::from(v)).sum::<f64>() / WINDOW as f64) as f32;
            each(row, |v| v - mean);
        }
        let mel = |f: f64| 1127.0 * (1.0 + f / 700.0).ln();
        let (low, high) = (mel(20.0), mel(7600.0));
        let step = (high - low) / (BINS + 1) as f64;
        let mut w = vec![0.0; BINS * TONES];
        for (b, row) in w.chunks_exact_mut(TONES).enumerate() {
            let left = low + b as f64 * step;
            for (i, v) in row.iter_mut().enumerate() {
                let up = (mel(i as f64 * 16000.0 / 512.0) - left) / step;
                *v = up.min(2.0 - up).max(0.0) as f32;
            }
        }
        let layer = |w, outputs, inputs| Linear::new(w, Vec::new(), outputs, inputs).expect("sizes that match");
        Mel { turn: layer(turn, 2 * TONES, WINDOW), filters: layer(w, BINS, TONES), tones: TONES }
    }

    /// The features of Whisper, with the filters kept in the language model's file
    pub fn whisper(filters: Linear) -> Mel {
        let tones = filters.inputs;
        let turn = spectrum(tones, WINDOW, |n, angle| {
            let window = 0.5 - 0.5 * (TAU * n as f64 / WINDOW as f64).cos();
            let (s, c) = (angle * n as f64).sin_cos();
            (window * c, window * s)
        });
        Mel { turn: Linear::new(turn, Vec::new(), 2 * tones, WINDOW).expect("sizes that match"), filters, tones }
    }

    /// Energy per frame and band. Frame i starts at sample 160 i - `before`; `at` maps samples outside the sound back into it.
    fn energy(&self, sound: &[f32], frames: usize, before: isize, at: impl Fn(isize) -> usize) -> Vec<f32> {
        const BLOCK: usize = 128;
        let mut out = vec![0.0; frames * self.filters.outputs];
        let mut windows = vec![0.0; BLOCK * WINDOW];
        let mut waves = vec![0.0; BLOCK * 2 * self.tones];
        let mut power = vec![0.0; BLOCK * self.tones];
        for (b, out) in out.chunks_mut(BLOCK * self.filters.outputs).enumerate() {
            let rows = out.len() / self.filters.outputs;
            for (i, w) in windows.chunks_exact_mut(WINDOW).take(rows).enumerate() {
                let start = ((b * BLOCK + i) * STEP) as isize - before;
                if start >= 0 && start as usize + WINDOW <= sound.len() { w.copy_from_slice(&sound[start as usize..start as usize + WINDOW]); }
                else { for (j, v) in w.iter_mut().enumerate() { *v = sound[at(start + j as isize)]; } }
            }
            self.turn.apply_to(&windows[..rows * WINDOW], &mut waves[..rows * 2 * self.tones]);
            for (p, w) in power.chunks_exact_mut(self.tones).zip(waves.chunks_exact(2 * self.tones)).take(rows) {
                let (re, im) = w.split_at(self.tones);
                for ((p, r), i) in p.iter_mut().zip(re).zip(im) { *p = r * r + i * i; }
            }
            self.filters.apply_to(&power[..rows * self.tones], out);
        }
        out
    }

    /// Kaldi features, one row per 10 ms
    pub fn kaldi_rows(&self, sound: &[f32]) -> Vec<f32> {
        let frames = (sound.len() + STEP / 2) / STEP;
        let n = sound.len() as isize;
        let mut out = self.energy(sound, frames, (WINDOW / 2 - STEP / 2) as isize, |mut s| {
            while s < 0 || s >= n { s = if s < 0 { -s - 1 } else { 2 * n - 1 - s }; }
            s as usize
        });
        each(&mut out, |v| ln(v.max(f32::EPSILON)));
        out
    }

    /// Whisper features, one row per 10 ms
    pub fn whisper_rows(&self, sound: &[f32]) -> Vec<f32> {
        let last = sound.len() as isize - 1;
        let mut out = self.energy(sound, sound.len() / STEP, (WINDOW / 2) as isize, |s| {
            let s = s.abs();
            (if s > last { 2 * last - s } else { s }).clamp(0, last) as usize
        });
        each(&mut out, |v| ln(v.max(1e-10)) * std::f32::consts::LOG10_E);
        let floor = crate::math::largest(&out) - 8.0;
        each(&mut out, |v| (v.max(floor) + 4.0) / 4.0);
        out
    }
}
