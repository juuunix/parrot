//! Lists the languages of a model, or transcribes one sound per language. For checking the models during development.
//!
//! pack <model> [<language>=<sound.f32>=<sound.probs>...]
use parrot_tiny::*;

fn floats(path: &str) -> Vec<f32> { std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}")).chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect() }

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let model = Model::open(args[1].as_ref())?;
    if args.len() == 2 { println!("{}", model.languages().collect::<Vec<_>>().join(" ")); }
    for job in &args[2..] {
        let [language, sound, probs] = job.split('=').collect::<Vec<_>>()[..] else { return Err(format!("what is {job}?")) };
        let (samples, flags) = (floats(sound), flags(&floats(probs), 512, model.speech));
        let start = std::time::Instant::now();
        let read = |a: usize, b: usize| Ok(samples[a.min(samples.len())..b.min(samples.len())].to_vec());
        let mut hearing = Hearing::new(&model, model.language(language).ok_or("no such language")?, &flags, &read, (0.0, 1e9), None);
        let mut text = String::new();
        while let Some(piece) = hearing.next_piece()? { for w in piece.words { if !w.joined && !text.is_empty() { text.push(' '); } text += &w.text; } }
        println!("{language}\t{sound}\t{text}\t{:.3}", start.elapsed().as_secs_f64());
    }
    Ok(())
}
