use crate::error::{MeshError, MeshResult};
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::io::{Read, Write};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const WIRE_PROTOCOL_VERSION: u8 = 0x2;
pub const FRAME_HEADER_LEN: usize = 8;

/// Frame flags (1 byte).
pub mod frame_flags {
    pub const NONE: u8 = 0x00;
    pub const COMPRESSED_DEFLATE: u8 = 0x01;
    pub const COMPRESSED_ZSTD: u8 = 0x02;
    pub const END_OF_MESSAGE: u8 = 0x04;
    pub const PRIORITY_URGENT: u8 = 0x08;
}

/// Well-known frame types grouped by channel high byte (`0x01` ctrl, `0x02` rpc, `0x03` tunnel, `0x04` media).
pub mod frame_types {
    // keel/ctrl/1 (0x0100..0x016F)
    pub const CTRL_AUTH: u16 = 0x0100;
    pub const CTRL_HEARTBEAT: u16 = 0x0110;
    pub const CTRL_GOSSIP: u16 = 0x0120;
    pub const CTRL_CAPABILITY: u16 = 0x0130;
    pub const CTRL_LEASE: u16 = 0x0140;
    pub const CTRL_SYNC_STREAM: u16 = 0x0150;
    pub const CTRL_CONSENT: u16 = 0x0160;

    // keel/rpc/1 (0x0201..0x0220)
    pub const RPC_FRAME: u16 = 0x0201;
    pub const RPC_INPUT_CONTROL: u16 = 0x0220;

    // keel/tunnel/1 (0x0301..0x0311)
    pub const TUNNEL_TCP_OPEN: u16 = 0x0301;
    pub const TUNNEL_TCP_ACK: u16 = 0x0302;
    pub const TUNNEL_TRANSFER_OPEN: u16 = 0x0310;
    pub const TUNNEL_TRANSFER_ACK: u16 = 0x0311;
    pub const TUNNEL_TRANSFER_CHUNK: u16 = 0x0312;

    // keel/media/1 (0x0401..0x040F)
    pub const MEDIA_CONTROL: u16 = 0x0401;
    pub const MEDIA_IDR_HEADER: u16 = 0x0402;
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameCodec {
    Postcard = 0x0,
    JsonUtf8 = 0x1,
    RawBytes = 0x2,
}

impl FrameCodec {
    pub fn from_nibble(n: u8) -> MeshResult<Self> {
        match n & 0x0F {
            0x0 => Ok(Self::Postcard),
            0x1 => Ok(Self::JsonUtf8),
            0x2 => Ok(Self::RawBytes),
            other => Err(MeshError::ProtocolViolation(format!(
                "unknown frame codec nibble 0x{other:x}"
            ))),
        }
    }
}

/// Fixed 8-byte big-endian wire frame header (Protocol Spec §5.2):
/// - byte 0: `version (4b = 0x2) | codec (4b)`
/// - byte 1: `flags`
/// - bytes 2..4: `frame_type (u16 BE)` (high byte identifies channel domain)
/// - bytes 4..8: `payload_len (u32 BE)`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshFrameHeader {
    pub version: u8,
    pub codec: FrameCodec,
    pub flags: u8,
    pub frame_type: u16,
    pub payload_len: u32,
}

impl MeshFrameHeader {
    pub fn new(codec: FrameCodec, flags: u8, frame_type: u16, payload_len: u32) -> Self {
        Self {
            version: WIRE_PROTOCOL_VERSION,
            codec,
            flags,
            frame_type,
            payload_len,
        }
    }

    pub fn channel_prefix(&self) -> u8 {
        (self.frame_type >> 8) as u8
    }

    pub fn is_deflate_compressed(&self) -> bool {
        (self.flags & frame_flags::COMPRESSED_DEFLATE) != 0
    }

    pub fn encode(&self) -> [u8; FRAME_HEADER_LEN] {
        let ver_cod = ((self.version & 0x0F) << 4) | ((self.codec as u8) & 0x0F);
        let ft = self.frame_type.to_be_bytes();
        let len = self.payload_len.to_be_bytes();
        [ver_cod, self.flags, ft[0], ft[1], len[0], len[1], len[2], len[3]]
    }

    pub fn decode(buf: [u8; FRAME_HEADER_LEN]) -> MeshResult<Self> {
        let version = (buf[0] >> 4) & 0x0F;
        if version != WIRE_PROTOCOL_VERSION {
            return Err(MeshError::UnsupportedVersion(version));
        }
        let codec = FrameCodec::from_nibble(buf[0] & 0x0F)?;
        let flags = buf[1];
        let frame_type = u16::from_be_bytes([buf[2], buf[3]]);
        let payload_len = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
        Ok(Self {
            version,
            codec,
            flags,
            frame_type,
            payload_len,
        })
    }
}

/// Pure-Rust Deflate compression (`flate2` + `miniz_oxide`).
pub fn compress_deflate(input: &[u8]) -> MeshResult<Vec<u8>> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(input)?;
    encoder.finish().map_err(MeshError::Io)
}

/// Bounded pure-Rust Deflate decompression guarding strictly against decompression bombs.
/// Reads at most `max_decompressed_bytes + 1` bytes before aborting with `DecompressLimitExceeded`.
pub fn decompress_deflate_bounded(
    compressed: &[u8],
    max_decompressed_bytes: usize,
) -> MeshResult<Vec<u8>> {
    let decoder = DeflateDecoder::new(compressed);
    let cap = max_decompressed_bytes.saturating_add(1) as u64;
    let mut limited = decoder.take(cap);
    let mut out = Vec::with_capacity(compressed.len().min(max_decompressed_bytes));
    limited
        .read_to_end(&mut out)
        .map_err(|e| MeshError::ProtocolViolation(format!("deflate decode failed: {e}")))?;
    if out.len() > max_decompressed_bytes {
        return Err(MeshError::DecompressLimitExceeded {
            limit: max_decompressed_bytes,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct DecodedFrame {
    pub header: MeshFrameHeader,
    pub payload: Vec<u8>,
}

/// Writes an 8-byte framed payload asynchronously. If `flags` sets `COMPRESSED_DEFLATE`,
/// compresses `payload` before writing.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    codec: FrameCodec,
    flags: u8,
    frame_type: u16,
    payload: &[u8],
    max_frame_bytes: usize,
) -> MeshResult<()> {
    if (flags & frame_flags::COMPRESSED_ZSTD) != 0 {
        return Err(MeshError::ProtocolViolation(
            "zstd compression is not enabled in pure-Rust profile".to_string(),
        ));
    }

    let wire_bytes: std::borrow::Cow<'_, [u8]> = if (flags & frame_flags::COMPRESSED_DEFLATE) != 0 {
        std::borrow::Cow::Owned(compress_deflate(payload)?)
    } else {
        std::borrow::Cow::Borrowed(payload)
    };

    if wire_bytes.len() > max_frame_bytes {
        return Err(MeshError::FrameTooLarge {
            size: wire_bytes.len(),
            limit: max_frame_bytes,
        });
    }

    let header = MeshFrameHeader::new(codec, flags, frame_type, wire_bytes.len() as u32);
    writer.write_all(&header.encode()).await?;
    writer.write_all(&wire_bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Reads an 8-byte framed payload asynchronously, enforcing `max_frame_bytes` BEFORE allocation
/// and applying the bounded Deflate decompression guard when `COMPRESSED_DEFLATE` is set.
pub async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> MeshResult<DecodedFrame> {
    let mut hdr_buf = [0u8; FRAME_HEADER_LEN];
    reader.read_exact(&mut hdr_buf).await?;
    let header = MeshFrameHeader::decode(hdr_buf)?;

    let wire_len = header.payload_len as usize;
    if wire_len > max_frame_bytes {
        return Err(MeshError::FrameTooLarge {
            size: wire_len,
            limit: max_frame_bytes,
        });
    }

    let mut raw = vec![0u8; wire_len];
    if wire_len > 0 {
        reader.read_exact(&mut raw).await?;
    }

    if (header.flags & frame_flags::COMPRESSED_ZSTD) != 0 {
        return Err(MeshError::ProtocolViolation(
            "unexpected zstd flag without negotiation".to_string(),
        ));
    }

    let payload = if header.is_deflate_compressed() {
        decompress_deflate_bounded(&raw, max_frame_bytes)?
    } else {
        raw
    };

    Ok(DecodedFrame { header, payload })
}

pub async fn write_postcard_frame<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    frame_type: u16,
    value: &T,
    flags: u8,
    max_frame_bytes: usize,
) -> MeshResult<()> {
    let encoded = postcard::to_stdvec(value)
        .map_err(|e| MeshError::Serialization(format!("postcard encode: {e}")))?;
    write_frame(
        writer,
        FrameCodec::Postcard,
        flags,
        frame_type,
        &encoded,
        max_frame_bytes,
    )
    .await
}

pub async fn read_postcard_frame<R: AsyncRead + Unpin, T: DeserializeOwned>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> MeshResult<(MeshFrameHeader, T)> {
    let frame = read_frame(reader, max_frame_bytes).await?;
    if frame.header.codec != FrameCodec::Postcard {
        return Err(MeshError::ProtocolViolation(format!(
            "expected Postcard codec, got {:?}",
            frame.header.codec
        )));
    }
    let decoded = postcard::from_bytes(&frame.payload)
        .map_err(|e| MeshError::Serialization(format!("postcard decode: {e}")))?;
    Ok((frame.header, decoded))
}

pub async fn write_json_frame<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    frame_type: u16,
    value: &T,
    flags: u8,
    max_frame_bytes: usize,
) -> MeshResult<()> {
    let encoded = serde_json::to_vec(value)
        .map_err(|e| MeshError::Serialization(format!("json encode: {e}")))?;
    write_frame(
        writer,
        FrameCodec::JsonUtf8,
        flags,
        frame_type,
        &encoded,
        max_frame_bytes,
    )
    .await
}

pub async fn read_json_frame<R: AsyncRead + Unpin, T: DeserializeOwned>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> MeshResult<(MeshFrameHeader, T)> {
    let frame = read_frame(reader, max_frame_bytes).await?;
    if frame.header.codec != FrameCodec::JsonUtf8 {
        return Err(MeshError::ProtocolViolation(format!(
            "expected JsonUtf8 codec, got {:?}",
            frame.header.codec
        )));
    }
    let decoded = serde_json::from_slice(&frame.payload)
        .map_err(|e| MeshError::Serialization(format!("json decode: {e}")))?;
    Ok((frame.header, decoded))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn header_roundtrip_is_exact_8_bytes() {
        let hdr = MeshFrameHeader::new(
            FrameCodec::Postcard,
            frame_flags::COMPRESSED_DEFLATE | frame_flags::PRIORITY_URGENT,
            frame_types::CTRL_AUTH,
            1024,
        );
        let raw = hdr.encode();
        assert_eq!(raw.len(), 8);
        assert_eq!(MeshFrameHeader::decode(raw).unwrap(), hdr);
        assert_eq!(hdr.channel_prefix(), 0x01);
    }

    #[test]
    fn deflate_decompression_bomb_rejected_before_oom() {
        // 512 KiB of zeros compresses to < 1 KiB, simulating a classic deflate bomb
        let bomb_plain = vec![0u8; 512 * 1024];
        let compressed = compress_deflate(&bomb_plain).unwrap();
        assert!(compressed.len() < 4096);

        // Allowed when limit is sufficient
        let ok = decompress_deflate_bounded(&compressed, 512 * 1024).unwrap();
        assert_eq!(ok.len(), bomb_plain.len());

        // Strictly rejected when expanded output exceeds max_decompressed_bytes
        let err = decompress_deflate_bounded(&compressed, 8 * 1024).unwrap_err();
        assert!(matches!(err, MeshError::DecompressLimitExceeded { limit: 8192 }));
    }

    #[tokio::test]
    async fn async_frame_roundtrip_and_length_guard() {
        let mut buf = Vec::new();
        let payload = serde_json::json!({"hello": "keel-mesh", "seq": 42});
        write_json_frame(
            &mut buf,
            frame_types::RPC_FRAME,
            &payload,
            frame_flags::COMPRESSED_DEFLATE,
            64 * 1024,
        )
        .await
        .unwrap();

        let mut cursor = Cursor::new(buf.clone());
        let (hdr, decoded): (_, serde_json::Value) =
            read_json_frame(&mut cursor, 64 * 1024).await.unwrap();
        assert_eq!(hdr.frame_type, frame_types::RPC_FRAME);
        assert_eq!(decoded, payload);

        // Enforce pre-allocation max_frame_bytes limit
        let mut cursor_small = Cursor::new(buf);
        let err = read_frame(&mut cursor_small, 4).await.unwrap_err();
        assert!(matches!(err, MeshError::FrameTooLarge { .. }));
    }
}
