//! Log files with one JSON object per line.
use crate::files::Files;
use crate::json::{obj, Json};
use crate::time;
use std::io::{self, Read, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level { Debug, Info, Warn, Error }

impl Level {
    fn name(self) -> &'static str {
        match self { Level::Debug => "DEBUG", Level::Info => "INFO", Level::Warn => "WARN", Level::Error => "ERROR" }
    }
}

/// Groups the log lines that come from one request (UUID v4)
pub fn request_id() -> io::Result<String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let h: String = b.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]))
}

#[derive(Clone)]
pub struct Log { files: Files }

impl Log {
    pub fn new(files: Files) -> Log { Log { files } }

    /// A failed log write never stops the work. It is reported on stderr instead.
    pub fn write(&self, level: Level, kind: &str, request_id: &str, record: Json) {
        let time = time::iso_utc(time::now_millis());
        let path = self.files.data().join("logs").join(format!("{}.jsonl", &time[..10]));
        let line = obj([("time", time.into()), ("level", level.name().into()), ("type", kind.into()), ("requestId", request_id.into()), ("record", record)]);
        let done = self.files.create_dir(&self.files.data().join("logs"))
            .and_then(|_| self.files.append(&path))
            // One write call, so lines from several programs don't mix
            .and_then(|mut f| f.write_all(format!("{line}\n").as_bytes()));
        if let Err(e) = done { eprintln!("couldn’t write the log: {e}"); }
    }
}

#[cfg(all(test, not(feature = "installed")))]
mod tests {
    use super::*;

    #[test]
    fn one_json_per_line_with_fixed_keys() {
        let files = crate::files::tests::fresh("log");
        let log = Log::new(files.clone());
        let id = request_id().unwrap();
        assert_ne!(id, request_id().unwrap());
        std::thread::scope(|s| for n in 0..8 {
            let (log, id) = (&log, &id);
            s.spawn(move || for i in 0..50 { log.write(Level::Info, "job.added", id, obj([("n", (n * 50 + i).into()), ("글", "줄\n바꿈".into())])); });
        });
        let dir = files.data().join("logs");
        let text: String = std::fs::read_dir(dir).unwrap().map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect();
        assert_eq!(text.lines().count(), 400);
        for line in text.lines() {
            let Json::Obj(items) = Json::parse(line).unwrap() else { panic!() };
            assert_eq!(items.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["time", "level", "type", "requestId", "record"]);
        }
    }
}
