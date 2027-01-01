//! Detects the spoken language (TinyASR's tinylid: a small Whisper encoder with one output per language).
use crate::file::Reader;
use crate::math::*;
use crate::mel::Mel;
use crate::{Res, RATE};
use std::path::Path;

/// Only this much is heard
const LONGEST: usize = 30 * RATE;
/// Samples per encoder frame (20 ms)
const FRAME: usize = 320;

/// Scales each row to mean 0 and deviation 1, then by the learned numbers
struct Norm { scale: Vec<f32>, bias: Vec<f32> }

impl Norm {
    fn apply(&self, x: &mut [f32]) {
        let d = self.scale.len();
        for row in x.chunks_exact_mut(d) {
            let mean = row.iter().sum::<f32>() / d as f32;
            each(row, |v| v - mean);
            let by = 1.0 / (squares(row) / d as f32 + 1e-5).sqrt();
            for ((v, s), b) in row.iter_mut().zip(&self.scale).zip(&self.bias) { *v = *v * by * s + b; }
        }
    }
}

struct Layer { norm: Norm, ask: Linear, key: Linear, value: Linear, out: Linear, norm_feed: Norm, into: Linear, back: Linear }

pub struct Lid { mel: Mel, heads: usize, languages: Vec<String>, convs: [Linear; 2], layers: Vec<Layer>, norm: Norm, pool: Linear, norm_pool: Norm, out: Linear }

fn tensor(r: &mut Reader, rows: usize, cols: usize) -> Res<Vec<f32>> {
    let codes = r.u8()? == 1;
    if (r.u32()?, r.u32()?) != (rows, cols) { return Err("the language model has an unexpected size".into()); }
    let n = rows * cols;
    if !codes { return r.floats(n); }
    let group = r.u32()?;
    if group == 0 || !n.is_multiple_of(group) { return Err("the language model is broken".into()); }
    let scales = r.halves(n / group)?;
    let raw = r.take(n.div_ceil(2))?;
    Ok((0..n).map(|i| (f32::from((raw[i / 2] >> (4 * (i % 2))) & 15) - 8.0) * scales[i / group]).collect())
}

fn linear(r: &mut Reader, outputs: usize, inputs: usize, bias: bool) -> Res<Linear> {
    let w = tensor(r, outputs, inputs)?;
    Linear::new(w, if bias { tensor(r, outputs, 1)? } else { Vec::new() }, outputs, inputs)
}

fn norm(r: &mut Reader, d: usize) -> Res<Norm> { Ok(Norm { scale: tensor(r, d, 1)?, bias: tensor(r, d, 1)? }) }

/// 3 rows around every `step`th row, as channel x position like the file's weights
fn around(x: &[f32], width: usize, step: usize) -> Vec<f32> {
    let rows = x.len() / width;
    let mut out = vec![0.0; rows / step * width * 3];
    for (i, out) in out.chunks_exact_mut(width * 3).enumerate() {
        for j in 0..3 {
            let Some(at) = (i * step + j).checked_sub(1).filter(|&a| a < rows) else { continue };
            for (o, v) in out[j..].iter_mut().step_by(3).zip(&x[at * width..]) { *o = *v; }
        }
    }
    out
}

/// What each place in time adds
fn places(rows: usize, width: usize) -> Vec<f32> {
    let half = width / 2;
    let step = 10000f64.ln() / (half - 1) as f64;
    (0..rows).flat_map(|t| (0..width).map(move |i| { let a = t as f64 * (-step * (i % half) as f64).exp(); (if i < half { a.sin() } else { a.cos() }) as f32 })).collect()
}

impl Lid {
    pub fn open(path: &Path) -> Res<Lid> { Lid::read(&crate::file::bytes(path)?) }

    pub fn read(data: &[u8]) -> Res<Lid> {
        let mut r = Reader::new(data);
        if r.take(4)? != b"TLID" || r.u32()? != 1 { return Err("not a language model this version can read".into()); }
        let (bands, d, heads, layers, count) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?);
        if heads == 0 || d < 4 || d % heads != 0 || d % 2 != 0 || d > 8192 || layers > 64 || count > 4096 || !(1..=1024).contains(&bands) { return Err("the language model is broken".into()); }
        let feeds = (0..layers).map(|_| r.u32()).collect::<Res<Vec<_>>>()?;
        if feeds.iter().any(|&f| f > 1 << 16) { return Err("the language model is broken".into()); }
        let languages = (0..count).map(|_| {
            let n = r.u8()? as usize;
            // Close languages may follow after a zero byte
            let name = r.take(n)?.split(|&b| b == 0).next().unwrap_or_default();
            String::from_utf8(name.to_vec()).map_err(|_| "the language model is broken".into())
        }).collect::<Res<Vec<_>>>()?;
        let mel = Mel::whisper(Linear::new(r.floats(bands * 201)?, Vec::new(), bands, 201)?);
        let convs = [linear(&mut r, d, bands * 3, true)?, linear(&mut r, d, d * 3, true)?];
        let r = &mut r;
        let layers = feeds.into_iter().map(|feed| Ok(Layer {
            norm: norm(r, d)?, ask: linear(r, d, d, true)?, key: linear(r, d, d, false)?, value: linear(r, d, d, true)?, out: linear(r, d, d, true)?,
            norm_feed: norm(r, d)?, into: linear(r, feed, d, true)?, back: linear(r, d, feed, true)?,
        })).collect::<Res<_>>()?;
        let lid = Lid { mel, heads, languages, convs, layers, norm: norm(r, d)?, pool: linear(r, 1, d, true)?, norm_pool: norm(r, d)?, out: linear(r, count, d, true)? };
        if r.ended() { Ok(lid) } else { Err("the language model is broken".into()) }
    }

    /// Languages it knows, in the order of `hear`'s result. One of them is "other".
    pub fn languages(&self) -> &[String] { &self.languages }

    /// How likely each language is. Hears only the first 30 seconds.
    pub fn hear(&self, sound: &[f32]) -> Vec<f32> {
        let mut sound = sound[..sound.len().min(LONGEST)].to_vec();
        let real = (sound.len() / FRAME).max(1);
        sound.resize(sound.len().next_multiple_of(FRAME).max(FRAME), 0.0);
        let mut x = self.convs[0].apply(&around(&self.mel.whisper_rows(&sound), self.convs[0].inputs / 3, 1));
        gelu(&mut x);
        let d = self.out.inputs;
        let mut x = self.convs[1].apply(&around(&x, d, 2));
        gelu(&mut x);
        let t = x.len() / d;
        add(&mut x, &places(t, d));
        let one = d / self.heads;
        for l in &self.layers {
            let mut h = x.clone();
            l.norm.apply(&mut h);
            let (mut ask, key, value) = (l.ask.apply(&h), l.key.apply(&h), l.value.apply(&h));
            let by = 1.0 / (one as f32).sqrt();
            each(&mut ask, |v| v * by);
            let mut weights = vec![0.0; t * t];
            for head in 0..self.heads {
                product(Mat::slice(&ask, d, head * one, one), Mat::slice(&key, d, head * one, one), true, &mut weights, t);
                for row in weights.chunks_exact_mut(t) { softmax(row); }
                product(Mat::new(&weights, t), Mat::slice(&value, d, head * one, one), false, &mut h[head * one..], d);
            }
            add(&mut x, &l.out.apply(&h));
            h.copy_from_slice(&x);
            l.norm_feed.apply(&mut h);
            let mut wide = l.into.apply(&h);
            gelu(&mut wide);
            add(&mut x, &l.back.apply(&wide));
        }
        self.norm.apply(&mut x);
        x.truncate(real * d);
        let mut weights = self.pool.apply(&x);
        softmax(&mut weights);
        let mut all = vec![0.0; d];
        for (row, w) in x.chunks_exact(d).zip(&weights) { for (a, v) in all.iter_mut().zip(row) { *a += w * v; } }
        self.norm_pool.apply(&mut all);
        let mut odds = self.out.apply(&all);
        softmax(&mut odds);
        odds
    }
}
