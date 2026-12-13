//! Binary frames: a 16-byte header followed by the payload (a file chunk or
//! one screen image: a JPEG from an iOS simulator, a PNG from Android).
//!
//! Header layout, all integers big-endian:
//!
//! | Bytes | Field     | Meaning                                   |
//! |-------|-----------|-------------------------------------------|
//! | 0     | version   | [`FRAME_VERSION`]                         |
//! | 1     | kind      | [`FrameKind`]                             |
//! | 2..4  | reserved  | zero                                      |
//! | 4..8  | stream id | the job or stream the frame belongs to    |
//! | 8..16 | sequence  | position in that stream, starting at 0    |

/// Size of the frame header in bytes.
pub const HEADER_LEN: usize = 16;

/// Current header format version.
pub const FRAME_VERSION: u8 = 1;

/// What a binary frame carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameKind {
    /// A chunk of a file being synced (`sync.put`).
    FileChunk = 1,
    /// One image of a simulator or Android screen (`sim.frame`): a JPEG or
    /// a PNG, told apart by its first bytes.
    SimFrame = 2,
}

impl TryFrom<u8> for FrameKind {
    type Error = FrameError;
    fn try_from(value: u8) -> Result<Self, FrameError> {
        match value {
            1 => Ok(FrameKind::FileChunk),
            2 => Ok(FrameKind::SimFrame),
            other => Err(FrameError::UnknownKind(other)),
        }
    }
}

/// Decoded frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub kind: FrameKind,
    pub stream_id: u32,
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("frame is {0} bytes, shorter than the {HEADER_LEN}-byte header")]
    TooShort(usize),
    #[error("unsupported frame version {0}")]
    UnsupportedVersion(u8),
    #[error("unknown frame kind {0}")]
    UnknownKind(u8),
    #[error("reserved header bytes are not zero")]
    ReservedNotZero,
}

impl FrameHeader {
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0] = FRAME_VERSION;
        out[1] = self.kind as u8;
        out[4..8].copy_from_slice(&self.stream_id.to_be_bytes());
        out[8..16].copy_from_slice(&self.sequence.to_be_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, FrameError> {
        let header: &[u8; HEADER_LEN] = bytes
            .get(..HEADER_LEN)
            .and_then(|h| h.try_into().ok())
            .ok_or(FrameError::TooShort(bytes.len()))?;
        if header[0] != FRAME_VERSION {
            return Err(FrameError::UnsupportedVersion(header[0]));
        }
        let kind = FrameKind::try_from(header[1])?;
        if header[2..4] != [0, 0] {
            return Err(FrameError::ReservedNotZero);
        }
        let stream_id = u32::from_be_bytes(header[4..8].try_into().expect("4 bytes"));
        let sequence = u64::from_be_bytes(header[8..16].try_into().expect("8 bytes"));
        Ok(Self {
            kind,
            stream_id,
            sequence,
        })
    }
}

/// Builds a full frame: header then payload.
pub fn encode_frame(header: &FrameHeader, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&header.encode());
    out.extend_from_slice(payload);
    out
}

/// Splits a full frame into its header and payload.
pub fn decode_frame(bytes: &[u8]) -> Result<(FrameHeader, &[u8]), FrameError> {
    let header = FrameHeader::decode(bytes)?;
    Ok((header, &bytes[HEADER_LEN..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: FrameHeader = FrameHeader {
        kind: FrameKind::SimFrame,
        stream_id: 0x0102_0304,
        sequence: 0x1122_3344_5566_7788,
    };

    #[test]
    fn header_layout_is_fixed() {
        assert_eq!(
            HEADER.encode(),
            [
                1, 2, 0, 0, 0x01, 0x02, 0x03, 0x04, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88
            ]
        );
    }

    #[test]
    fn frame_round_trips() {
        let frame = encode_frame(&HEADER, b"jpeg bytes");
        let (header, payload) = decode_frame(&frame).unwrap();
        assert_eq!(header, HEADER);
        assert_eq!(payload, b"jpeg bytes");
    }

    #[test]
    fn empty_payload_is_allowed() {
        let frame = encode_frame(&HEADER, &[]);
        assert_eq!(decode_frame(&frame).unwrap().1, b"");
    }

    #[test]
    fn bad_headers_are_rejected() {
        assert_eq!(decode_frame(&[1; 15]), Err(FrameError::TooShort(15)));

        let mut bytes = HEADER.encode();
        bytes[0] = 9;
        assert_eq!(
            FrameHeader::decode(&bytes),
            Err(FrameError::UnsupportedVersion(9))
        );

        let mut bytes = HEADER.encode();
        bytes[1] = 0;
        assert_eq!(FrameHeader::decode(&bytes), Err(FrameError::UnknownKind(0)));

        let mut bytes = HEADER.encode();
        bytes[3] = 1;
        assert_eq!(
            FrameHeader::decode(&bytes),
            Err(FrameError::ReservedNotZero)
        );
    }
}
