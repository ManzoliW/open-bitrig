//! Pairing codes: `XXXX-XXXX-XXXX-XXXX`, base32. The first 8 characters
//! are a random 40-bit secret; the last 8 are the first 40 bits of the
//! node's certificate fingerprint, so the PC can tell the real node from a
//! machine in the middle before it sends the secret. See
//! docs/decisions/004-pairing-and-sync.md.

use std::time::Duration;

/// How long a code stays valid.
pub const CODE_TTL: Duration = Duration::from_secs(600);
/// Wrong secrets a code survives.
pub const MAX_TRIES: u32 = 5;

const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CodeError {
    #[error("a pairing code has 16 letters and digits, like ABCD-EFGH-IJKL-MNOP")]
    Format,
    #[error("cannot make a random code: {0}")]
    Random(String),
}

/// A code as the PC reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCode {
    /// The secret half, 8 base32 characters.
    pub secret: String,
    /// The fingerprint half, as 10 lowercase hex characters.
    pub fingerprint_prefix: String,
}

fn encode(bytes: [u8; 5]) -> String {
    let mut n = bytes.iter().fold(0u64, |acc, b| (acc << 8) | u64::from(*b));
    let mut out = [0u8; 8];
    for slot in out.iter_mut().rev() {
        *slot = ALPHABET[(n & 31) as usize];
        n >>= 5;
    }
    String::from_utf8(out.to_vec()).expect("ASCII")
}

fn decode(text: &str) -> Option<[u8; 5]> {
    let mut n = 0u64;
    for c in text.bytes() {
        let value = ALPHABET.iter().position(|a| *a == c)?;
        n = (n << 5) | value as u64;
    }
    let mut out = [0u8; 5];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = (n >> (8 * (4 - i))) as u8;
    }
    Some(out)
}

/// Makes a code for a node with this fingerprint; returns it with its
/// secret half.
pub fn make_code(fingerprint: &str) -> Result<(String, String), CodeError> {
    let mut secret = [0u8; 5];
    getrandom::fill(&mut secret).map_err(|e| CodeError::Random(e.to_string()))?;
    let mut fp = [0u8; 5];
    for (i, slot) in fp.iter_mut().enumerate() {
        *slot = u8::from_str_radix(fingerprint.get(2 * i..2 * i + 2).unwrap_or("00"), 16)
            .map_err(|_| CodeError::Format)?;
    }
    let secret = encode(secret);
    let whole = format!("{secret}{}", encode(fp));
    let code = whole
        .as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).expect("ASCII"))
        .collect::<Vec<_>>()
        .join("-");
    Ok((code, secret))
}

/// Reads a code as typed: case, dashes and spaces do not matter.
pub fn parse_code(code: &str) -> Result<ParsedCode, CodeError> {
    let clean: String = code
        .chars()
        .filter(|c| !matches!(c, '-' | ' '))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if clean.len() != 16 {
        return Err(CodeError::Format);
    }
    let (secret, fp) = clean.split_at(8);
    decode(secret).ok_or(CodeError::Format)?;
    let fp = decode(fp).ok_or(CodeError::Format)?;
    Ok(ParsedCode {
        secret: secret.to_owned(),
        fingerprint_prefix: fp.iter().map(|b| format!("{b:02x}")).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";

    #[test]
    fn code_round_trips() {
        let (code, secret) = make_code(FP).unwrap();
        assert_eq!(code.len(), 19);
        assert_eq!(code.matches('-').count(), 3);
        let parsed = parse_code(&code.to_lowercase().replace('-', " ")).unwrap();
        assert_eq!(parsed.secret, secret);
        assert_eq!(parsed.fingerprint_prefix, "a1b2c3d4e5");
        assert!(FP.starts_with(&parsed.fingerprint_prefix));
    }

    #[test]
    fn codes_differ() {
        assert_ne!(make_code(FP).unwrap().1, make_code(FP).unwrap().1);
    }

    #[test]
    fn bad_codes_are_refused() {
        for bad in [
            "",
            "ABCD-EFGH",
            "ABCD-EFGH-IJKL-MNO1",
            "ABCD-EFGH-IJKL-MNOPQ",
        ] {
            assert_eq!(parse_code(bad), Err(CodeError::Format), "{bad}");
        }
    }
}
