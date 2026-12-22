use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const KEEL_SYNC_ALPN: &[u8] = b"keel/sync/1";
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
pub const PAIRING_URI_PREFIX: &str = "keel://pair?v=1&t=";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingTicket {
    pub v: u8,
    pub host_name: String,
    pub endpoint_addr: iroh::EndpointAddr,
    pub token: String,
    pub expires_at: String,
    #[serde(default)]
    pub default_scopes: Vec<String>,
}

impl PairingTicket {
    pub fn from_uri(uri: &str) -> Result<Self> {
        let trimmed = uri.trim();
        let encoded = trimmed
            .strip_prefix(PAIRING_URI_PREFIX)
            .ok_or_else(|| anyhow!("无效的 Keel 配对链接（应以 `{PAIRING_URI_PREFIX}` 开头）"))?;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|e| anyhow!("配对票据 Base64 解码失败：{e}"))?;
        let ticket: Self =
            serde_json::from_slice(&bytes).map_err(|e| anyhow!("配对票据 JSON 解析失败：{e}"))?;
        if ticket.v != 1 {
            bail!("不支持的配对票据版本 v{}", ticket.v);
        }
        Ok(ticket)
    }

    #[cfg(test)]
    pub fn to_uri(&self) -> Result<String> {
        let json = serde_json::to_vec(self)?;
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json);
        Ok(format!("{PAIRING_URI_PREFIX}{encoded}"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeqEvent {
    pub seq: u64,
    pub timestamp: String,
    pub event: String,
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientFrame {
    Pair {
        token: String,
        device_name: String,
        platform: String,
        #[serde(default)]
        requested_scopes: Vec<String>,
    },
    Rpc {
        id: String,
        method: String,
        #[serde(default)]
        params: Value,
    },
    SubscribeEvents {
        since_seq: u64,
    },
    Ping {
        nonce: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerFrame {
    PairResult {
        ok: bool,
        host_id: Option<String>,
        host_name: Option<String>,
        #[serde(default)]
        granted_scopes: Vec<String>,
        #[serde(default)]
        latest_seq: u64,
        error: Option<String>,
    },
    RpcResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Event(SeqEvent),
    ReplayGap {
        oldest_available_seq: u64,
        latest_seq: u64,
    },
    Pong {
        nonce: u64,
        latest_seq: u64,
    },
    Error {
        code: String,
        message: String,
    },
}

pub async fn write_frame<W, T>(writer: &mut W, frame: &T) -> Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let payload = serde_json::to_vec(frame)?;
    if payload.len() > MAX_FRAME_BYTES {
        bail!("frame exceeds max size ({} > {})", payload.len(), MAX_FRAME_BYTES);
    }
    let len_bytes = (payload.len() as u32).to_be_bytes();
    writer.write_all(&len_bytes).await?;
    writer.write_all(&payload).await?;
    Ok(())
}

pub async fn read_frame<R, T>(reader: &mut R) -> Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err.into()),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        bail!("invalid frame length: {len}");
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    let parsed = serde_json::from_slice(&buf)?;
    Ok(Some(parsed))
}
