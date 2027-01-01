//! The newer of the two encoders (Zapformer). Also holds the parts both encoders share.
use crate::file::File;
use crate::math::*;
use crate::mel::BINS;
use crate::Res;
use std::f64::consts::{E, PI};

/// Most encoder frames (20 ms each) in one piece
pub const MOST_FRAMES: usize = 1500;

/// RMS of each row becomes `scale`
struct RowNorm { scale: f32, floor: f32 }

impl RowNorm {
    fn load(f: &File, name: &str) -> Res<RowNorm> { Ok(RowNorm { scale: f.value(&format!("{name}.scale"))?, floor: f.value(&format!("{name}.eps"))?.powi(2).max(1e-12) }) }
    fn apply(&self, x: &mut [f32], width: usize) {
        for row in x.chunks_exact_mut(width) {
            let by = self.scale / (squares(row) / width as f32 + self.floor).sqrt();
            each(row, |v| v * by);
        }
    }
}

/// Scales each row by the loudness of everything up to it
struct PastNorm { scale: f32, offset: f32, frames: f32, start: f32 }

impl PastNorm {
    fn load(f: &File, name: &str) -> Res<PastNorm> {
        let frames = 100.0 * f.value(&format!("{name}.ballast_frames"))?.abs();
        Ok(PastNorm { scale: f.value(&format!("{name}.scale"))?, offset: f.value(&format!("{name}.offset"))?, frames, start: frames * f.value(&format!("{name}.ballast_rms"))?.powi(2) })
    }
    fn apply(&self, x: &mut [f32], width: usize) {
        let (mut sum, mut count) = (self.start, self.frames);
        for row in x.chunks_exact_mut(width) {
            sum += squares(row) / width as f32;
            count += 1.0;
            let by = self.scale * (count / sum.max(1e-12)).sqrt() + self.offset;
            each(row, |v| (v * by).clamp(-5.0, 5.0));
        }
    }
}

/// Image sizes inside `Front`: channels after the last convolution, and the bands left by then
const CHANNELS: usize = 128;
const BANDS: usize = 19;

/// The convolutions at the start: 80 bands every 10 ms in, one row every 20 ms out. Images are stored as time x band x channel.
pub struct Front { convs: [Linear; 3], spread_w: Vec<f32>, spread_b: Vec<f32>, widen: Linear, narrow: Linear, out: Linear, bend: fn(&mut [f32]), bend_wide: fn(&mut [f32]) }

impl Front {
    /// `names`, `channels`: of the three convolutions
    pub fn load(f: &File, names: [&str; 3], channels: [usize; 3], width: usize, bend: fn(&mut [f32]), bend_wide: fn(&mut [f32])) -> Res<Front> {
        // The file orders inputs by channel, then position. Ours come the other way around
        let other_way = |mut l: Linear, channels: usize| {
            let positions = l.inputs / channels;
            l.w = (0..l.inputs).flat_map(|i| { let from = (i % channels * positions + i / channels) * l.outputs; &l.w[from..from + l.outputs] }).copied().collect();
            l
        };
        let conv = |i: usize| -> Res<Linear> {
            let input = if i == 0 { 1 } else { channels[i - 1] };
            Ok(other_way(f.linear_to(names[i], input * 9, channels[i])?, input))
        };
        let widen = f.linear("encoder_embed.convnext.pointwise_conv1", CHANNELS)?;
        Ok(Front {
            convs: [conv(0)?, conv(1)?, conv(2)?],
            spread_w: turn(&f.values("encoder_embed.convnext.depthwise_conv.weight", CHANNELS * 49)?, 49),
            spread_b: f.values("encoder_embed.convnext.depthwise_conv.bias", CHANNELS)?,
            narrow: f.linear_to("encoder_embed.convnext.pointwise_conv2", widen.outputs, CHANNELS)?,
            widen,
            out: other_way(f.linear_to("encoder_embed.out", BANDS * CHANNELS, width)?, CHANNELS),
            bend, bend_wide,
        })
    }

    /// 3x3 convolution. `step`: of time and bands, `edge`: empty bands added on both sides.
    fn conv(&self, x: &[f32], bands: usize, layer: usize, step: (usize, usize), edge: usize) -> (Vec<f32>, usize) {
        const BLOCK: usize = 64;
        let l = &self.convs[layer];
        let ch = l.inputs / 9;
        let times = (x.len() / (bands * ch) - 3) / step.0 + 1;
        let out_bands = (bands + 2 * edge - 3) / step.1 + 1;
        let row = out_bands * l.outputs;
        let mut out = vec![0.0; times * row];
        let mut near = vec![0.0; BLOCK * out_bands * l.inputs];
        for (b, out) in out.chunks_mut(BLOCK * row).enumerate() {
            let points = out.len() / l.outputs;
            for (i, near) in near.chunks_exact_mut(l.inputs).take(points).enumerate() {
                let (t, band) = ((b * BLOCK + i / out_bands) * step.0, i % out_bands * step.1);
                for (p, near) in near.chunks_exact_mut(ch).enumerate() {
                    let at = band + p % 3;
                    if at < edge || at - edge >= bands { near.fill(0.0); continue; }
                    let from = ((t + p / 3) * bands + at - edge) * ch;
                    near.copy_from_slice(&x[from..from + ch]);
                }
            }
            l.apply_to(&near[..points * l.inputs], out);
            (self.bend)(out);
        }
        (out, out_bands)
    }

    pub fn apply(&self, features: &[f32]) -> Vec<f32> {
        let (x, bands) = self.conv(features, BINS, 0, (1, 1), 1);
        let (x, bands) = self.conv(&x, bands, 1, (2, 2), 0);
        let (x, _) = self.conv(&x, bands, 2, (1, 2), 0);
        // Every point looks at 7x7 points around it, channel by channel
        const BLOCK: usize = 16;
        let row = BANDS * CHANNELS;
        let times = x.len() / row;
        let mut out = vec![0.0; times * self.out.outputs];
        for (b, out) in out.chunks_mut(BLOCK * self.out.outputs).enumerate() {
            let rows = out.len() / self.out.outputs;
            let mut near = Vec::with_capacity(rows * row);
            for _ in 0..rows * BANDS { near.extend_from_slice(&self.spread_b); }
            for (i, near) in near.chunks_exact_mut(CHANNELS).enumerate() {
                let (t, band) = (b * BLOCK + i / BANDS, i % BANDS);
                taps(near, (3usize.saturating_sub(t)..7.min(times + 3 - t)).flat_map(|dt| (3usize.saturating_sub(band)..7.min(BANDS + 3 - band)).map(move |db| (dt, db))).map(|(dt, db)| {
                    let from = (t + dt - 3) * row + (band + db - 3) * CHANNELS;
                    (&self.spread_w[(dt * 7 + db) * CHANNELS..(dt * 7 + db + 1) * CHANNELS], &x[from..from + CHANNELS])
                }));
            }
            let mut wide = self.widen.apply(&near);
            (self.bend_wide)(&mut wide);
            let mut y = self.narrow.apply(&wide);
            add(&mut y, &x[b * BLOCK * row..(b * BLOCK + rows) * row]);
            out.copy_from_slice(&self.out.apply(&y));
        }
        out
    }
}

/// How much each frame attends to each other frame, for one head.
///
/// `places` holds a row per position value and a column per distance, from -(MOST_FRAMES - 1) to MOST_FRAMES - 1.
pub fn attention(ask: Mat, key: Mat, place: Mat, places: &[f32]) -> Vec<f32> {
    let t = ask.rows;
    let mut score = vec![0.0; t * t];
    product(ask, key, true, &mut score, t);
    let span = 2 * MOST_FRAMES - 1;
    for (i, row) in score.chunks_exact_mut(t).enumerate() {
        let at = MOST_FRAMES - 1 - i;
        let place = &place.data[i * place.stride..][..place.cols];
        let (fours, rest) = place.as_chunks::<4>();
        for (c, p) in fours.iter().enumerate() {
            let d = |k: usize| &places[(c * 4 + k) * span + at..][..t];
            for ((((s, a), b), c), d) in row.iter_mut().zip(d(0)).zip(d(1)).zip(d(2)).zip(d(3)) { *s += p[0] * a + p[1] * b + p[2] * c + p[3] * d; }
        }
        for (c, p) in rest.iter().enumerate() { for (s, v) in row.iter_mut().zip(&places[(fours.len() * 4 + c) * span + at..]) { *s += p * v; } }
        softmax(row);
    }
    score
}

/// The running mean of all rows so far, times `weights`, added to `out`
fn add_mean(x: &[f32], weights: &[f32], out: &mut [f32]) {
    let d = weights.len();
    let mut sum = vec![0.0; d];
    for (i, (x, out)) in x.chunks_exact(d).zip(out.chunks_exact_mut(d)).enumerate() {
        let by = 1.0 / (i + 1) as f32;
        for (((s, x), w), o) in sum.iter_mut().zip(x).zip(weights).zip(out) { *s += x; *o += *s * by * w; }
    }
}

const WAVES: usize = 64;

/// What each distance between frames looks like to the attention: a row per distance
fn distances() -> Vec<f32> {
    let low = 0.001f64;
    let (from, to) = (low.ln(), (1.0 + low).ln());
    let freq: Vec<f64> = (0..WAVES).map(|k| if k == 0 { 0.0 } else { PI * (E.powf(from + (to - from) * k as f64 / (WAVES - 1) as f64) - low) }).collect();
    let gap = |k: usize| freq[k.clamp(1, WAVES - 1)] - freq[k.clamp(1, WAVES - 1) - 1];
    let mut out = vec![0.0; (2 * MOST_FRAMES - 1) * 2 * WAVES];
    for k in 0..WAVES {
        let (left, right) = (gap(k), gap(k + 1));
        let c = freq[k];
        let size = 0.5 * (left + right);
        out[(MOST_FRAMES - 1) * 2 * WAVES + k] = 1.0;
        for d in 1..MOST_FRAMES {
            let t = d as f64;
            let ((s0, c0), (sr, cr), (sl, cl)) = ((c * t).sin_cos(), ((c - right) * t).sin_cos(), ((c + left) * t).sin_cos());
            let part = |v: f64, r: f64, l: f64| (((v - r) / (right * t * t) + (v - l) / (left * t * t)) / size) as f32;
            let (re, im) = (part(c0, cr, cl), part(s0, sr, sl));
            let (after, before) = ((MOST_FRAMES - 1 + d) * 2 * WAVES + k, (MOST_FRAMES - 1 - d) * 2 * WAVES + k);
            (out[after], out[before]) = (re, re);
            (out[after + WAVES], out[before + WAVES]) = (im, -im);
        }
    }
    out
}

pub struct Feed { pub into: Linear, pub back: Linear }

impl Feed {
    pub fn load(f: &File, name: &str, width: usize) -> Res<Feed> {
        let into = f.linear(&format!("{name}.in_proj"), width)?;
        Ok(Feed { back: f.linear_to(&format!("{name}.out_proj"), into.outputs, width)?, into })
    }
    pub fn add_to(&self, x: &mut [f32], bend: fn(&mut [f32])) {
        // A few rows at a time, so the widened rows stay in the cache
        for x in x.chunks_mut(128 * self.into.inputs) {
            let mut h = self.into.apply(x);
            bend(&mut h);
            add(x, &self.back.apply(&h));
        }
    }
}

struct Attention { norm: RowNorm, ask: Linear, places: Vec<f32>, value: Linear, mean: Vec<f32>, out: Linear, heads: usize, ask_width: usize, value_width: usize, place_width: usize }

impl Attention {
    /// `x` += what the frames say about each other. Questions come from `before`, answers from `x`.
    fn add_to(&self, before: &[f32], x: &mut [f32]) {
        let (h, a, v, p) = (self.heads, self.ask_width, self.value_width, self.place_width);
        let t = x.len() / self.value.inputs;
        let mut b = before.to_vec();
        self.norm.apply(&mut b, self.ask.inputs);
        let mut ask = self.ask.apply(&b);
        let by = 1.0 / (a as f32).sqrt();
        for row in ask.chunks_exact_mut(self.ask.outputs) { each(&mut row[..h * a], |v| v * by); }
        // Values, then the gates on the way in and out
        let all = h * v;
        let mut value = self.value.apply(x);
        let (mut values, mut gates) = (Vec::with_capacity(t * all), Vec::with_capacity(t * all));
        for row in value.chunks_exact_mut(3 * all) {
            let (v, g) = row.split_at_mut(all);
            each(g, sigmoid);
            let (enter, leave) = g.split_at(all);
            values.extend(v.iter().zip(enter).map(|(v, g)| v * g));
            gates.extend_from_slice(leave);
        }
        let mut out = vec![0.0; t * all];
        for head in 0..h {
            let m = |from, cols| Mat::slice(&ask, self.ask.outputs, from, cols);
            let weights = attention(m(head * a, a), m((h + head) * a, a), m(2 * h * a + head * p, p), &self.places[head * p * (2 * MOST_FRAMES - 1)..]);
            product(Mat::new(&weights, t), Mat::slice(&values, all, head * v, v), false, &mut out[head * v..], all);
        }
        add_mean(&values, &self.mean, &mut out);
        for (o, g) in out.iter_mut().zip(&gates) { *o *= g; }
        add(x, &self.out.apply(&out));
    }
}

struct Conv { into: Linear, near: Vec<f32>, mean: Vec<f32>, out: Linear, reach: usize }

impl Conv {
    fn add_to(&self, x: &mut [f32]) {
        let d = self.into.inputs;
        let mut three = x.to_vec();
        each(&mut three, |v| v * 3.0);
        let both = self.into.apply(&three);
        let (mut part, mut gate) = (Vec::with_capacity(x.len()), Vec::with_capacity(x.len()));
        for row in both.chunks_exact(2 * d) { part.extend_from_slice(&row[..d]); gate.extend_from_slice(&row[d..]); }
        each(&mut gate, sigmoid);
        let mut y = vec![0.0; x.len()];
        for (i, y) in y.chunks_exact_mut(d).enumerate() {
            // Only this frame and earlier ones
            taps(y, ((self.reach - 1).saturating_sub(i)..self.reach).map(|j| { let at = (i + j + 1 - self.reach) * d; (&self.near[j * d..(j + 1) * d], &part[at..at + d]) }));
        }
        add_mean(&part, &self.mean, &mut y);
        for (y, g) in y.iter_mut().zip(&gate) { *y *= g; }
        silu(&mut y);
        add(x, &self.out.apply(&y));
    }
}

struct Layer { feed: Feed, attention: Attention, conv: Option<(Conv, Feed)>, norm: PastNorm }

impl Layer {
    fn load(f: &File, name: &str, stack: usize, width: usize, distances: &[f32]) -> Res<Layer> {
        let size = |k: &str| f.size(&format!("{k}.{stack}"));
        let (heads, ask_width, value_width, place_width) = (size("num_heads")?, size("query_head_dim")?, size("value_head_dim")?, size("pos_head_dim")?);
        let a = format!("{name}.self_attn");
        let weights = f.values(&format!("{a}.rel_pos.weight"), heads * place_width * 2 * WAVES)?;
        let mut places = vec![0.0; heads * place_width * (2 * MOST_FRAMES - 1)];
        product(Mat::new(&weights, 2 * WAVES), Mat::new(distances, 2 * WAVES), true, &mut places, 2 * MOST_FRAMES - 1);
        let reach = f.number(&format!("cnn_module_kernel.{stack}"))?;
        let c = format!("{name}.conv_module");
        Ok(Layer {
            feed: Feed::load(f, &format!("{name}.feed_forward1"), width)?,
            attention: Attention {
                norm: RowNorm::load(f, &format!("{a}.in_norm"))?,
                ask: f.linear_to(&format!("{a}.qkp_in_proj"), width, heads * (2 * ask_width + place_width))?,
                places,
                value: f.linear_to(&format!("{a}.vg_in_proj"), width, 3 * heads * value_width)?,
                mean: f.values(&format!("{a}.weighted_mean.weights"), heads * value_width)?,
                out: f.linear_to(&format!("{a}.out_proj"), heads * value_width, width)?,
                heads, ask_width, value_width, place_width,
            },
            conv: if reach == 0 { None } else {
                Some((Conv {
                    into: f.linear_to(&format!("{c}.in_proj"), width, 2 * width)?,
                    near: turn(&f.values(&format!("{c}.depthwise_conv.weight"), width * reach)?, reach),
                    mean: f.values(&format!("{c}.weighted_mean.weights"), width)?,
                    out: f.linear_to(&format!("{c}.out_proj"), width, width)?,
                    reach,
                }, Feed::load(f, &format!("{name}.feed_forward2"), width)?))
            },
            norm: PastNorm::load(f, &format!("{name}.norm"))?,
        })
    }

    fn apply(&self, x: &mut [f32]) {
        let before = x.to_vec();
        self.feed.add_to(x, silu);
        self.attention.add_to(&before, x);
        if let Some((conv, feed)) = &self.conv { conv.add_to(x); feed.add_to(x, silu); }
        for (x, b) in x.iter_mut().zip(&before) { *x = b + 0.25 * (*x - b); }
        self.norm.apply(x, self.attention.ask.inputs);
    }
}

/// Layers that look at several frames joined into one
struct Stack { join: usize, into: Linear, back: Linear, start: f32, shares: Vec<f32>, layers: Vec<Layer> }

pub struct Zap { front: Front, stacks: Vec<Stack>, norm: RowNorm, width: usize, join: usize, longest_join: usize }

/// The bend of the first convolutions
fn swash(x: &mut [f32]) { each(x, |v| 0.25 * softplus(4.0 * v - 1.0) - 0.08 * v - 0.078_315_42); }

impl Zap {
    pub fn load(f: &File) -> Res<Zap> {
        let width = f.size("encoder_dim.0")?;
        let distances = distances();
        let stacks = (0..f.size("n_stacks")?).map(|s| {
            let (inner, join) = (f.size(&format!("encoder_dim.{s}"))?, f.size(&format!("downsampling_factor.{s}"))?);
            let name = format!("encoder.encoders.{s}");
            let into = f.linear_to(&format!("{name}.proj"), width * join, inner)?;
            let layers = f.size(&format!("num_encoder_layers.{s}"))?;
            Ok(Stack {
                join,
                // The way back uses the same numbers
                back: Linear::new(into.w.clone(), Vec::new(), into.inputs, inner)?,
                into,
                start: f.value(&format!("{name}.input_scale"))?,
                shares: f.values(&format!("{name}.residual_scales"), layers + 1)?,
                layers: (0..layers).map(|l| Layer::load(f, &format!("{name}.layers.{l}"), s, inner, &distances)).collect::<Res<_>>()?,
            })
        }).collect::<Res<Vec<Stack>>>()?;
        let join = if f.numbers.contains_key("output_downsampling_factor") { f.size("output_downsampling_factor")? } else { 2 };
        let longest_join = stacks.iter().map(|s| s.join).max().unwrap_or(1);
        if longest_join % join != 0 { return Err("the model file has settings that don't fit together".into()); }
        Ok(Zap { front: Front::load(f, ["encoder_embed.conv.0", "encoder_embed.conv.3", "encoder_embed.conv.5"], [16, 64, CHANNELS], width, swash, swash)?, stacks, norm: RowNorm::load(f, "encoder.out_norm")?, width, join, longest_join })
    }

    pub fn width(&self) -> usize { self.width }
    /// Values per row that comes out
    pub fn outputs(&self) -> usize { self.width * self.join }

    /// Features to one row per 40 ms. `language`: what the model adds for the language.
    pub fn apply(&self, features: &[f32], language: &[f32]) -> Vec<f32> {
        let w = self.width;
        let mut x = self.front.apply(features);
        for row in x.chunks_exact_mut(w) { for (v, l) in row.iter_mut().zip(language) { *v = *v * 0.15 + l; } }
        // The last frame is repeated until every stack can join whole groups
        let frames = x.len() / w;
        while !(x.len() / w).is_multiple_of(self.longest_join) { x.extend_from_within(x.len() - w..); }
        for s in &self.stacks {
            let mut y = s.into.apply(&x[..x.len() / (w * s.join) * (w * s.join)]);
            let mut sum: Vec<f32> = y.iter().map(|v| v * s.shares[0]).collect();
            each(&mut y, |v| v * s.start);
            for (layer, share) in s.layers.iter().zip(&s.shares[1..]) {
                layer.apply(&mut y);
                for (a, v) in sum.iter_mut().zip(&y) { *a += share * v; }
            }
            add(&mut x, &s.back.apply(&sum));
        }
        x.truncate(frames.div_ceil(self.join) * self.outputs());
        self.norm.apply(&mut x, self.outputs());
        x
    }
}
