//! Reads only the needed part of a WAV made by afconvert (16 kHz, mono, 16-bit), so long videos use little memory.
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;

pub const RATE: usize = 16_000;

pub struct Wav { file: File, at: u64, len: usize }

fn bad(what: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, format!("bad audio file: {what}")) }

impl Wav {
    pub fn open(path: &Path) -> io::Result<Wav> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut head = [0u8; 12];
        file.read_exact_at(&mut head, 0)?;
        if &head[..4] != b"RIFF" || &head[8..] != b"WAVE" { return Err(bad("not a WAV file")); }
        let (mut at, mut format_ok) = (12, false);
        loop {
            let mut h = [0u8; 8];
            file.read_exact_at(&mut h, at)?;
            let len = u64::from(u32::from_le_bytes([h[4], h[5], h[6], h[7]]));
            at += 8;
            match &h[..4] {
                b"fmt " => {
                    let mut f = [0u8; 16];
                    file.read_exact_at(&mut f, at)?;
                    // Format 1 (or extensible), mono, 16000 Hz, 16-bit
                    format_ok = matches!(f[0], 1 | 0xfe) && f[2..4] == [1, 0] && f[4..8] == (RATE as u32).to_le_bytes() && f[14..16] == [16, 0];
                }
                b"data" if format_ok => return Ok(Wav { file, at, len: (len.min(size - at) / 2) as usize }),
                b"data" => return Err(bad("not 16 kHz mono")),
                _ => {}
            }
            at += len + len % 2;
        }
    }

    pub fn len(&self) -> usize { self.len }

    pub fn read(&self, from: usize, to: usize) -> io::Result<Vec<f32>> {
        let (to, from) = (to.min(self.len), from.min(to.min(self.len)));
        let mut bytes = vec![0u8; (to - from) * 2];
        self.file.read_exact_at(&mut bytes, self.at + from as u64 * 2)?;
        Ok(bytes.chunks_exact(2).map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parrot_core::files::Files;

    fn wav(channels: u8, rate: u32, extra: &[u8], samples: &[i16], claimed: u32) -> Vec<u8> {
        let mut b = b"RIFF\0\0\0\0WAVE".to_vec();
        b.extend(extra);
        b.extend(b"fmt \x10\0\0\0\x01\0");
        b.extend([channels, 0]);
        b.extend(rate.to_le_bytes());
        b.extend([0, 0, 0, 0, 2, 0, 16, 0]);
        b.extend(b"data");
        b.extend(claimed.to_le_bytes());
        b.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        b
    }

    #[test]
    fn reads_the_right_numbers_from_the_right_place() {
        let files = Files::open().unwrap();
        let files = Files::sandbox(files.data().parent().unwrap(), "wav").unwrap();
        let path = files.data().join("a.wav");
        let open = |bytes: Vec<u8>| { files.write(&path, &bytes).unwrap(); Wav::open(&path) };
        let samples = [0, 256, -16384, 32767, -32768];

        let w = open(wav(1, 16_000, b"FLLR\x03\0\0\0xxx\0", &samples, 10)).unwrap();
        assert_eq!(w.len(), 5);
        assert_eq!(w.read(1, 3).unwrap(), [256.0 / 32768.0, -0.5]);
        assert_eq!(w.read(4, 99).unwrap(), [-1.0]);
        assert!(w.read(9, 12).unwrap().is_empty());
        assert_eq!(open(wav(1, 16_000, b"", &samples, 9999)).unwrap().len(), 5, "잘린 파일은 있는 데까지만");
        assert!(open(wav(2, 16_000, b"", &samples, 10)).is_err());
        assert!(open(wav(1, 44_100, b"", &samples, 10)).is_err());
        assert!(open(b"RIFF".to_vec()).is_err() && open(vec![7; 64]).is_err());
    }
}
