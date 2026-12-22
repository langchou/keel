use crate::alpn::MAX_MEDIA_CTRL_FRAME_BYTES;
use crate::error::{MeshCloseCode, MeshError, MeshResult};
use crate::telemetry::PathKind;
use crate::wire::{frame_flags, frame_types, read_frame, write_frame, write_postcard_frame, FrameCodec};
use bytes::{Bytes, BytesMut};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub const MEDIA_DATAGRAM_HEADER_LEN: usize = 16;
pub const MEDIA_DATAGRAM_VERSION: u8 = 2;
pub const DEFAULT_MAX_DATAGRAM_MTU: usize = 1200;
/// Spec §5.6: XOR-FEC group size K = 6 data shards -> 1 parity shard when loss is in 1%..=5%.
pub const FEC_GROUP_SIZE_K: usize = 6;
pub const FEC_MIN_LOSS_PERMILLE: u16 = 10;
pub const FEC_MAX_LOSS_PERMILLE: u16 = 50;
pub const FEC_SHARD_META_LEN: usize = 4; // block_start_frag_idx (u16 BE) + block_data_count (u16 BE)
pub const DEFAULT_PLI_THROTTLE_MS: u64 = 250;
pub const DEFAULT_MAX_PFRAME_AGE_MS: u64 = 50;
pub const MAX_IDR_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub const PRI_MEDIA_CONTROL: i32 = 100;
pub const PRI_MEDIA_IDR: i32 = 60;

/// Bit flags in the low 4 bits of byte 0 of `MediaDatagramHeader`.
pub mod media_flags {
    pub const NONE: u8 = 0x0;
    pub const KEYFRAME_HINT: u8 = 0x1;
    pub const END_OF_FRAME: u8 = 0x2;
    pub const DISCARDABLE: u8 = 0x4;
    pub const FEC_PROTECTED: u8 = 0x8;
}

/// 2-bit track discriminator for RFC 9221 `keel/media/1` unreliable datagrams.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaTrack {
    VideoDelta = 0b00,
    AudioOpus = 0b01,
    HardwareCursor = 0b10,
    FecParity = 0b11,
}

impl MediaTrack {
    pub fn from_bits(bits: u8) -> Self {
        match bits & 0b11 {
            0b00 => Self::VideoDelta,
            0b01 => Self::AudioOpus,
            0b10 => Self::HardwareCursor,
            _ => Self::FecParity,
        }
    }
}

/// Fixed 16-byte zero-allocation binary header for `keel/media/1` QUIC Datagrams (Spec §5.6):
/// ```text
/// byte 0:     ver(2b=2) | trk(2b) | flags(4b)
/// byte 1:     session_id (u8)
/// bytes 2..6: frame_id (u32 BE)
/// bytes 6..8: frag_idx (u16 BE)
/// bytes 8..10: frag_count (u16 BE)
/// bytes 10..12: dep_frame_id_delta (u16 BE)
/// bytes 12..16: capture_ts_us (u32 BE)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaDatagramHeader {
    pub version: u8,
    pub track: MediaTrack,
    pub flags: u8,
    pub session_id: u8,
    pub frame_id: u32,
    pub frag_idx: u16,
    pub frag_count: u16,
    pub dep_frame_id_delta: u16,
    pub capture_ts_us: u32,
}

impl MediaDatagramHeader {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        track: MediaTrack,
        flags: u8,
        session_id: u8,
        frame_id: u32,
        frag_idx: u16,
        frag_count: u16,
        dep_frame_id_delta: u16,
        capture_ts_us: u32,
    ) -> Self {
        Self {
            version: MEDIA_DATAGRAM_VERSION,
            track,
            flags: flags & 0x0F,
            session_id,
            frame_id,
            frag_idx,
            frag_count,
            dep_frame_id_delta,
            capture_ts_us,
        }
    }

    pub fn encode(&self) -> [u8; MEDIA_DATAGRAM_HEADER_LEN] {
        let mut out = [0u8; MEDIA_DATAGRAM_HEADER_LEN];
        out[0] = ((self.version & 0x03) << 6)
            | (((self.track as u8) & 0x03) << 4)
            | (self.flags & 0x0F);
        out[1] = self.session_id;
        out[2..6].copy_from_slice(&self.frame_id.to_be_bytes());
        out[6..8].copy_from_slice(&self.frag_idx.to_be_bytes());
        out[8..10].copy_from_slice(&self.frag_count.to_be_bytes());
        out[10..12].copy_from_slice(&self.dep_frame_id_delta.to_be_bytes());
        out[12..16].copy_from_slice(&self.capture_ts_us.to_be_bytes());
        out
    }

    pub fn decode(buf: &[u8]) -> MeshResult<Self> {
        if buf.len() < MEDIA_DATAGRAM_HEADER_LEN {
            return Err(MeshError::Media(format!(
                "datagram too short: {} < {MEDIA_DATAGRAM_HEADER_LEN}",
                buf.len()
            )));
        }
        let version = (buf[0] >> 6) & 0x03;
        if version != MEDIA_DATAGRAM_VERSION {
            return Err(MeshError::UnsupportedVersion(version));
        }
        let track = MediaTrack::from_bits((buf[0] >> 4) & 0x03);
        let flags = buf[0] & 0x0F;
        let session_id = buf[1];
        let frame_id = u32::from_be_bytes([buf[2], buf[3], buf[4], buf[5]]);
        let frag_idx = u16::from_be_bytes([buf[6], buf[7]]);
        let frag_count = u16::from_be_bytes([buf[8], buf[9]]);
        let dep_frame_id_delta = u16::from_be_bytes([buf[10], buf[11]]);
        let capture_ts_us = u32::from_be_bytes([buf[12], buf[13], buf[14], buf[15]]);
        Ok(Self {
            version,
            track,
            flags,
            session_id,
            frame_id,
            frag_idx,
            frag_count,
            dep_frame_id_delta,
            capture_ts_us,
        })
    }

    pub fn pack_datagram(&self, payload: &[u8]) -> Bytes {
        let mut buf = BytesMut::with_capacity(MEDIA_DATAGRAM_HEADER_LEN + payload.len());
        buf.extend_from_slice(&self.encode());
        buf.extend_from_slice(payload);
        buf.freeze()
    }

    pub fn unpack_datagram(raw: &[u8]) -> MeshResult<(Self, &[u8])> {
        let header = Self::decode(raw)?;
        Ok((header, &raw[MEDIA_DATAGRAM_HEADER_LEN..]))
    }
}

/// Compact 120Hz hardware cursor payload carried on `MediaTrack::HardwareCursor` datagrams.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorDatagramPayload {
    pub display_id: u32,
    pub x_norm: u16,
    pub y_norm: u16,
    pub visible: bool,
    pub shape_hash: [u8; 8],
}

/// Video codec identifier for `keel/media/1` negotiation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
    /// Native single-frame JPEG stream (zero external encoder dependency on macOS/fallback paths).
    Jpeg,
}

/// Reliable Bi-Stream #0 (`PRI +100`) control signaling frames on `keel/media/1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaControlFrame {
    Offer {
        grant_id: [u8; 16],
        session_id: u8,
        supported_codecs: Vec<VideoCodec>,
        max_width: u16,
        max_height: u16,
        max_fps: u16,
        enable_audio: bool,
    },
    Answer {
        session_id: u8,
        accepted: bool,
        selected_codec: Option<VideoCodec>,
        width: u16,
        height: u16,
        target_fps: u16,
        error: Option<String>,
    },
    SpsPpsConfig {
        session_id: u8,
        codec: VideoCodec,
        parameter_sets: Vec<u8>,
    },
    /// Picture Loss Indication (throttled >= 250ms by receiver).
    KeyframeRequest {
        session_id: u8,
        last_decoded_frame_id: u32,
    },
    /// Receiver Estimated Maximum Bitrate & loss/jitter telemetry (every 100ms).
    ReceiverFeedback {
        session_id: u8,
        loss_permille: u16,
        jitter_us: u32,
        one_way_delay_grad_us: i32,
        decode_queue_depth: u16,
        estimated_max_bps: u64,
    },
    SessionClose {
        session_id: u8,
        reason: String,
    },
}

/// Header prepended to short-lived Uni-Stream IDR keyframes (`PRI +60`, superseded via `0x4B31`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdrFrameHeader {
    pub session_id: u8,
    pub frame_id: u32,
    pub codec: VideoCodec,
    pub width: u16,
    pub height: u16,
    pub capture_ts_us: u32,
    pub byte_len: u32,
}

/// Adaptive Bitrate (ABR) operating envelope by transport path tier (Spec §5.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbrEnvelope {
    pub min_bps: u64,
    pub max_bps: u64,
    pub max_fps: u16,
}

impl AbrEnvelope {
    pub const fn for_path(path: PathKind) -> Self {
        match path {
            PathKind::SshDirect | PathKind::LanDirect => Self {
                min_bps: 2_000_000,
                max_bps: 40_000_000,
                max_fps: 60,
            },
            PathKind::WanDirect => Self {
                min_bps: 1_000_000,
                max_bps: 12_000_000,
                max_fps: 60,
            },
            PathKind::PrivateRelay => Self {
                min_bps: 800_000,
                max_bps: 6_000_000,
                max_fps: 30,
            },
            PathKind::PublicRelay | PathKind::Offline => Self {
                min_bps: 400_000,
                max_bps: 2_500_000,
                max_fps: 24,
            },
        }
    }
}

/// Computes the maximum single-datagram media payload size for a QUIC connection (`<= 1184` bytes).
pub fn max_media_fragment_payload(conn: &Connection) -> usize {
    let mtu = conn
        .max_datagram_size()
        .unwrap_or(1180)
        .min(DEFAULT_MAX_DATAGRAM_MTU);
    mtu.saturating_sub(MEDIA_DATAGRAM_HEADER_LEN)
}

/// Sends a single `keel/media/1` RFC 9221 datagram with its 16-byte header.
pub fn send_media_datagram(
    conn: &Connection,
    header: &MediaDatagramHeader,
    payload: &[u8],
) -> MeshResult<()> {
    let max_payload = max_media_fragment_payload(conn);
    if payload.len() > max_payload {
        return Err(MeshError::Media(format!(
            "fragment payload {} exceeds max datagram payload {max_payload}",
            payload.len()
        )));
    }
    let packet = header.pack_datagram(payload);
    conn.send_datagram(packet)
        .map_err(|e| MeshError::Media(format!("send_datagram failed: {e}")))
}

/// Computes single-parity XOR-FEC shard across `K` equal-length (or zero-padded) data fragments.
pub fn xor_fec_compute(shards: &[&[u8]]) -> Vec<u8> {
    let max_len = shards.iter().map(|s| s.len()).max().unwrap_or(0);
    let mut parity = vec![0u8; max_len];
    for shard in shards {
        for (p, &b) in parity.iter_mut().zip(shard.iter()) {
            *p ^= b;
        }
    }
    parity
}

/// Recovers a single missing shard from `K - 1` received shards plus the XOR parity shard.
pub fn xor_fec_recover(present_shards: &[&[u8]], parity: &[u8]) -> Vec<u8> {
    let mut recovered = parity.to_vec();
    for shard in present_shards {
        for (r, &b) in recovered.iter_mut().zip(shard.iter()) {
            *r ^= b;
        }
    }
    recovered
}

/// Returns whether adaptive XOR-FEC should be enabled for the observed packet loss rate (`1%..=5%`).
pub const fn should_enable_xor_fec(loss_permille: u16) -> bool {
    loss_permille >= FEC_MIN_LOSS_PERMILLE && loss_permille <= FEC_MAX_LOSS_PERMILLE
}

/// Adaptive reassembly deadline per Spec §5.6: `(2 * rtt_ms + 25ms).clamp(35ms, 80ms)`.
pub const fn reassembly_deadline_ms(rtt_ms: u64) -> u64 {
    let raw = rtt_ms.saturating_mul(2).saturating_add(25);
    if raw < 35 {
        35
    } else if raw > 80 {
        80
    } else {
        raw
    }
}

/// Edge early-drop predicate (Spec §5.6): drops discardable non-reference P-frames when age exceeds
/// `DEFAULT_MAX_PFRAME_AGE_MS` (50ms) or QUIC datagram send buffer space is insufficient.
pub const fn should_early_drop_pframe(
    frame_age_ms: u64,
    send_buffer_space: usize,
    payload_len: usize,
    discardable: bool,
) -> bool {
    if !discardable {
        return false;
    }
    frame_age_ms > DEFAULT_MAX_PFRAME_AGE_MS || send_buffer_space < payload_len + MEDIA_DATAGRAM_HEADER_LEN
}

/// Encodes a compact 120Hz hardware cursor datagram decoupled from video frame decode queues.
pub fn pack_cursor_datagram(
    session_id: u8,
    frame_id: u32,
    capture_ts_us: u32,
    cursor: &CursorDatagramPayload,
) -> MeshResult<Bytes> {
    let payload = postcard::to_stdvec(cursor)
        .map_err(|e| MeshError::Media(format!("encode cursor datagram: {e}")))?;
    let header = MediaDatagramHeader::new(
        MediaTrack::HardwareCursor,
        media_flags::END_OF_FRAME | media_flags::DISCARDABLE,
        session_id,
        frame_id,
        0,
        1,
        0,
        capture_ts_us,
    );
    Ok(header.pack_datagram(&payload))
}

/// Decodes a 120Hz hardware cursor datagram payload.
pub fn unpack_cursor_datagram(raw: &[u8]) -> MeshResult<(MediaDatagramHeader, CursorDatagramPayload)> {
    let (hdr, payload) = MediaDatagramHeader::unpack_datagram(raw)?;
    if hdr.track != MediaTrack::HardwareCursor {
        return Err(MeshError::Media(format!(
            "expected HardwareCursor track, got {:?}",
            hdr.track
        )));
    }
    let cursor = postcard::from_bytes(payload)
        .map_err(|e| MeshError::Media(format!("decode cursor datagram: {e}")))?;
    Ok((hdr, cursor))
}

/// Packetizes a P-Frame into RFC 9221 `keel/media/1` datagrams (each `<= max_fragment_payload + 16B`).
/// When `loss_permille` is within `10..=50` (1%..5%), appends 1 XOR-FEC parity datagram per `K=6`
/// data shards so single-packet Wi-Fi loss recovers at 0-RTT with zero HoL stall.
#[allow(clippy::too_many_arguments)]
pub fn packetize_pframe(
    session_id: u8,
    frame_id: u32,
    dep_frame_id_delta: u16,
    capture_ts_us: u32,
    payload: &[u8],
    max_fragment_payload: usize,
    loss_permille: u16,
    discardable: bool,
) -> MeshResult<Vec<Bytes>> {
    // Reserve 6 bytes for FEC metadata on parity packets (start_idx: u16, count: u16, xor_len: u16).
    const FEC_HEADER_BYTES: usize = 6;
    let max_data_chunk = max_fragment_payload.saturating_sub(FEC_HEADER_BYTES);
    if max_data_chunk == 0 {
        return Err(MeshError::Media(
            "max_fragment_payload too small for media fragmentation".to_string(),
        ));
    }

    let chunks: Vec<&[u8]> = if payload.is_empty() {
        vec![&[]]
    } else {
        payload.chunks(max_data_chunk).collect()
    };
    if chunks.len() > u16::MAX as usize {
        return Err(MeshError::Media(format!(
            "frame too large to fragment into u16 datagrams: {} chunks",
            chunks.len()
        )));
    }

    let frag_count = chunks.len() as u16;
    let fec_on = should_enable_xor_fec(loss_permille) && chunks.len() >= 2;
    let base_flags = (if discardable { media_flags::DISCARDABLE } else { 0 })
        | (if fec_on { media_flags::FEC_PROTECTED } else { 0 });

    let mut out = Vec::with_capacity(chunks.len() + (chunks.len() / FEC_GROUP_SIZE_K) + 1);

    for (idx, chunk) in chunks.iter().enumerate() {
        let mut flags = base_flags;
        if idx + 1 == chunks.len() {
            flags |= media_flags::END_OF_FRAME;
        }
        let hdr = MediaDatagramHeader::new(
            MediaTrack::VideoDelta,
            flags,
            session_id,
            frame_id,
            idx as u16,
            frag_count,
            dep_frame_id_delta,
            capture_ts_us,
        );
        out.push(hdr.pack_datagram(chunk));
    }

    if fec_on {
        let mut parity_idx: u16 = 0;
        let total_blocks = chunks.len().div_ceil(FEC_GROUP_SIZE_K) as u16;
        for block_start in (0..chunks.len()).step_by(FEC_GROUP_SIZE_K) {
            let block = &chunks[block_start..(block_start + FEC_GROUP_SIZE_K).min(chunks.len())];
            if block.len() < 2 {
                continue;
            }
            let parity = xor_fec_compute(block);
            let xor_len = block
                .iter()
                .fold(0u16, |acc, s| acc ^ (s.len() as u16));
            let mut fec_payload = Vec::with_capacity(FEC_HEADER_BYTES + parity.len());
            fec_payload.extend_from_slice(&(block_start as u16).to_be_bytes());
            fec_payload.extend_from_slice(&(block.len() as u16).to_be_bytes());
            fec_payload.extend_from_slice(&xor_len.to_be_bytes());
            fec_payload.extend_from_slice(&parity);

            let hdr = MediaDatagramHeader::new(
                MediaTrack::FecParity,
                media_flags::FEC_PROTECTED | media_flags::DISCARDABLE,
                session_id,
                frame_id,
                parity_idx,
                total_blocks,
                dep_frame_id_delta,
                capture_ts_us,
            );
            out.push(hdr.pack_datagram(&fec_payload));
            parity_idx = parity_idx.saturating_add(1);
        }
    }

    Ok(out)
}

#[derive(Debug, Clone)]
struct FecParityShard {
    block_start: u16,
    block_count: u16,
    xor_len: u16,
    parity: Vec<u8>,
}

#[derive(Debug, Clone)]
struct PendingVideoFrame {
    session_id: u8,
    frame_id: u32,
    dep_frame_id_delta: u16,
    capture_ts_us: u32,
    frag_count: u16,
    first_seen: Instant,
    fragments: BTreeMap<u16, Vec<u8>>,
    fec_shards: Vec<FecParityShard>,
}

impl PendingVideoFrame {
    fn try_fec_recover(&mut self) -> usize {
        let mut recovered_count = 0;
        for fec in &self.fec_shards {
            let start = fec.block_start;
            let end = start.saturating_add(fec.block_count);
            let mut missing_idx: Option<u16> = None;
            let mut missing_total = 0usize;
            for idx in start..end {
                if !self.fragments.contains_key(&idx) {
                    missing_idx = Some(idx);
                    missing_total += 1;
                    if missing_total > 1 {
                        break;
                    }
                }
            }
            if missing_total == 1 {
                if let Some(miss) = missing_idx {
                    let present: Vec<&[u8]> = (start..end)
                        .filter(|idx| *idx != miss)
                        .filter_map(|idx| self.fragments.get(&idx).map(|v| v.as_slice()))
                        .collect();
                    let present_xor_len = present
                        .iter()
                        .fold(0u16, |acc, s| acc ^ (s.len() as u16));
                    let exact_len = (fec.xor_len ^ present_xor_len) as usize;
                    let mut recovered = xor_fec_recover(&present, &fec.parity);
                    if exact_len <= recovered.len() {
                        recovered.truncate(exact_len);
                    }
                    self.fragments.insert(miss, recovered);
                    recovered_count += 1;
                }
            }
        }
        recovered_count
    }

    fn is_complete(&self) -> bool {
        self.frag_count > 0 && self.fragments.len() == self.frag_count as usize
    }

    fn assemble(&self) -> Vec<u8> {
        let total: usize = self.fragments.values().map(|v| v.len()).sum();
        let mut out = Vec::with_capacity(total);
        for idx in 0..self.frag_count {
            if let Some(chunk) = self.fragments.get(&idx) {
                out.extend_from_slice(chunk);
            }
        }
        out
    }
}

/// Completed video frame emitted by [`MediaReassembler`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReassembledVideoFrame {
    pub session_id: u8,
    pub frame_id: u32,
    pub dep_frame_id_delta: u16,
    pub capture_ts_us: u32,
    pub payload: Vec<u8>,
    pub fec_recovered_shards: usize,
}

/// Output item produced when ingesting an arbitrary `keel/media/1` datagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaDatagramOutput {
    Incomplete,
    VideoFrame(ReassembledVideoFrame),
    Cursor {
        header: MediaDatagramHeader,
        cursor: CursorDatagramPayload,
    },
    AudioOpus {
        header: MediaDatagramHeader,
        payload: Vec<u8>,
    },
}

/// Receiver-side reassembly statistics used to emit 100ms `ReceiverFeedback` frames.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReassemblerStats {
    pub frames_completed: u64,
    pub frames_dropped_deadline: u64,
    pub fec_recovered_shards: u64,
    pub cursor_updates: u64,
    pub last_completed_frame_id: u32,
}

/// Zero-HoL RFC 9221 datagram reassembler with adaptive deadline `(2*rtt+25).clamp(35,80)ms`,
/// 0-RTT XOR-FEC single-shard recovery, and `>= 250ms` throttled PLI signaling.
#[derive(Debug)]
pub struct MediaReassembler {
    pending: BTreeMap<u32, PendingVideoFrame>,
    rtt_ms: u64,
    pli_throttle: Duration,
    last_pli_at: Option<Instant>,
    stats: ReassemblerStats,
}

impl Default for MediaReassembler {
    fn default() -> Self {
        Self::new(10)
    }
}

impl MediaReassembler {
    pub fn new(initial_rtt_ms: u64) -> Self {
        Self {
            pending: BTreeMap::new(),
            rtt_ms: initial_rtt_ms,
            pli_throttle: Duration::from_millis(DEFAULT_PLI_THROTTLE_MS),
            last_pli_at: None,
            stats: ReassemblerStats::default(),
        }
    }

    pub fn update_rtt_ms(&mut self, rtt_ms: u64) {
        self.rtt_ms = rtt_ms;
    }

    pub fn deadline_ms(&self) -> u64 {
        reassembly_deadline_ms(self.rtt_ms)
    }

    pub fn stats(&self) -> ReassemblerStats {
        self.stats
    }

    /// Ingests a raw `keel/media/1` datagram. Hardware cursor updates bypass video reassembly
    /// completely so 120Hz cursor motion never suffers head-of-line blocking.
    pub fn ingest(&mut self, raw: &[u8], now: Instant) -> MeshResult<MediaDatagramOutput> {
        let (hdr, payload) = MediaDatagramHeader::unpack_datagram(raw)?;
        match hdr.track {
            MediaTrack::HardwareCursor => {
                let cursor: CursorDatagramPayload = postcard::from_bytes(payload)
                    .map_err(|e| MeshError::Media(format!("decode cursor datagram: {e}")))?;
                self.stats.cursor_updates = self.stats.cursor_updates.saturating_add(1);
                Ok(MediaDatagramOutput::Cursor {
                    header: hdr,
                    cursor,
                })
            }
            MediaTrack::AudioOpus => Ok(MediaDatagramOutput::AudioOpus {
                header: hdr,
                payload: payload.to_vec(),
            }),
            MediaTrack::VideoDelta => {
                if hdr.frag_count == 0 || hdr.frag_idx >= hdr.frag_count {
                    return Err(MeshError::Media(format!(
                        "invalid fragment index {}/{}",
                        hdr.frag_idx, hdr.frag_count
                    )));
                }
                // Drop late fragments belonging to already-completed frames
                if hdr.frame_id <= self.stats.last_completed_frame_id
                    && self.stats.frames_completed > 0
                {
                    return Ok(MediaDatagramOutput::Incomplete);
                }

                let entry = self
                    .pending
                    .entry(hdr.frame_id)
                    .or_insert_with(|| PendingVideoFrame {
                        session_id: hdr.session_id,
                        frame_id: hdr.frame_id,
                        dep_frame_id_delta: hdr.dep_frame_id_delta,
                        capture_ts_us: hdr.capture_ts_us,
                        frag_count: hdr.frag_count,
                        first_seen: now,
                        fragments: BTreeMap::new(),
                        fec_shards: Vec::new(),
                    });
                entry.fragments.insert(hdr.frag_idx, payload.to_vec());
                let recovered = entry.try_fec_recover();
                self.stats.fec_recovered_shards =
                    self.stats.fec_recovered_shards.saturating_add(recovered as u64);

                if entry.is_complete() {
                    let completed = self.pending.remove(&hdr.frame_id).expect("present");
                    self.stats.frames_completed = self.stats.frames_completed.saturating_add(1);
                    self.stats.last_completed_frame_id = completed.frame_id;
                    // Evict older incomplete frames that were superseded
                    self.pending.retain(|fid, _| *fid > completed.frame_id);
                    return Ok(MediaDatagramOutput::VideoFrame(ReassembledVideoFrame {
                        session_id: completed.session_id,
                        frame_id: completed.frame_id,
                        dep_frame_id_delta: completed.dep_frame_id_delta,
                        capture_ts_us: completed.capture_ts_us,
                        payload: completed.assemble(),
                        fec_recovered_shards: recovered,
                    }));
                }
                Ok(MediaDatagramOutput::Incomplete)
            }
            MediaTrack::FecParity => {
                if payload.len() < 6 {
                    return Err(MeshError::Media("FEC parity datagram too short".to_string()));
                }
                let block_start = u16::from_be_bytes([payload[0], payload[1]]);
                let block_count = u16::from_be_bytes([payload[2], payload[3]]);
                let xor_len = u16::from_be_bytes([payload[4], payload[5]]);
                let parity = payload[6..].to_vec();

                if let Some(entry) = self.pending.get_mut(&hdr.frame_id) {
                    entry.fec_shards.push(FecParityShard {
                        block_start,
                        block_count,
                        xor_len,
                        parity,
                    });
                    let recovered = entry.try_fec_recover();
                    self.stats.fec_recovered_shards =
                        self.stats.fec_recovered_shards.saturating_add(recovered as u64);
                    if entry.is_complete() {
                        let completed = self.pending.remove(&hdr.frame_id).expect("present");
                        self.stats.frames_completed = self.stats.frames_completed.saturating_add(1);
                        self.stats.last_completed_frame_id = completed.frame_id;
                        self.pending.retain(|fid, _| *fid > completed.frame_id);
                        return Ok(MediaDatagramOutput::VideoFrame(ReassembledVideoFrame {
                            session_id: completed.session_id,
                            frame_id: completed.frame_id,
                            dep_frame_id_delta: completed.dep_frame_id_delta,
                            capture_ts_us: completed.capture_ts_us,
                            payload: completed.assemble(),
                            fec_recovered_shards: recovered,
                        }));
                    }
                }
                Ok(MediaDatagramOutput::Incomplete)
            }
        }
    }

    /// Expires incomplete frames past `(2 * rtt_ms + 25).clamp(35, 80)` ms and returns a
    /// `>= 250ms` throttled `KeyframeRequest` (PLI) if a frame was dropped.
    pub fn expire_stale(&mut self, session_id: u8, now: Instant) -> Option<MediaControlFrame> {
        let deadline = Duration::from_millis(self.deadline_ms());
        let before = self.pending.len();
        self.pending
            .retain(|_, frame| now.saturating_duration_since(frame.first_seen) <= deadline);
        let dropped = before.saturating_sub(self.pending.len());
        if dropped == 0 {
            return None;
        }
        self.stats.frames_dropped_deadline = self
            .stats
            .frames_dropped_deadline
            .saturating_add(dropped as u64);

        let allow_pli = match self.last_pli_at {
            None => true,
            Some(prev) => now.saturating_duration_since(prev) >= self.pli_throttle,
        };
        if allow_pli {
            self.last_pli_at = Some(now);
            Some(MediaControlFrame::KeyframeRequest {
                session_id,
                last_decoded_frame_id: self.stats.last_completed_frame_id,
            })
        } else {
            None
        }
    }
}

/// GCC-style AIMD Adaptive Bitrate (ABR) controller clamped strictly to `AbrEnvelope::for_path`.
#[derive(Debug, Clone)]
pub struct GccAbrController {
    path: PathKind,
    envelope: AbrEnvelope,
    target_bps: u64,
    target_fps: u16,
    last_loss_permille: u16,
    fec_enabled: bool,
}

impl GccAbrController {
    pub fn new(path: PathKind) -> Self {
        let envelope = AbrEnvelope::for_path(path);
        let initial_bps = envelope.min_bps + (envelope.max_bps - envelope.min_bps) / 2;
        Self {
            path,
            envelope,
            target_bps: initial_bps,
            target_fps: envelope.max_fps,
            last_loss_permille: 0,
            fec_enabled: false,
        }
    }

    pub fn set_path(&mut self, path: PathKind) {
        self.path = path;
        self.envelope = AbrEnvelope::for_path(path);
        self.target_bps = self
            .target_bps
            .clamp(self.envelope.min_bps, self.envelope.max_bps);
        self.target_fps = self.target_fps.min(self.envelope.max_fps).max(12);
    }

    pub fn path(&self) -> PathKind {
        self.path
    }

    pub fn target_bps(&self) -> u64 {
        self.target_bps
    }

    pub fn target_fps(&self) -> u16 {
        self.target_fps
    }

    pub fn fec_enabled(&self) -> bool {
        self.fec_enabled
    }

    pub fn is_relay_degraded(&self) -> bool {
        matches!(self.path, PathKind::PublicRelay)
    }

    /// Updates target bitrate, FPS, and XOR-FEC toggle from a 100ms `ReceiverFeedback` frame.
    pub fn on_feedback(
        &mut self,
        loss_permille: u16,
        one_way_delay_grad_us: i32,
        decode_queue_depth: u16,
        estimated_max_bps: u64,
    ) {
        self.last_loss_permille = loss_permille;
        self.fec_enabled = should_enable_xor_fec(loss_permille);

        let congested =
            loss_permille > 20 || one_way_delay_grad_us > 15_000 || decode_queue_depth >= 3;
        let next_bps = if congested {
            // Multiplicative decrease (0.82x)
            (self.target_bps * 82) / 100
        } else if loss_permille <= 5 && decode_queue_depth <= 1 {
            // Additive increase (+8% or +200 kbps)
            let bump = (self.target_bps / 12).max(200_000);
            self.target_bps.saturating_add(bump)
        } else {
            self.target_bps
        };

        let capped = if estimated_max_bps > 0 {
            next_bps.min(estimated_max_bps)
        } else {
            next_bps
        };

        self.target_bps = capped.clamp(self.envelope.min_bps, self.envelope.max_bps);
        if congested {
            self.target_fps = (self.target_fps.saturating_sub(6)).max(15).min(self.envelope.max_fps);
        } else if self.target_fps < self.envelope.max_fps {
            self.target_fps = (self.target_fps + 3).min(self.envelope.max_fps);
        }
    }
}

/// 1ms-granularity token-bucket pacer smoothing bursts across QUIC datagrams (Spec §5.6).
#[derive(Debug, Clone)]
pub struct TokenBucketPacer {
    rate_bps: u64,
    burst_bytes: usize,
    tokens_bytes: f64,
    last_refill: Instant,
}

impl TokenBucketPacer {
    pub fn new(rate_bps: u64, now: Instant) -> Self {
        let burst = ((rate_bps / 8) / 20).clamp(4 * 1024, 256 * 1024) as usize;
        Self {
            rate_bps,
            burst_bytes: burst,
            tokens_bytes: burst as f64,
            last_refill: now,
        }
    }

    pub fn set_rate_bps(&mut self, rate_bps: u64) {
        self.rate_bps = rate_bps.max(100_000);
        self.burst_bytes = ((self.rate_bps / 8) / 20).clamp(4 * 1024, 256 * 1024) as usize;
        if self.tokens_bytes > self.burst_bytes as f64 {
            self.tokens_bytes = self.burst_bytes as f64;
        }
    }

    /// Consumes `packet_bytes` and returns how long the sender should wait (0ms if tokens ready).
    pub fn consume(&mut self, packet_bytes: usize, now: Instant) -> Duration {
        let elapsed_secs = now.saturating_duration_since(self.last_refill).as_secs_f64();
        let bytes_per_sec = (self.rate_bps as f64) / 8.0;
        self.tokens_bytes = (self.tokens_bytes + elapsed_secs * bytes_per_sec)
            .min(self.burst_bytes as f64);
        self.last_refill = now;

        self.tokens_bytes -= packet_bytes as f64;
        if self.tokens_bytes >= 0.0 {
            Duration::ZERO
        } else {
            let deficit = -self.tokens_bytes;
            let wait_secs = (deficit / bytes_per_sec).max(0.001);
            Duration::from_secs_f64(wait_secs)
        }
    }
}

/// Sends an IDR keyframe over a short-lived Uni-Stream (`PRI +60`). If an older IDR uni-stream is
/// still tracked, resets it immediately with `MeshCloseCode::MediaSupersededIdr` (`0x4B31`).
pub async fn send_idr_unistream(
    conn: &Connection,
    prev_idr_stream: &mut Option<SendStream>,
    header: &IdrFrameHeader,
    payload: &[u8],
) -> MeshResult<()> {
    if payload.len() > MAX_IDR_FRAME_BYTES {
        return Err(MeshError::FrameTooLarge {
            size: payload.len(),
            limit: MAX_IDR_FRAME_BYTES,
        });
    }
    if let Some(mut old) = prev_idr_stream.take() {
        let _ = old.reset(MeshCloseCode::MediaSupersededIdr.as_varint());
    }
    let mut send = conn
        .open_uni()
        .await
        .map_err(|e| MeshError::Media(format!("open_uni for IDR failed: {e}")))?;
    let _ = send.set_priority(PRI_MEDIA_IDR);

    write_postcard_frame(
        &mut send,
        frame_types::MEDIA_IDR_HEADER,
        header,
        frame_flags::PRIORITY_URGENT,
        MAX_MEDIA_CTRL_FRAME_BYTES,
    )
    .await?;
    write_frame(
        &mut send,
        FrameCodec::RawBytes,
        frame_flags::END_OF_MESSAGE,
        frame_types::MEDIA_IDR_HEADER,
        payload,
        MAX_IDR_FRAME_BYTES,
    )
    .await?;
    let _ = send.finish();
    *prev_idr_stream = Some(send);
    Ok(())
}

/// Reads a single short-lived Uni-Stream IDR keyframe (`IdrFrameHeader` + raw bitstream).
pub async fn recv_idr_unistream(
    recv: &mut RecvStream,
    max_idr_bytes: usize,
) -> MeshResult<(IdrFrameHeader, Vec<u8>)> {
    let hdr_frame = read_frame(recv, MAX_MEDIA_CTRL_FRAME_BYTES).await?;
    if hdr_frame.header.frame_type != frame_types::MEDIA_IDR_HEADER
        || hdr_frame.header.codec != FrameCodec::Postcard
    {
        return Err(MeshError::ProtocolViolation(
            "expected Postcard MEDIA_IDR_HEADER".to_string(),
        ));
    }
    let idr_header: IdrFrameHeader = postcard::from_bytes(&hdr_frame.payload)
        .map_err(|e| MeshError::Serialization(format!("decode IdrFrameHeader: {e}")))?;
    let body = read_frame(recv, max_idr_bytes.min(MAX_IDR_FRAME_BYTES)).await?;
    if body.header.codec != FrameCodec::RawBytes {
        return Err(MeshError::ProtocolViolation(
            "expected RawBytes IDR body".to_string(),
        ));
    }
    Ok((idr_header, body.payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_datagram_header_is_16_bytes_and_roundtrips() {
        let hdr = MediaDatagramHeader::new(
            MediaTrack::HardwareCursor,
            media_flags::END_OF_FRAME | media_flags::DISCARDABLE,
            7,
            123_456,
            0,
            1,
            0,
            9_876_543,
        );
        let raw = hdr.encode();
        assert_eq!(raw.len(), 16);
        let decoded = MediaDatagramHeader::decode(&raw).unwrap();
        assert_eq!(decoded, hdr);

        let packet = hdr.pack_datagram(b"cursor-state");
        let (unpacked_hdr, payload) = MediaDatagramHeader::unpack_datagram(&packet).unwrap();
        assert_eq!(unpacked_hdr, hdr);
        assert_eq!(payload, b"cursor-state");
    }

    #[test]
    fn xor_fec_recovers_single_dropped_fragment() {
        let s0 = b"fragment-00-data";
        let s1 = b"fragment-01-data";
        let s2 = b"fragment-02-data";
        let parity = xor_fec_compute(&[s0, s1, s2]);
        let recovered_s1 = xor_fec_recover(&[s0, s2], &parity);
        assert_eq!(recovered_s1, s1);
    }

    #[test]
    fn three_percent_loss_recovers_with_xor_fec_and_zero_cursor_hol() {
        // Simulate 100 P-Frames (each ~6 KiB -> 6 fragments + 1 XOR-FEC parity at 3% loss)
        // interleaved with 120Hz hardware cursor datagrams under deterministic 3% packet loss.
        let mut reassembler = MediaReassembler::new(12);
        let start = Instant::now();
        let mut rng_state: u64 = 0x5EED_4B00_C0DE_1234;
        let mut next_u64 = || {
            rng_state = rng_state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            rng_state
        };

        let mut completed_frames = 0usize;
        let mut cursor_delivered = 0usize;
        let mut pli_count = 0usize;

        for frame_id in 1..=100u32 {
            let now = start + Duration::from_millis((frame_id as u64) * 16);
            // Irregular payload length (not a multiple of chunk size) to prove exact tail-shard FEC recovery
            let payload: Vec<u8> = (0..5_731).map(|i| ((i + frame_id as usize) & 0xFF) as u8).collect();
            let dgrams = packetize_pframe(1, frame_id, 1, frame_id * 16_666, &payload, 1180, 30, true).unwrap();
            assert!(dgrams.len() >= 6); // 5 data + 1 parity

            // Interleave 2 hardware cursor updates per 60fps frame (= 120Hz)
            for c_sub in 0..2u32 {
                let c_pkt = pack_cursor_datagram(
                    1,
                    frame_id * 2 + c_sub,
                    frame_id * 16_666 + c_sub * 8_333,
                    &CursorDatagramPayload {
                        display_id: 0,
                        x_norm: ((frame_id * 300 + c_sub * 50) % 65535) as u16,
                        y_norm: ((frame_id * 200) % 65535) as u16,
                        visible: true,
                        shape_hash: [1, 2, 3, 4, 5, 6, 7, 8],
                    },
                )
                .unwrap();
                if let MediaDatagramOutput::Cursor { .. } = reassembler.ingest(&c_pkt, now).unwrap() {
                    cursor_delivered += 1;
                }
            }

            // Drop ~3% of video datagrams randomly
            for pkt in dgrams {
                let drop_roll = (next_u64() >> 32) % 1000;
                if drop_roll < 30 {
                    continue;
                }
                if let MediaDatagramOutput::VideoFrame(vf) = reassembler.ingest(&pkt, now).unwrap() {
                    assert_eq!(vf.payload, payload, "FEC-recovered payload must match byte-for-byte");
                    completed_frames += 1;
                }
            }

            if reassembler
                .expire_stale(1, now + Duration::from_millis(60))
                .is_some()
            {
                pli_count += 1;
            }
        }

        // With K=6 XOR-FEC at 3% random loss, >= 95% of frames complete at 0-RTT without stalls
        assert!(
            completed_frames >= 95,
            "expected >=95/100 frames recovered under 3% loss, got {completed_frames}"
        );
        assert!(reassembler.stats().fec_recovered_shards > 0);
        // 120Hz cursor track had ZERO HoL stalls across all 200 cursor updates
        assert_eq!(cursor_delivered, 200);
        // PLI throttling kept any recovery requests bounded
        assert!(pli_count <= 20);
    }

    #[test]
    fn gcc_abr_clamps_to_path_envelope_and_toggles_fec() {
        let mut abr = GccAbrController::new(PathKind::LanDirect);
        assert!(!abr.is_relay_degraded());
        assert!(!abr.fec_enabled());
        // 3% loss enables XOR-FEC and backs off bitrate multiplicatively
        let before = abr.target_bps();
        abr.on_feedback(30, 18_000, 3, 40_000_000);
        assert!(abr.fec_enabled());
        assert!(abr.target_bps() < before);
        assert!(abr.target_bps() >= AbrEnvelope::for_path(PathKind::LanDirect).min_bps);

        // Switching to PublicRelay enforces 2.5 Mbps @ 24fps ceiling + degraded indicator
        abr.set_path(PathKind::PublicRelay);
        assert!(abr.is_relay_degraded());
        assert!(abr.target_bps() <= 2_500_000);
        assert!(abr.target_fps() <= 24);
    }

    #[test]
    fn edge_early_drop_and_adaptive_deadline_follow_spec() {
        assert_eq!(reassembly_deadline_ms(1), 35);
        assert_eq!(reassembly_deadline_ms(20), 65);
        assert_eq!(reassembly_deadline_ms(60), 80);
        assert!(should_early_drop_pframe(55, 64_000, 1000, true));
        assert!(!should_early_drop_pframe(55, 64_000, 1000, false));
        assert!(should_early_drop_pframe(10, 500, 1000, true));
        assert!(!should_early_drop_pframe(10, 64_000, 1000, true));
    }
}
