//! Matrix products and the functions applied to every value.
use crate::Res;

#[link(name = "Accelerate", kind = "framework")]
extern "C" {
    #[allow(clippy::too_many_arguments)]
    fn cblas_sgemm(order: i32, trans_a: i32, trans_b: i32, m: i32, n: i32, k: i32, alpha: f32, a: *const f32, lda: i32, b: *const f32, ldb: i32, beta: f32, c: *mut f32, ldc: i32);
}
const ROWS: i32 = 101;
const PLAIN: i32 = 111;
const TURNED: i32 = 112;

/// Part of a matrix stored by rows: `cols` values out of every `stride`
#[derive(Clone, Copy)]
pub struct Mat<'a> { pub data: &'a [f32], pub rows: usize, pub cols: usize, pub stride: usize }

impl<'a> Mat<'a> {
    pub fn new(data: &'a [f32], cols: usize) -> Mat<'a> { Mat { data, rows: data.len() / cols, cols, stride: cols } }
    /// `cols` columns from column `from` on, out of rows `stride` long
    pub fn slice(data: &'a [f32], stride: usize, from: usize, cols: usize) -> Mat<'a> {
        assert!(from + cols <= stride);
        Mat { data: &data[from..], rows: data.len() / stride, cols, stride }
    }
    fn fits(&self) -> bool { self.cols <= self.stride && (self.rows == 0 || (self.rows - 1) * self.stride + self.cols <= self.data.len()) }
}

/// out = a b, or a bᵀ when `turned`. `out` has rows of `stride` values.
pub fn product(a: Mat, b: Mat, turned: bool, out: &mut [f32], stride: usize) {
    let (k, n) = if turned { (b.cols, b.rows) } else { (b.rows, b.cols) };
    if a.rows == 0 || n == 0 { return; }
    assert!(a.cols == k && a.fits() && b.fits() && n <= stride && (a.rows - 1) * stride + n <= out.len());
    // SAFETY: every size was checked above against its slice
    unsafe {
        cblas_sgemm(ROWS, PLAIN, if turned { TURNED } else { PLAIN }, a.rows as i32, n as i32, k as i32, 1.0, a.data.as_ptr(), a.stride as i32, b.data.as_ptr(), b.stride as i32, 0.0, out.as_mut_ptr(), stride as i32);
    }
}

/// A layer y = W x + b, for rows of x. `w` has a row per input: Accelerate multiplies a few rows several times faster that way.
pub struct Linear { pub outputs: usize, pub inputs: usize, pub w: Vec<f32>, pub b: Vec<f32> }

impl Linear {
    /// `w` has a row per output, as in the model files. `b` may be empty.
    pub fn new(w: Vec<f32>, b: Vec<f32>, outputs: usize, inputs: usize) -> Res<Linear> {
        if outputs == 0 || inputs == 0 || w.len() != outputs * inputs || !(b.is_empty() || b.len() == outputs) { return Err("the model has a layer of an unexpected size".into()); }
        Ok(Linear { outputs, inputs, w: turn(&w, inputs), b })
    }

    pub fn apply(&self, x: &[f32]) -> Vec<f32> {
        let mut out = vec![0.0; x.len() / self.inputs * self.outputs];
        self.apply_to(x, &mut out);
        out
    }

    pub fn apply_to(&self, x: &[f32], out: &mut [f32]) {
        product(Mat::new(x, self.inputs), Mat::new(&self.w, self.outputs), false, out, self.outputs);
        if !self.b.is_empty() { for row in out.chunks_exact_mut(self.outputs) { add(row, &self.b); } }
    }
}

pub fn add(x: &mut [f32], y: &[f32]) { for (a, b) in x.iter_mut().zip(y) { *a += b; } }

/// Columns become rows
pub fn turn(x: &[f32], cols: usize) -> Vec<f32> {
    let rows = x.len() / cols;
    let mut out = vec![0.0; x.len()];
    // In small squares, so both sides stay in the cache
    for r0 in (0..rows).step_by(16) { for c0 in (0..cols).step_by(16) {
        for r in r0..(r0 + 16).min(rows) { for c in c0..(c0 + 16).min(cols) { out[c * rows + r] = x[r * cols + c]; } }
    } }
    out
}

/// e^x without branches or calls, so loops over it run on several values at once. Off by less than 5e-6 of the value.
#[inline(always)]
#[allow(clippy::approx_constant)]
pub fn exp(x: f32) -> f32 {
    let t = (x * std::f32::consts::LOG2_E).clamp(-126.0, 126.0);
    let whole = t.round_ties_even();
    let f = t - whole;
    let p = 1.0 + f * (0.693_147_2 + f * (0.240_226_5 + f * (0.055_504_11 + f * (0.009_618_129 + f * 0.001_333_355))));
    // Adding 2^23 puts the exponent in the lowest bits
    f32::from_bits(((whole + 127.0 + 8_388_608.0).to_bits() - 0x4b00_0000) << 23) * p
}

/// Natural logarithm of a positive number, also without branches
#[inline(always)]
pub fn ln(x: f32) -> f32 {
    let bits = x.to_bits();
    let e = (bits.wrapping_sub(0x3f35_04f3) as i32) >> 23;
    let m = f32::from_bits(bits.wrapping_sub((e as u32) << 23));
    let s = (m - 1.0) / (m + 1.0);
    let z = s * s;
    e as f32 * std::f32::consts::LN_2 + s * (2.0 + z * (0.666_666_7 + z * (0.4 + z * (0.285_714_3 + z * (0.222_222_2 + z * 0.181_818_2)))))
}

#[inline(always)]
pub fn sigmoid(x: f32) -> f32 { 1.0 / (1.0 + exp(-x)) }
#[inline(always)]
pub fn tanh(x: f32) -> f32 { 1.0 - 2.0 / (exp(2.0 * x) + 1.0) }
#[inline(always)]
pub fn softplus(x: f32) -> f32 { x.max(0.0) + ln(1.0 + exp(-x.abs())) }

pub fn each(x: &mut [f32], f: impl Fn(f32) -> f32) { for v in x { *v = f(*v); } }

pub fn silu(x: &mut [f32]) { each(x, |v| v * sigmoid(v)); }

/// GELU with the exact error function, as the models were trained (off by less than 1.5e-7)
pub fn gelu(x: &mut [f32]) {
    each(x, |v| {
        let a = v.abs() * std::f32::consts::FRAC_1_SQRT_2;
        let t = 1.0 / (1.0 + 0.327_591_1 * a);
        let erf = 1.0 - ((((1.061_405_4 * t - 1.453_152_1) * t + 1.421_413_7) * t - 0.284_496_74) * t + 0.254_829_6) * t * exp(-a * a);
        0.5 * (v + v.abs() * erf)
    });
}


pub fn squares(x: &[f32]) -> f32 {
    let mut lanes = [0.0f32; 16];
    let (wide, rest) = x.as_chunks::<16>();
    for c in wide { for (l, v) in lanes.iter_mut().zip(c) { *l += v * v; } }
    lanes.iter().sum::<f32>() + rest.iter().map(|v| v * v).sum::<f32>()
}

fn sum(x: &[f32]) -> f32 {
    let mut lanes = [0.0f32; 16];
    let (wide, rest) = x.as_chunks::<16>();
    for c in wide { for (l, v) in lanes.iter_mut().zip(c) { *l += v; } }
    lanes.iter().sum::<f32>() + rest.iter().sum::<f32>()
}

pub fn largest(x: &[f32]) -> f32 {
    let mut lanes = [f32::MIN; 16];
    let (wide, rest) = x.as_chunks::<16>();
    for c in wide { for (l, v) in lanes.iter_mut().zip(c) { *l = l.max(*v); } }
    lanes.iter().chain(rest).fold(f32::MIN, |a, b| a.max(*b))
}

pub fn softmax(x: &mut [f32]) {
    let top = largest(x);
    each(x, |v| exp(v - top));
    let scale = 1.0 / sum(x);
    each(x, |v| v * scale);
}

/// Logarithms of the probabilities
pub fn log_softmax(x: &mut [f32]) {
    let top = largest(x);
    let mut e = x.to_vec();
    each(&mut e, |v| exp(v - top));
    let all = top + sum(&e).ln();
    each(x, |v| v - all);
}

/// out[c] += the sum over `taps` of weight[c] * input[c]. Keeps the running sums in registers instead of memory.
#[inline(always)]
pub fn taps<'a>(out: &mut [f32], taps: impl Iterator<Item = (&'a [f32], &'a [f32])> + Clone) {
    const WIDE: usize = 64;
    let mut at = 0;
    while at + WIDE <= out.len() {
        let mut acc: [f32; WIDE] = out[at..at + WIDE].try_into().unwrap();
        for (w, x) in taps.clone() {
            let (w, x): (&[f32; WIDE], &[f32; WIDE]) = (w[at..at + WIDE].try_into().unwrap(), x[at..at + WIDE].try_into().unwrap());
            for l in 0..WIDE { acc[l] += w[l] * x[l]; }
        }
        out[at..at + WIDE].copy_from_slice(&acc);
        at += WIDE;
    }
    if at < out.len() { for (w, x) in taps { for ((o, w), x) in out[at..].iter_mut().zip(&w[at..]).zip(&x[at..]) { *o += w * x; } } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn functions_match_the_standard_ones() {
        for i in -400..400 {
            let x = i as f32 / 20.0;
            assert!((exp(x) / x.exp() - 1.0).abs() < 5e-6, "{x}");
            assert!((ln(x.exp()) - x).abs() < 2e-5, "{x}");
            assert!((tanh(x) - x.tanh()).abs() < 1e-6, "{x}");
        }
        let mut g = [-1.0, 0.0, 0.5, 3.0];
        gelu(&mut g);
        for (a, b) in g.iter().zip([-0.158_655_26, 0.0, 0.345_731_23, 2.995_950_3]) { assert!((a - b).abs() < 1e-6, "{g:?}"); }
    }

    #[test]
    fn products() {
        let (a, w) = ([1.0, 2.0, 3.0, 4.0, 5.0, 6.0], vec![1.0, 0.0, 1.0, 0.0, 2.0, 0.0]);
        assert_eq!(Linear::new(w, vec![10.0, 20.0], 2, 3).unwrap().apply(&a), [14.0, 24.0, 20.0, 30.0]);
        assert_eq!(turn(&a, 3), [1.0, 4.0, 2.0, 5.0, 3.0, 6.0]);
        let mut out = vec![1.0; 70];
        let ones = vec![1.0; 70];
        taps(&mut out, [(&ones[..], &ones[..]); 3].into_iter());
        assert_eq!(out, vec![4.0; 70]);
    }

    #[test]
    fn probabilities_add_up() {
        let mut x: Vec<f32> = (0..50).map(|i| (i * 7 % 13) as f32).collect();
        let mut l = x.clone();
        softmax(&mut x);
        log_softmax(&mut l);
        assert!((x.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        for (x, l) in x.iter().zip(l) { assert!((x.ln() - l).abs() < 1e-4); }
    }
}
