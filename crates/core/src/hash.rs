//! SHA-256 using CommonCrypto, which ships with macOS.
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

// Same layout as CC_SHA256_CTX in CommonCrypto/CommonDigest.h
#[repr(C)]
struct Ctx {
    count: [u32; 2],
    hash: [u32; 8],
    wbuf: [u32; 16],
}

extern "C" {
    fn CC_SHA256_Init(c: *mut Ctx) -> i32;
    fn CC_SHA256_Update(c: *mut Ctx, data: *const u8, len: u32) -> i32;
    fn CC_SHA256_Final(md: *mut u8, c: *mut Ctx) -> i32;
}

pub fn sha256(mut input: impl Read) -> io::Result<String> {
    let mut ctx = Ctx { count: [0; 2], hash: [0; 8], wbuf: [0; 16] };
    let mut buf = vec![0u8; 1 << 20];
    // SAFETY: ctx has the same layout as in the header, and the lengths passed match buf and out.
    unsafe { CC_SHA256_Init(&mut ctx) };
    loop {
        match input.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => unsafe {
                CC_SHA256_Update(&mut ctx, buf.as_ptr(), n as u32);
            },
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let mut out = [0u8; 32];
    unsafe { CC_SHA256_Final(out.as_mut_ptr(), &mut ctx) };
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn sha256_file(path: &Path) -> io::Result<String> {
    sha256(File::open(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_published_vectors() {
        assert_eq!(sha256(&b""[..]).unwrap(), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256(&b"abc"[..]).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let million = vec![b'a'; 1_000_000];
        assert_eq!(sha256(&million[..]).unwrap(), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }
}
