//! Reads TinyASR's .tzf files: settings, named tensors (numbers, or 4 and 8 bit integers with a scale per group) and the text pieces.
use crate::math::Linear;
use crate::Res;
use std::collections::BTreeMap;

/// What is wrong with a file we can't use
pub const BROKEN: &str = "the model file is broken";
pub const MISFIT: &str = "the model file has settings that don't fit together";

/// The content of a model file. Unpacks it if the name ends in `.gz`.
pub fn bytes(path: &std::path::Path) -> Res<Vec<u8>> {
    let failed = |e: String| format!("{}: {e}", path.display());
    if path.extension().is_none_or(|e| e != "gz") { return std::fs::read(path).map_err(|e| failed(e.to_string())); }
    let done = std::process::Command::new("/usr/bin/gunzip").arg("-c").arg(path).stdin(std::process::Stdio::null()).output().map_err(|e| failed(e.to_string()))?;
    if done.status.success() { Ok(done.stdout) } else { Err(failed(String::from_utf8_lossy(&done.stderr).trim().to_string())) }
}

pub struct Reader<'a> { data: &'a [u8], at: usize }

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Reader<'a> { Reader { data, at: 0 } }
    pub fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.data.len()).ok_or("the model file is cut short")?;
        let part = &self.data[self.at..end];
        self.at = end;
        Ok(part)
    }
    pub fn u8(&mut self) -> Res<u8> { Ok(self.take(1)?[0]) }
    fn u16(&mut self) -> Res<usize> { Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()) as usize) }
    pub fn u32(&mut self) -> Res<usize> { Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()) as usize) }
    fn text(&mut self) -> Res<String> { let n = self.u16()?; String::from_utf8(self.take(n)?.to_vec()).map_err(|_| BROKEN.into()) }
    fn align(&mut self) -> Res<()> { self.take((4 - self.at % 4) % 4).map(|_| ()) }
    pub fn floats(&mut self, n: usize) -> Res<Vec<f32>> { Ok(self.take(n.checked_mul(4).ok_or(BROKEN)?)?.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()) }
    pub fn halves(&mut self, n: usize) -> Res<Vec<f32>> { Ok(self.take(n.checked_mul(2).ok_or(BROKEN)?)?.chunks_exact(2).map(|c| half(u16::from_le_bytes(c.try_into().unwrap()))).collect()) }
    pub fn ended(&self) -> bool { self.at == self.data.len() }
}

/// 16-bit float
fn half(h: u16) -> f32 {
    let (sign, e, m) = (if h >> 15 == 1 { -1.0 } else { 1.0 }, (h >> 10) & 31, f32::from(h & 1023) / 1024.0);
    sign * match e { 0 => m * 2f32.powi(-14), 31 => f32::INFINITY, _ => (1.0 + m) * 2f32.powi(i32::from(e) - 15) }
}

enum Values<'a> {
    Floats(&'a [u8]),
    /// `row`: codes per row, filled up to whole groups
    Codes { bits: u8, group: usize, row: usize, codes: &'a [u8], scales: Vec<f32> },
}

pub struct Tensor<'a> { pub shape: Vec<usize>, values: Values<'a> }

impl Tensor<'_> {
    fn floats(&self) -> Vec<f32> {
        match &self.values {
            Values::Floats(raw) => raw.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect(),
            Values::Codes { bits, group, row, codes, scales } => {
                let (rows, cols) = (self.shape[0], self.shape[1..].iter().product::<usize>());
                let code = |i: usize| if *bits == 8 { codes[i] as i8 as f32 } else { f32::from((codes[i / 2] >> (4 * (i % 2))) & 15) - 8.0 };
                (0..rows).flat_map(|r| (0..cols).map(move |c| r * row + c)).map(|i| code(i) * scales[i / group]).collect()
            }
        }
    }
}

pub struct File<'a> {
    pub numbers: BTreeMap<String, i32>,
    pub texts: BTreeMap<String, String>,
    tensors: BTreeMap<String, Tensor<'a>>,
    pub pieces: Vec<String>,
}

impl<'a> File<'a> {
    pub fn read(data: &'a [u8]) -> Res<File<'a>> {
        let mut r = Reader::new(data);
        let version = match r.take(4)? { [b'T', b'Z', b'F', v @ b'2'..=b'7'] => v - b'0', _ => return Err("not a TinyASR model this version can read".into()) };
        let mut numbers = BTreeMap::new();
        for _ in 0..r.u32()? { let k = r.text()?; numbers.insert(k, r.u32()? as u32 as i32); }
        let mut texts = BTreeMap::new();
        if version >= 3 { for _ in 0..r.u32()? { let k = r.text()?; texts.insert(k, r.text()?); } }
        let mut tensors = BTreeMap::new();
        for _ in 0..r.u32()? {
            let name = r.text()?;
            let integers = r.u8()? == 1;
            let shape = (0..r.u8()?).map(|_| r.u32()).collect::<Res<Vec<_>>>()?;
            let count = shape.iter().try_fold(1usize, |a, &d| a.checked_mul(d)).ok_or(BROKEN)?;
            let values = if integers {
                let (bits, group, small) = (r.u8()?, r.u32()?, r.u8()? == 1);
                if count == 0 || group == 0 || shape.is_empty() || !(bits == 4 || bits == 8) { return Err(BROKEN.into()); }
                let row = (count / shape[0]).div_ceil(group) * group;
                let all = shape[0].checked_mul(row).ok_or(BROKEN)?;
                r.align()?;
                let codes = r.take(if bits == 8 { all } else { all.div_ceil(2) })?;
                r.align()?;
                let scales = if small { r.halves(all / group)? } else { r.floats(all / group)? };
                Values::Codes { bits, group, row, codes, scales }
            } else { r.align()?; Values::Floats(r.take(count.checked_mul(4).ok_or(BROKEN)?)?) };
            tensors.insert(name, Tensor { shape, values });
        }
        let pieces = (0..r.u32()?).map(|_| r.text()).collect::<Res<Vec<_>>>()?;
        Ok(File { numbers, texts, tensors, pieces })
    }

    pub fn has(&self, name: &str) -> bool { self.tensors.contains_key(name) }

    pub fn number(&self, name: &str) -> Res<usize> {
        self.numbers.get(name).and_then(|&v| usize::try_from(v).ok()).filter(|&v| v <= 1 << 16).ok_or_else(|| format!("the model file has no usable {name}"))
    }
    /// A setting that must not be zero, like a size
    pub fn size(&self, name: &str) -> Res<usize> { self.number(name).and_then(|v| if v > 0 { Ok(v) } else { Err(format!("the model file has no usable {name}")) }) }

    pub fn tensor(&self, name: &str) -> Res<(&[usize], Vec<f32>)> {
        let t = self.tensors.get(name).ok_or_else(|| format!("the model file has no {name}"))?;
        Ok((&t.shape, t.floats()))
    }
    /// A tensor of exactly `n` values
    pub fn values(&self, name: &str, n: usize) -> Res<Vec<f32>> {
        let v = self.tensor(name)?.1;
        if v.len() == n { Ok(v) } else { Err(format!("{name} in the model file has an unexpected size")) }
    }
    pub fn value(&self, name: &str) -> Res<f32> { Ok(self.values(name, 1)?[0]) }

    pub fn linear_of(&self, weight: &str, bias: Option<&str>, inputs: usize) -> Res<Linear> {
        let (shape, w) = self.tensor(weight)?;
        let outputs = *shape.first().ok_or(BROKEN)?;
        let b = match bias { Some(b) => self.values(b, outputs)?, None => Vec::new() };
        Linear::new(w, b, outputs, inputs).map_err(|e| format!("{e}: {weight}"))
    }
    /// `name`.weight, and `name`.bias if there is one
    pub fn linear(&self, name: &str, inputs: usize) -> Res<Linear> {
        let bias = format!("{name}.bias");
        self.linear_of(&format!("{name}.weight"), self.has(&bias).then_some(&bias), inputs)
    }
    /// A linear layer whose number of outputs must be `outputs`
    pub fn linear_to(&self, name: &str, inputs: usize, outputs: usize) -> Res<Linear> {
        self.linear(name, inputs).and_then(|l| if l.outputs == outputs { Ok(l) } else { Err(format!("{name} in the model file has an unexpected size")) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves() {
        for (h, f) in [(0x3c00, 1.0), (0xc000, -2.0), (0x3555, 0.333_251_95), (0x0001, 5.960_464_5e-8), (0, 0.0)] { assert_eq!(half(h), f); }
    }

    #[test]
    fn broken_files_are_errors() {
        for bytes in [&b""[..], b"TZF9", b"TZF7\xff\xff\xff\xff", b"TZF3\0\0\0\0\0\0\0\0\x01\0\0\0\x01\0a\x01\x02\xff\xff\xff\xff\xff\xff\xff\xff"] { assert!(File::read(bytes).is_err()); }
    }
}
