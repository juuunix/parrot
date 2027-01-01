//! Prints the most likely language of each sound. For checking the models during development.
//!
//! lid <tinylid.bin> <seconds> <sound.f32>...
fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let lid = parrot_tiny::Lid::open(args[1].as_ref())?;
    let most = args[2].parse::<f64>().map_err(|e| e.to_string())? * 16000.0;
    for path in &args[3..] {
        let sound: Vec<f32> = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).skip(8000).take(most as usize).collect();
        let start = std::time::Instant::now();
        let odds = lid.hear(&sound);
        let (at, p) = odds.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
        println!("{path}\t{}\t{p:.3}\t{:.3}", lid.languages()[at], start.elapsed().as_secs_f64());
    }
    Ok(())
}
