//! Transcribes raw 32-bit sound files and prints the words. For checking the models during development.
//!
//! hear <model> <language> <folder with .probs> <sound.f32>...
use parrot_tiny::*;
use std::time::Instant;

fn floats(path: &std::path::Path) -> Vec<f32> { std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect() }

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let start = Instant::now();
    let model = Model::open(args[1].as_ref())?;
    eprintln!("open {:.2}", start.elapsed().as_secs_f64());
    let language = model.language(&args[2]).ok_or("no such language")?;
    for path in &args[4..] {
        let path = std::path::Path::new(path);
        let sound = floats(path);
        let probs = floats(&std::path::Path::new(&args[3]).join(format!("{}.probs", path.file_name().unwrap().to_string_lossy())));
        let start = Instant::now();
        let flags = flags(&probs, 512, model.speech);
        let read = |a: usize, b: usize| Ok(sound[a.min(sound.len())..b.min(sound.len())].to_vec());
        let mut hearing = Hearing::new(&model, language, &flags, &read, (0.0, 1e9), None);
        let mut text = String::new();
        while let Some(piece) = hearing.next_piece()? { for w in piece.words {
            if !w.joined && !text.is_empty() { text.push(' '); }
            if std::env::var_os("TIMES").is_some() { text += &format!("[{:.2}-{:.2}]", w.start, w.end); }
            text += &w.text;
        } }
        println!("{}\t{text}\t{:.3}", path.display(), start.elapsed().as_secs_f64());
    }
    Ok(())
}
