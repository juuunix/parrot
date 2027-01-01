//! A speech-to-text model for one language or a few.
use crate::decode::{Decoder, Token};
use crate::file::File;
use crate::mel::Mel;
use crate::words::Style;
use crate::zap::{Zap, MOST_FRAMES};
use crate::zip::Zip;
use crate::Res;
use std::path::Path;

enum Encoder { Zap(Zap), Zip(Zip) }

pub struct Model {
    mel: Mel,
    encoder: Encoder,
    /// Added to every frame, for each language
    hints: Vec<Vec<f32>>,
    pub(crate) decoder: Decoder,
    pub(crate) pieces: Vec<String>,
    pub(crate) styles: Vec<Style>,
    /// Speech starts above the first probability and ends below the second
    pub speech: (f32, f32),
}

impl Model {
    pub fn open(path: &Path) -> Res<Model> { Model::read(&crate::file::bytes(path)?) }

    pub fn read(data: &[u8]) -> Res<Model> {
        let f = File::read(data)?;
        let encoder = if f.texts.get("arch").is_some_and(|a| a == "zapformer") || f.numbers.get("arch") == Some(&1) { Encoder::Zap(Zap::load(&f)?) } else { Encoder::Zip(Zip::load(&f)?) };
        let (width, outputs) = match &encoder { Encoder::Zap(z) => (z.width(), z.outputs()), Encoder::Zip(z) => (z.width(), z.outputs()) };
        let count = f.size("n_langs")?;
        let styles = (0..count).map(|k| {
            let text = |key: &str| f.texts.get(&format!("lang.{k}{key}"));
            let code = text("").ok_or("the model file doesn't say its languages")?.clone();
            let stop = text(".full_stop").and_then(|s| s.chars().next()).or(match code.split('-').next().unwrap_or_default() {
                "ja" | "yue" | "zh" => Some('。'), "bn" | "pa" | "or" | "as" => Some('।'), "my" => Some('။'), "am" => Some('።'), "hy" => Some('։'), "ur" => Some('۔'),
                // These are written without full stops
                "th" | "lo" => None,
                _ => Some('.'),
            });
            let quotes = text(".quotes").and_then(|q| { let mut c = q.chars(); Some((c.next()?, c.next()?)) });
            Ok(Style { code, stop, quotes, ends: text(".ends").cloned().unwrap_or_default(), trim: text(".trim").cloned().unwrap_or_default() })
        }).collect::<Res<Vec<_>>>()?;
        let owned: Vec<String> = (0..count).map(|k| f.texts.get(&format!("lang.{k}.own")).cloned().unwrap_or_default()).collect();
        let hints: Vec<Vec<f32>> = f.tensor("lang_embed.weight")?.1.chunks_exact(width).take(count).map(<[f32]>::to_vec).collect();
        if hints.len() != count { return Err("the model file has settings that don't fit together".into()); }
        let level = |key: &str, usual: f32| f.texts.get(key).map_or(Ok(usual), |v| v.parse().map_err(|_| format!("the model file has no usable {key}")));
        Ok(Model { mel: Mel::kaldi(), encoder, hints, decoder: Decoder::load(&f, outputs, &owned)?, speech: (level("vad_on", 0.5)?, level("vad_off", 0.35)?), styles, pieces: f.pieces })
    }

    /// The languages it can write
    pub fn languages(&self) -> impl Iterator<Item = &str> { self.styles.iter().map(|s| s.code.as_str()) }

    /// Which of its languages `code` is. A plain code also fits its first variant ("zh" for "zh-Hans").
    pub fn language(&self, code: &str) -> Option<usize> {
        let code = match code { "kmr" => "ku-Kurmanji", "ckb" => "ku-Sorani", code => code };
        self.languages().position(|l| l == code).or_else(|| self.languages().position(|l| l.split('-').next() == Some(code)))
    }

    /// One row per 40 ms of sound. Empty if the sound is too short or too long.
    pub(crate) fn encode(&self, sound: &[f32], language: usize) -> Vec<f32> {
        let features = self.mel.kaldi_rows(sound);
        let rows = features.len() / crate::mel::BINS;
        if rows < 16 || rows / 2 > MOST_FRAMES - 8 { return Vec::new(); }
        match &self.encoder { Encoder::Zap(z) => z.apply(&features, &self.hints[language]), Encoder::Zip(z) => z.apply(&features, &self.hints[language]) }
    }

    pub(crate) fn text(&self, encoded: &[f32], language: usize) -> Vec<Token> { if encoded.is_empty() { Vec::new() } else { self.decoder.text(encoded, language) } }
}
