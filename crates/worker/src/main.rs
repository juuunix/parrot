//! The worker. Takes requests from the app and the AI tool, keeps the queue and transcribes YouTube videos one at a time. Not meant to be started by hand.
//!   parrot-worker serve    waits for requests; exits at once if one is already running
//!   parrot-worker listen   only runs the transcription; started by the worker
mod child;
mod chunks;
mod fail;
mod hub;
mod jobs;
mod library;
mod listen;
mod script;
mod search;
mod server;
mod setup;
mod spoken;
mod text;
mod tool;
mod wav;
mod whisper;
mod work;
mod youtube;

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["serve"] => server::serve().map_err(|e| e.to_string()),
        ["plan", wav, vad, lid] => listen::plan(Path::new(wav), Path::new(vad), Path::new(lid)),
        ["listen", wav, vad, order] => listen::child(Path::new(wav), Path::new(vad), order),
        _ => Err("Parrot starts this program by itself. Use the parrot command instead.".into()),
    };
    match done { Ok(()) => ExitCode::SUCCESS, Err(e) => { eprintln!("{e}"); ExitCode::FAILURE } }
}
