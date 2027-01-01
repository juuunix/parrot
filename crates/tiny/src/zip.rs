//! The older of the two encoders (Zipformer).
use crate::file::File;
use crate::math::*;
use crate::zap::{attention, Feed, Front, MOST_FRAMES};
use crate::Res;
use std::f32::consts::PI;

fn swoosh_l(x: &mut [f32]) { each(x, |v| softplus(v - 4.0) - 0.08 * v - 0.035); }
fn swoosh_r(x: &mut [f32]) { each(x, |v| softplus(v - 1.0) - 0.08 * v - 0.313_261_7); }

struct Norm { bias: Vec<f32>, scale: f32 }

impl Norm {
    fn load(f: &File, name: &str, width: usize) -> Res<Norm> { Ok(Norm { bias: f.values(&format!("{name}.bias"), width)?, scale: f.value(&format!("{name}.log_scale"))?.exp() }) }
    fn apply(&self, x: &mut [f32]) {
        let mut off = vec![0.0; self.bias.len()];
        for row in x.chunks_exact_mut(off.len()) {
            for ((o, v), b) in off.iter_mut().zip(row.iter()).zip(&self.bias) { *o = v - b; }
            let by = self.scale / (squares(&off) / off.len() as f32).sqrt();
            each(row, |v| v * by);
        }
    }
}

/// Moves `x` back towards `before`, by channel
fn blend(before: &[f32], x: &mut [f32], keep: &[f32]) {
    for (x, b) in x.chunks_exact_mut(keep.len()).zip(before.chunks_exact(keep.len())) { for ((x, b), k) in x.iter_mut().zip(b).zip(keep) { *x = b + (*x - b) * k; } }
}

/// Mixes the values of all frames by the attention weights
struct Mix { into: Linear, out: Linear, heads: usize }

impl Mix {
    fn add_to(&self, x: &mut [f32], weights: &[Vec<f32>]) {
        let v = self.into.apply(x);
        let (all, one) = (self.into.outputs, self.into.outputs / self.heads);
        let mut y = vec![0.0; v.len()];
        for (h, w) in weights.iter().enumerate() { product(Mat::new(w, v.len() / all), Mat::slice(&v, all, h * one, one), false, &mut y[h * one..], all); }
        add(x, &self.out.apply(&y));
    }
}

/// Like `Mix` with the first head only, and gates before and after
struct GatedMix { into: Linear, out: Linear }

impl GatedMix {
    fn add_to(&self, x: &mut [f32], weights: &[f32]) {
        let d = self.out.inputs;
        let z = self.into.apply(x);
        let mut v = Vec::with_capacity(z.len() / 3);
        for row in z.chunks_exact(3 * d) { v.extend(row[..d].iter().zip(&row[d..2 * d]).map(|(g, v)| v * tanh(*g))); }
        let mut y = vec![0.0; v.len()];
        product(Mat::new(weights, v.len() / d), Mat::new(&v, d), false, &mut y, d);
        for (y, row) in y.chunks_exact_mut(d).zip(z.chunks_exact(3 * d)) { for (y, g) in y.iter_mut().zip(&row[2 * d..]) { *y *= g; } }
        add(x, &self.out.apply(&y));
    }
}

/// `past` looks at this frame and earlier ones, `around` at both sides. Close to either end of the piece the second one is scaled by `ends`.
struct Conv { into: Linear, past_w: Vec<f32>, past_b: Vec<f32>, around_w: Vec<f32>, around_b: Vec<f32>, ends: Vec<f32>, out: Linear, reach: usize }

impl Conv {
    fn load(f: &File, name: &str, width: usize, reach: usize) -> Res<Conv> {
        let n = |k: &str| format!("{name}.depthwise_conv.{k}");
        let (half, all) = (reach / 2 + 1, width * reach);
        let ends = f.values(&n("chunkwise_conv_scale"), 2 * all)?;
        Ok(Conv {
            into: f.linear_to(&format!("{name}.in_proj"), width, 2 * width)?,
            past_w: turn(&f.values(&n("causal_conv.weight"), width * half)?, half),
            past_b: f.values(&n("causal_conv.bias"), width)?,
            around_w: turn(&f.values(&n("chunkwise_conv.weight"), all)?, reach),
            around_b: f.values(&n("chunkwise_conv.bias"), width)?,
            ends: [turn(&ends[..all], reach), turn(&ends[all..], reach)].concat(),
            out: f.linear_to(&format!("{name}.out_proj"), width, width)?,
            reach,
        })
    }

    fn add_to(&self, x: &mut [f32]) {
        let (d, k, half) = (self.into.inputs, self.reach, self.reach / 2);
        let t = x.len() / d;
        let z = self.into.apply(x);
        let mut g = Vec::with_capacity(x.len());
        for row in z.chunks_exact(2 * d) { g.extend(row[..d].iter().zip(&row[d..]).map(|(v, g)| v * sigmoid(*g))); }
        let mut y = Vec::with_capacity(x.len());
        let mut b = vec![0.0; d];
        fn row(w: &[f32], i: usize, d: usize) -> &[f32] { &w[i * d..(i + 1) * d] }
        for i in 0..t {
            y.extend_from_slice(&self.past_b);
            let a = &mut y[i * d..];
            taps(a, (half.saturating_sub(i)..half + 1).map(|u| (row(&self.past_w, u, d), row(&g, i + u - half, d))));
            b.copy_from_slice(&self.around_b);
            taps(&mut b, (half.saturating_sub(i)..k.min(t + half - i)).map(|u| (row(&self.around_w, u, d), row(&g, i + u - half, d))));
            // How far this frame is from the start and the end, if it is close enough to matter
            let (start, end) = if t < k { (Some(i), Some(k - t + i)) } else { ((i < k).then_some(i), (i + k >= t).then(|| i + k - t)) };
            match (start.map(|j| row(&self.ends, j, d)), end.map(|j| row(&self.ends, k + j, d))) {
                (None, None) => add(a, &b),
                (Some(s), None) | (None, Some(s)) => for ((a, b), s) in a.iter_mut().zip(&b).zip(s) { *a += b * (1.0 + s); },
                (Some(s), Some(e)) => for (((a, b), s), e) in a.iter_mut().zip(&b).zip(s).zip(e) { *a += b * (1.0 + s + e); },
            }
        }
        swoosh_r(&mut y);
        add(x, &self.out.apply(&y));
    }
}

struct Layer {
    ask: Linear, places: Vec<f32>, heads: usize, ask_width: usize, place_width: usize,
    feeds: [Feed; 3], gated: GatedMix, mixes: [Mix; 2], convs: [Conv; 2],
    norm: Norm, keep: Vec<f32>, keep_middle: Vec<f32>,
}

impl Layer {
    fn load(f: &File, name: &str, stack: usize, width: usize, distances: &[f32]) -> Res<Layer> {
        let size = |k: &str| f.size(&format!("{k}.{stack}"));
        let (heads, ask_width, place_width, reach) = (size("num_heads")?, size("query_head_dim")?, size("pos_head_dim")?, size("cnn_module_kernel")?);
        let n = |k: &str| format!("{name}.{k}");
        let place = f.linear_to(&n("self_attn_weights.linear_pos"), f.size("pos_dim")?, heads * place_width)?;
        let feed = |k: &str| Feed::load(f, &n(k), width);
        let mix = |k: &str| -> Res<Mix> {
            let into = f.linear(&n(&format!("{k}.in_proj")), width)?;
            Ok(Mix { out: f.linear_to(&n(&format!("{k}.out_proj")), into.outputs, width)?, into, heads })
        };
        let inner = 3 * width / 4;
        Ok(Layer {
            ask: f.linear_to(&n("self_attn_weights.in_proj"), width, heads * (2 * ask_width + place_width))?,
            places: turn(&place.apply(distances), place.outputs), heads, ask_width, place_width,
            feeds: [feed("feed_forward1")?, feed("feed_forward2")?, feed("feed_forward3")?],
            gated: GatedMix { into: f.linear_to(&n("nonlin_attention.in_proj"), width, 3 * inner)?, out: f.linear_to(&n("nonlin_attention.out_proj"), inner, width)? },
            mixes: [mix("self_attn1")?, mix("self_attn2")?],
            convs: [Conv::load(f, &n("conv_module1"), width, reach)?, Conv::load(f, &n("conv_module2"), width, reach)?],
            norm: Norm::load(f, &n("norm"), width)?,
            keep: f.values(&n("bypass.bypass_scale"), width)?,
            keep_middle: f.values(&n("bypass_mid.bypass_scale"), width)?,
        })
    }

    fn apply(&self, x: &mut [f32]) {
        let before = x.to_vec();
        let ask = self.ask.apply(x);
        let (h, a, p) = (self.heads, self.ask_width, self.place_width);
        let m = |from, cols| Mat::slice(&ask, self.ask.outputs, from, cols);
        let weights: Vec<Vec<f32>> = (0..h).map(|i| attention(m(i * a, a), m((h + i) * a, a), m(2 * h * a + i * p, p), &self.places[i * p * (2 * MOST_FRAMES - 1)..])).collect();
        self.feeds[0].add_to(x, swoosh_l);
        self.gated.add_to(x, &weights[0]);
        self.mixes[0].add_to(x, &weights);
        self.convs[0].add_to(x);
        self.feeds[1].add_to(x, swoosh_l);
        blend(&before, x, &self.keep_middle);
        self.mixes[1].add_to(x, &weights);
        self.convs[1].add_to(x);
        self.feeds[2].add_to(x, swoosh_l);
        self.norm.apply(x);
        blend(&before, x, &self.keep);
    }
}

/// Layers that look at every `join.len()` frames averaged into one
struct Stack { width: usize, join: Vec<f32>, keep: Vec<f32>, layers: Vec<Layer> }

pub struct Zip { front: Front, norm: Norm, stacks: Vec<Stack>, join: Vec<f32>, outputs: usize }

/// What each distance between frames looks like to the attention: a row per distance
fn distances(width: usize) -> Vec<f32> {
    let root = (width as f32).sqrt();
    (0..2 * MOST_FRAMES - 1).flat_map(|i| {
        let d = i as f32 - (MOST_FRAMES - 1) as f32;
        let near = if d == 0.0 { 0.0 } else { root * d.signum() * ((d.abs() + root).ln() - root.ln()) };
        let angle = (near / (width as f32 / (2.0 * PI))).atan();
        (0..width).map(move |k| {
            let a = angle * (k / 2 + 1) as f32;
            if k == width - 1 { 1.0 } else if k % 2 == 0 { a.cos() } else { a.sin() }
        })
    }).collect()
}

fn average(x: &[f32], width: usize, weights: &[f32]) -> Vec<f32> {
    let (t, n) = (x.len() / width, weights.len());
    let mut out = vec![0.0; t.div_ceil(n) * width];
    for (i, out) in out.chunks_exact_mut(width).enumerate() {
        for (k, w) in weights.iter().enumerate() {
            // The last frame is repeated
            let at = (i * n + k).min(t - 1) * width;
            for (o, v) in out.iter_mut().zip(&x[at..at + width]) { *o += w * v; }
        }
    }
    out
}

impl Zip {
    pub fn load(f: &File) -> Res<Zip> {
        let distances = distances(f.size("pos_dim")?);
        let shares = |name: &str| -> Res<Vec<f32>> { let mut v = f.tensor(name)?.1; if v.is_empty() { return Err("the model file is broken".into()); } softmax(&mut v); Ok(v) };
        let stacks = (0..f.size("n_stacks")?).map(|s| {
            let (width, join) = (f.size(&format!("encoder_dim.{s}"))?, f.size(&format!("downsampling_factor.{s}"))?);
            let name = format!("encoder.encoders.{s}");
            let inner = if join == 1 { name.clone() } else { format!("{name}.encoder") };
            Ok(Stack {
                width,
                join: if join == 1 { Vec::new() } else { shares(&format!("{name}.downsample.bias")).and_then(|j| if j.len() == join { Ok(j) } else { Err("the model file is broken".into()) })? },
                keep: if join == 1 { Vec::new() } else { f.values(&format!("{name}.out_combiner.bypass_scale"), width)? },
                layers: (0..f.size(&format!("num_encoder_layers.{s}"))?).map(|l| Layer::load(f, &format!("{inner}.layers.{l}"), s, width, &distances)).collect::<Res<_>>()?,
            })
        }).collect::<Res<Vec<Stack>>>()?;
        let width = stacks[0].width;
        Ok(Zip {
            front: Front::load(f, ["encoder_embed.conv.0", "encoder_embed.conv.4", "encoder_embed.conv.7"], [8, 32, 128], width, swoosh_r, swoosh_l)?,
            norm: Norm::load(f, "encoder_embed.out_norm", width)?,
            outputs: stacks.iter().map(|s| s.width).max().unwrap_or(width),
            join: shares("encoder.downsample_output.bias")?,
            stacks,
        })
    }

    pub fn width(&self) -> usize { self.stacks[0].width }
    pub fn outputs(&self) -> usize { self.outputs }

    pub fn apply(&self, features: &[f32], language: &[f32]) -> Vec<f32> {
        let mut x = self.front.apply(features);
        self.norm.apply(&mut x);
        for row in x.chunks_exact_mut(language.len()) { add(row, language); }
        let t = x.len() / language.len();
        let mut width = language.len();
        // Later stacks replace the channels they have. The others stay as the last stack that had them left them
        let mut all = vec![0.0; t * self.outputs];
        for s in &self.stacks {
            if s.width != width {
                let mut y = vec![0.0; t * s.width];
                let n = s.width.min(width);
                for (y, x) in y.chunks_exact_mut(s.width).zip(x.chunks_exact(width)) { y[..n].copy_from_slice(&x[..n]); }
                (x, width) = (y, s.width);
            }
            if s.join.is_empty() { for l in &s.layers { l.apply(&mut x); } } else {
                let mut y = average(&x, width, &s.join);
                for l in &s.layers { l.apply(&mut y); }
                let mut wide = Vec::with_capacity(x.len());
                for i in 0..t { let at = i / s.join.len() * width; wide.extend_from_slice(&y[at..at + width]); }
                blend(&x, &mut wide, &s.keep);
                x = wide;
            }
            for (all, x) in all.chunks_exact_mut(self.outputs).zip(x.chunks_exact(width)) { all[..width].copy_from_slice(x); }
        }
        average(&all, self.outputs, &self.join)
    }
}
