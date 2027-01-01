//! Checks that something was signed with our release key (ECDSA P-256, SHA-256), using macOS's Security framework.
//! The private key stays on the Mac that makes releases. See `./dev key`.
use std::ffi::c_void;

/// The public half of the release key, as hex. `./dev key` writes it.
pub const PUBLIC_KEY: &str = include_str!("../../../assets/update-key.pub");

type Ref = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFDataCreate(allocator: Ref, bytes: *const u8, length: isize) -> Ref;
    fn CFDictionaryCreate(allocator: Ref, keys: *const Ref, values: *const Ref, count: isize, on_keys: Ref, on_values: Ref) -> Ref;
    fn CFRelease(thing: Ref);
}

#[link(name = "Security", kind = "framework")]
extern "C" {
    static kSecAttrKeyType: Ref;
    static kSecAttrKeyTypeECSECPrimeRandom: Ref;
    static kSecAttrKeyClass: Ref;
    static kSecAttrKeyClassPublic: Ref;
    static kSecKeyAlgorithmECDSASignatureMessageX962SHA256: Ref;
    fn SecKeyCreateWithData(data: Ref, attributes: Ref, error: *mut Ref) -> Ref;
    fn SecKeyVerifySignature(key: Ref, algorithm: Ref, signed: Ref, signature: Ref, error: *mut Ref) -> u8;
}

/// A CoreFoundation object that is released when dropped.
struct Owned(Ref);
impl Owned {
    fn new(thing: Ref) -> Option<Owned> { (!thing.is_null()).then(|| Owned(thing)) }
    // SAFETY: CFDataCreate copies the bytes
    fn data(bytes: &[u8]) -> Option<Owned> { Owned::new(unsafe { CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize) }) }
}
impl Drop for Owned {
    // SAFETY: holds the only reference we own, and it is never null
    fn drop(&mut self) { unsafe { CFRelease(self.0) } }
}

pub fn to_hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }

pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim().as_bytes();
    if !text.len().is_multiple_of(2) || !text.iter().all(u8::is_ascii_hexdigit) { return None; }
    text.chunks(2).map(|two| u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok()).collect()
}

/// Whether `signature` is the signature of `text` by `key`, both given as hex. Anything malformed is a no.
pub fn is_signed(text: &[u8], signature: &str, key: &str) -> bool {
    let check = || {
        let (text, signature, key) = (Owned::data(text)?, Owned::data(&from_hex(signature)?)?, Owned::data(&from_hex(key)?)?);
        // SAFETY: every object is alive for the whole call, and null means we don't want the error
        unsafe {
            let (names, values) = ([kSecAttrKeyType, kSecAttrKeyClass], [kSecAttrKeyTypeECSECPrimeRandom, kSecAttrKeyClassPublic]);
            let kind = Owned::new(CFDictionaryCreate(std::ptr::null(), names.as_ptr(), values.as_ptr(), 2, &raw const kCFTypeDictionaryKeyCallBacks, &raw const kCFTypeDictionaryValueCallBacks))?;
            let key = Owned::new(SecKeyCreateWithData(key.0, kind.0, std::ptr::null_mut()))?;
            Some(SecKeyVerifySignature(key.0, kSecKeyAlgorithmECDSASignatureMessageX962SHA256, text.0, signature.0, std::ptr::null_mut()) != 0)
        }
    };
    check().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with openssl for this test only
    const KEY: &str = "04a82f61146ef12729e331535a11b3ef1fb78e4e96532a17640a85885d02005e75b6132f8435934c3c566a29c68f8ae3632a6f84c808eecadaf956a5ee94626fad";
    const SIGNATURE: &str = "304402204f083849726539011fe3dbaa35f34cc42f3de276bd8a8ee915b5a55d4acca597022009deff2c19e3ac751745e3aebdc2f5e0c67b7dda0d474794e259c2c6f6df3f12";

    #[test]
    fn accepts_only_what_the_key_signed() {
        assert!(is_signed(b"parrot 1.2.3", SIGNATURE, KEY));
        assert!(!is_signed(b"parrot 1.2.4", SIGNATURE, KEY));
        assert!(!is_signed(b"parrot 1.2.3", SIGNATURE, PUBLIC_KEY));
        for bad in ["", "zz", "00", &SIGNATURE[2..], "가나"] { assert!(!is_signed(b"parrot 1.2.3", bad, KEY)); assert!(!is_signed(b"parrot 1.2.3", SIGNATURE, bad)); }
    }
}
