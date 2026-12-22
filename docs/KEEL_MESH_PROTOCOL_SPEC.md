# Keel Mesh 网络协议与零信任传输规范（`crates/keel-mesh`）

> **文档状态**：权威架构规范（Protocol v2）  
> **适用范围**：`crates/keel-mesh`（纯 Rust userspace 个人网状网络底座，统一服务 Tauri v2 桌面微内核 `src-tauri`、无头守护进程 `keel-server` 与原生移动端 UniFFI 适配层 `crates/keel-mobile-ffi`）  
> **关联文档**：上层产品架构、Local-First 会话同步、Shadow WIP 与异构算力联邦详见 [PERSONAL_MESH_ARCHITECTURE.md](./PERSONAL_MESH_ARCHITECTURE.md)；历史 v1 单主机星型配对基线见 [MULTI_DEVICE_DESIGN.md](./MULTI_DEVICE_DESIGN.md)。

---

## 1. 架构定位、L3/L2 分层边界与非目标

### 1.1 五项不可动摇的网络底座铁律

1. **纯 Userspace、零 Root、零 OS TUN**：`crates/keel-mesh` 完全运行在用户态 UDP/QUIC 之上，绝不创建操作系统 TUN 虚拟网卡、不篡改系统路由表或 DNS，与 Clash / Surge / 企业 VPN 客户端 100% 共存，且可干净交叉编译至 macOS、Windows、Linux 与 `aarch64-apple-ios`（UniFFI 0.29）。
2. **清晰的 L3 / L2 工程边界（绝不手搓底层密码学）**：
   - **L2 工业级传输原语（复用不自研）**：站在 `iroh = "1.7"`（向上兼容现网 `1.6`）及其底层 RFC 9000 多路径 QUIC 引擎 `noq = "1.7"`（n0 维护的 `quinn` 后继实现）之上，复用 TLS 1.3 双向 Ed25519 原始公钥认证、`ring` + 后量子混合密钥交换（`tls-ring-ml-kem`）、QUIC 地址发现（QAD）、NAT 打洞与无状态盲加密中继（`iroh-relay`）。应用层静态加密统一使用标准 `ed25519-dalek`、`x25519-dalek`、`chacha20poly1305`（`XChaCha20-Poly1305`）与 `blake3`。
   - **L3 自主研发个人网格层（`crates/keel-mesh`）**：个人根身份与两级零信任 PKI、无中心吊销与数据密钥轮换、4 通道优先级多路复用（`ctrl` / `rpc` / `tunnel` / `media`）、Gossip 拓扑与能力发现、路径隐私与滞回路由、链路遥测以及三层细粒度权限与高危会话 Consent 治理。
3. **零服务器一等公民（Tier 0 首选）**：两台位于各自 NAT 后的个人设备无需部署任何 VPS、无需注册任何第三方账号，仅凭本地 `NodeCert` 即可完成局域网 mDNS 直连、UDP 打洞直连或盲加密中继互联；公网 Linux 服务器（Tier 2）仅为可选加速与增强节点。
4. **面向未来应用内远程桌面零重写预留**：在 Protocol v2 首日冻结 `keel/media/1` 低延迟媒体通道（RFC 9221 QUIC Unreliable Datagrams + 短生命周期 IDR 单向流）与 `keel/rpc/1` 高优键鼠控制流，辅以 `desktop_view` / `desktop_control` 权限位与三重锁 Consent 状态机，未来接入 macOS `ScreenCaptureKit + VideoToolbox` → Windows `WebCodecs` 渲染时传输层零改写。
5. **严格安全与可编译性边界**：`crates/keel-mesh` 零 `tauri::`、零 `uniffi::`、零 OpenSSL/C-zstd 强依赖；所有敏感密钥内存使用 `zeroize::Zeroizing` 封装并由平台原生 `KeyVault` 持久化。

### 1.2 现网 v1 代码库审计与 v2 升级基线

对照当前仓库实现（`src-tauri/src/remote/`、`crates/keel-mobile-ffi/`、`src-tauri/Cargo.lock`），`crates/keel-mesh` 一次性根治 6 项结构性架构债：

| 维度 | 现网 v1 现状（实码位置） | v2 `crates/keel-mesh` 解决方案 |
|---|---|---|
| **依赖锁文件漂移** | 仓库根目录无 Cargo Workspace；`src-tauri/Cargo.lock` 锁定 `iroh 1.6.0`，`crates/keel-mobile-ffi/Cargo.lock` 已漂移至 `iroh 1.7.0`（均底层依赖 `noq 1.7.0`） | 根目录建立统一 Workspace，全仓锁定 `iroh = "1.7"`、`noq = "1.7"`、`ed25519-dalek = "3.0"`、`blake3 = "1.8"`、`postcard = "1.2"`、`zeroize = "1.9"` |
| **双 `Endpoint` 同私钥冲突** | `KeelP2pServer`（`p2p.rs:145`）与 `RemoteHostManager`（`manager.rs`）各自加载同一 `node.key` 并绑定两个独立 `iroh::Endpoint`，注册到同一 Relay 时触发会话互踢 | 收敛为单一对称 **`MeshNode`**（单 `Endpoint` + `iroh::protocol::Router`），同时承接入站路由与出站拨号 |
| **协议双份维护** | `crates/keel-mobile-ffi/src/protocol.rs` 复制了 `src-tauri/src/remote/protocol.rs` 且将 `DeviceScope` 弱化为 `Vec<String>` | 删除移动端重复协议文件，桌面端、`keel-server`、`keel-mobile-ffi` 共同依赖 `crates/keel-mesh` |
| **私钥生成熵缺陷** | `p2p.rs:79-82` 与 `keel-mobile-ffi/src/lib.rs:101-104` 拼接两个 `Uuid::new_v4()` 生成 32B 私钥（损失 12 bit 版本/变体固定位，仅 244-bit 熵）且明文 Base64 落盘 | 强制 OS CSPRNG（`iroh::SecretKey::generate(&mut rand::rng())`）生成满 256-bit 熵，经 `KeyVault` 存入系统密钥链，并对旧密钥提供自动迁移与轮换引导 |
| **信任拓扑与吊销** | 星型点对点配对（$N(N-1)/2$ 次配对）；吊销仅写单机 `paired_devices.revoked_at`，不向其余节点扩散 | 两级零信任 PKI（每设备仅入网 1 次，$O(N)$ 离线传递信任）+ G-Set CRDT 吊销同步 + 在线 `DataEpochKey` 信箱密钥轮换 |
| **单流多路复用瓶颈** | 单 ALPN `keel/sync/1` 4B 长度 + JSON；大文件/日志与控制信令共享单连接流控窗口 | 4 通道独立 ALPN（`ctrl` / `rpc` / `tunnel` / `media`）共享单 `Endpoint` 与打洞状态，消除连接级 `MAX_DATA` 饿死与 HoL 阻塞 |

### 1.3 关键架构权衡（ADR）与显式非目标

| 议题 | 选定决策 | 被拒绝方案及原因 |
|---|---|---|
| **PKI 委派深度** | 严格限制 **Depth ≤ 1**（`Root` → `DelegatedAdmin` → `Leaf`） | 拒绝任意深度 CA 链：防止多层转委派造成权限失控与校验复杂度膨胀；Depth ≤ 1 足以让离线冷 `MeshRootKey` 不必参与日常加设备 |
| **离线信箱密钥轮换** | 独立随机 **`DataEpochKey(E)`**，由在线 `Admin` 通过每节点独立 X25519 `enc_pubkey`（及公开 `RootRecoveryEncPubKey`）信封加密分发 | 拒绝仅从 `MeshRootKey` 派生信箱 epoch 密钥：若 `MeshRootKey` 处于冷存储，在线 `Admin` 吊销被盗设备时无法推进信箱密钥；信封加密兼顾后向保密、免解锁冷根与 12 词全灾备恢复 |
| **四通道隔离方式** | 同一 `iroh::Endpoint` 上按 4 个 ALPN 建立**独立 QUIC 连接**（`ctrl` 常驻，`rpc`/`tunnel`/`media` 懒建连） | 拒绝全部挤在单条 QUIC 连接上：单连接共享 `MAX_DATA` 与拥塞控制器，传输 200 MB Git Bundle 会饿死心跳与远程键鼠；多 ALPN 同 Endpoint 零额外 NAT 打洞成本且支持差异化 `QuicTransportConfig` |
| **流帧压缩算法** | 协议枚举预留 `Deflate` / `Zstd`，全平台默认启用 **100% 纯 Rust `flate2`（`miniz_oxide` 后端）** | 拒绝默认强依赖 `zstd-sys`（C 源码编译）：避免 `aarch64-apple-ios` 与 Windows MSVC 交叉编译链脆弱性 |
| **显式非目标** | 1. 不构建 OS VPN/TUN 或全局代理。<br>2. 不依赖第三方中心身份服务器或账号体系。<br>3. 不在本协议层做源码文件的实时 CRDT 文本编辑。<br>4. 不允许公网 `SuperNode` 持有 `MeshRootKey`、`mesh_admin`、`approve` 或 `desktop_control`。 | — |

---

## 2. 双层身份体系、两级零信任 PKI 与密钥轮换

Keel 严格分离**人类所有权根身份（`MeshRootKey`）**与**单设备端点密钥（`iroh::SecretKey` + X25519 `DeviceEncKey`）**。单台设备失陷不会泄露根密钥，也不会危及任何其他设备的私钥。

```mermaid
flowchart TD
    Entropy["128-bit OS CSPRNG Entropy (12-Word BIP-39 助记词)"]
    Pass["可选用户 Passphrase (默认空)"]
    Seed["PBKDF2-HMAC-SHA512 (2048 rounds, 64B MasterSeed)"]

    Entropy --> Seed
    Pass --> Seed

    Seed -->|"BLAKE3 derive_key root-ed25519"| RootSK["MeshRootKey (Ed25519 冷根私钥)"]
    Seed -->|"BLAKE3 derive_key root-recovery-x25519"| RootRecSK["RootRecoveryEncKey (X25519 灾备私钥)"]
    Seed -->|"BLAKE3 derive_key gossip-topic"| GossipK["MeshGossipTopicKey (32B)"]

    RootSK -->|"Ed25519 PubKey (32B)"| MeshId["MeshId (自验证公开根标识)"]
    RootRecSK -->|"X25519 PubKey (32B)"| RootRecPK["RootRecoveryEncPubKey (公开嵌入创世配置)"]

    RootSK -.->|"Depth 0 签发"| AdminCert["NodeCert (PCa · Role Admin)"]
    AdminCert -.->|"Depth 1 委派签发 (禁扩权)"| LeafCert["NodeCert (PCb / iPhone / SuperNode)"]

    DevRng["单设备独立 256-bit OS CSPRNG (永不离机)"] --> IrohSK["iroh::SecretKey (Ed25519 传输身份)"]
    DevRng --> EncSK["DeviceEncKey (X25519 信封解密私钥)"]
    IrohSK -->|"TLS 1.3 QUIC 双向认证"| NodeId["NodeId == iroh::EndpointId (32B)"]
    EncSK -->|"嵌入证书 payload.enc_pubkey"| LeafCert
    NodeId -.->|"强绑定 node_id == conn.remote_id()"| LeafCert
```

### 2.1 `MeshRootKey`（离线个人 CA）与确定性派生

1. **创世熵源与助记词**：使用 OS CSPRNG 生成 128-bit 原始熵（`[u8; 16]`），按 BIP-39 编码为 **12 个英文助记词**；支持用户本地验证后展示 60 秒的离线恢复二维码 `keel://mesh-seed?v=2&e=<base64url(16B_entropy)>`（若含自定义 passphrase，QR 绝不包含 passphrase）。
2. **域隔离 KDF（`BLAKE3 derive_key`）**：
   - 执行标准 BIP-39 `PBKDF2-HMAC-SHA512(mnemonic, "mnemonic" || passphrase, 2048)` 生成 `Zeroizing<[u8; 64]>` 主种子 `MasterSeed`。
   - 常量域前缀派生三组互不干扰的子密钥：
     - `keel.mesh.v2.root-ed25519` → `MeshRootKey`（Ed25519 `SigningKey`），其 32B 公钥直接作为自验证 **`MeshId`**（可读编码 `kmesh_<base32_lower>`，UI 短指纹 `kmesh#<hex(blake3(MeshId)[0..4])>`）。
     - `keel.mesh.v2.root-recovery-x25519` → `RootRecoveryEncKey`（X25519 `StaticSecret`），其公钥 `RootRecoveryEncPubKey` 公开分发给全网 `Admin` 节点，确保即使所有设备丢失，仅凭 12 词助记词仍可解密历史 `SyncMailbox` 中的 `DataEpochKey`。
     - `keel.mesh.v2.discovery-tag` → 从 `MeshId` 派生 16B 盲化 `MeshDiscoveryTag`，用于 LAN mDNS TXT 记录与 Rendezvous 过滤，避免在局域网广播明文暴露 `MeshId`。
3. **冷私钥隔离边界**：
   - `MeshRootKey` **严禁**落盘或出现在 `Mobile`（iOS/Android）与 `SuperNode`（公网 Linux）节点，**严禁**进入网络 I/O 热路径。
   - 在 `Admin` 工作站上仅允许经系统硬件/生物识别密封保存（macOS Keychain `biometryCurrentSet` / Windows DPAPI + 可选 Argon2id 口令），且仅在三类冷操作时临时解封并用后立即 `zeroize`：Mesh 创世、签发/吊销 `Admin` 节点、灾难恢复。

### 2.2 Per-Device 密钥与平台原生 `KeyVault`

每台设备首次初始化时，使用 OS CSPRNG 独立生成两把永不离机、永不跨设备同步的私钥：
1. **传输身份密钥**：`iroh::SecretKey`（Ed25519，256-bit），公钥直接作为全网唯一的 **`NodeId`**（`== iroh::EndpointId`）。入站连接永远以 L2 TLS 1.3 验证后的 `conn.remote_id()` 为身份锚点。
2. **信封解密密钥**：`x25519_dalek::StaticSecret`（256-bit），公钥 `enc_pubkey: [u8; 32]` 绑定在 `NodeCertPayload` 中，专门用于接收 `Admin` 轮换分发的 `DataEpochKey`（签发密钥与加密密钥严格分离，符合密码学最佳实践）。
3. **v1 遗留密钥平滑迁移**：首次启动检测到旧版 `~/.keel/node.key` 或 `mobile_node.key` 时自动导入 `KeyVault`；若检测到 RFC 4122 UUIDv4 固定位模式（字节 6/8/22/24），在 UI 发出非阻塞安全提醒，支持一键轮换设备密钥并自动续签证书。

```rust
// crates/keel-mesh/src/identity.rs

use ed25519_dalek::{SigningKey, VerifyingKey};
use iroh::{EndpointId, SecretKey as IrohSecretKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub const CTX_ROOT_ED25519: &str        = "keel.mesh.v2.root-ed25519";
pub const CTX_ROOT_RECOVERY_X25519: &str = "keel.mesh.v2.root-recovery-x25519";
pub const CTX_GOSSIP_TOPIC: &str        = "keel.mesh.v2.gossip-topic";
pub const CTX_DISCOVERY_TAG: &str       = "keel.mesh.v2.discovery-tag";
pub const CTX_DATA_KEY_WRAP: &str       = "keel.mesh.v2.data-key-wrap";

/// 自验证 Personal Mesh 根标识 == MeshRootKey Ed25519 公钥原始字节。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MeshId(pub [u8; 32]);

/// 单设备传输身份 == iroh::EndpointId Ed25519 公钥原始字节。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NodeId(pub [u8; 32]);

/// 32B BLAKE3 内容地址（同步事件、吊销记录、Blob 统一复用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Blake3Hash(pub [u8; 32]);

impl MeshId {
    pub fn verifying_key(&self) -> Result<VerifyingKey, IdentityError> {
        VerifyingKey::from_bytes(&self.0).map_err(|_| IdentityError::InvalidPublicKey)
    }

    pub fn discovery_tag(&self) -> [u8; 16] {
        let full = blake3::derive_key(CTX_DISCOVERY_TAG, &self.0);
        let mut out = [0u8; 16];
        out.copy_from_slice(&full[..16]);
        out
    }

    pub fn short_fingerprint(&self) -> String {
        let h = blake3::hash(&self.0);
        format!("kmesh#{}", hex::encode(&h.as_bytes()[..4]))
    }
}

impl From<EndpointId> for NodeId {
    fn from(id: EndpointId) -> Self {
        Self(*id.as_bytes())
    }
}

pub struct DeviceKeyPair {
    pub transport_key: IrohSecretKey,           // Ed25519 (iroh QUIC + 证书/事件签名)
    pub enc_secret: Zeroizing<[u8; 32]>,        // X25519 (信封解包 DataEpochKey)
    pub enc_pubkey: [u8; 32],
}

/// 平台原生密钥库抽象（macOS/iOS Keychain、Windows DPAPI、Linux 0o600 / systemd credential）。
pub trait KeyVault: Send + Sync {
    fn load_or_create_device_keys(&self) -> Result<DeviceKeyPair, VaultError>;
    fn store_sealed_root_entropy(&self, mesh_id: &MeshId, entropy: &[u8; 16]) -> Result<(), VaultError>;
    fn load_sealed_root_entropy(&self, mesh_id: &MeshId) -> Result<Option<Zeroizing<[u8; 16]>>, VaultError>;
    fn purge_sealed_root_entropy(&self, mesh_id: &MeshId) -> Result<(), VaultError>;
    fn store_data_epoch_key(&self, key_id: &[u8; 16], key: &[u8; 32]) -> Result<(), VaultError>;
    fn load_data_epoch_key(&self, key_id: &[u8; 16]) -> Result<Option<Zeroizing<[u8; 32]>>, VaultError>;
}
```

### 2.3 `NodeCert` 证书模型、委派链与规范化签名校验

```rust
// crates/keel-mesh/src/cert.rs

pub const NODE_CERT_VERSION: u16 = 2;
pub const DOMAIN_SEP_NODE_CERT: &[u8] = b"keel.mesh.v2.node_cert\0";
pub const MAX_CERT_CHAIN_DEPTH: usize = 1;
pub const MAX_CLOCK_SKEW_SECS: i64 = 300; // ±5 分钟时钟偏移容忍

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CertIssuer {
    /// MeshRootKey 直接签发（Depth 0），由 payload.mesh_id 验签。
    Root,
    /// 持有 Root 签发 Admin 证书的节点委派签发（Depth 1，严禁转委派）。
    DelegatedAdmin { issuer_node_id: NodeId },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeRole {
    Admin,        // 主力工作站，拥有委派入网、非 Admin 吊销与 DataEpochKey 轮换权
    Workstation,  // 个人桌面/笔记本（macOS / Windows / Linux）
    Mobile,       // 原生移动伴侣（iOS / Android），零代码目录，永不接受入站 exec/desktop
    Runner,       // 局域网/家庭机房无头执行节点（keel-server）
    SuperNode,    // 可选 Tier 2 公网 Linux 节点（Relay + Rendezvous + 密文镜像 + 受限 BOT）
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodePlatform {
    MacOs,
    Windows,
    Linux,
    Ios,
    Android,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertConstraints {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_target_roles: Vec<NodeRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_lease_ttl_secs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_remote_disk_mb: Option<u64>,
}

/// 规范化签名载荷：version == 2 字段顺序冻结，确保全平台 postcard 序列化字节 100% 一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeCertPayload {
    pub version: u16,               // = 2
    pub cert_id: [u8; 16],          // UUIDv7 / 随机 128-bit 序列号
    pub mesh_id: MeshId,            // 32B 根公钥
    pub node_id: NodeId,            // 32B iroh::EndpointId
    pub enc_pubkey: [u8; 32],       // 32B 节点独立 X25519 公钥（用于接收 DataEpochKey 信封）
    pub root_recovery_pubkey: [u8; 32], // 32B 公开的 RootRecoveryEncPubKey（全网锚定一致）
    pub issuer: CertIssuer,
    pub role: NodeRole,
    pub platform: NodePlatform,
    pub display_name: String,       // UTF-8 <= 64B，禁止控制字符
    pub granted_scopes: ScopeSet,   // postcard 存 u32 位图；JSON 视图可展开可读字符串数组
    pub issued_at: i64,             // Unix UTC 秒
    pub expires_at: i64,            // 默认：Workstation/Mobile +90d，SuperNode/Runner +30d
    pub epoch: u64,                 // 签发时的 revocation_epoch
    pub constraints: CertConstraints,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeCert {
    pub payload: NodeCertPayload,
    /// Ed25519 签名，覆盖 `DOMAIN_SEP_NODE_CERT || postcard::to_stdvec(&payload)`。
    pub signature: [u8; 64],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertBundle {
    pub leaf: NodeCert,
    /// 仅当 leaf.payload.issuer 为 DelegatedAdmin 时为 Some，且其本身必须为 Root 签发的 Admin 证书。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer_cert: Option<Box<NodeCert>>,
}
```

#### 规范化验签与 `CertBundle::verify()` 确定性规程

- **严禁直接对 JSON 字节验签**：网络帧使用紧凑 `postcard` 编码（完整 2 级 `CertBundle` 约 400–480 字节，单 QUIC 包即达）；即便从调试 JSON 载入，亦必须先反序列化为 `NodeCertPayload` 再以 `postcard::to_stdvec(&payload)` 重新编码后调用 `VerifyingKey::verify_strict`（防御小阶子群与签名延展攻击）。
- **`CertBundle::verify(expected_mesh_id, transport_peer_id, now_secs, revocations)` 必须逐条通过**：
  1. `leaf.payload.version == 2`，`display_name.len() <= 64` 且无控制字符；
  2. `leaf.payload.mesh_id == expected_mesh_id` 且 **`leaf.payload.node_id == transport_peer_id`**；
  3. `issued_at <= now_secs + 300`、`now_secs <= expires_at + 300`、`expires_at > issued_at`；
  4. **角色硬护栏**：`Mobile` 禁止含 `MESH_ADMIN` / `EXEC` / `DESKTOP_CONTROL`；`SuperNode` 禁止含 `MESH_ADMIN` / `APPROVE` / `DESKTOP_VIEW` / `DESKTOP_CONTROL`；
  5. **委派链防扩权（严格 Depth ≤ 1）**：
     - `CertIssuer::Root`：`issuer_cert` 必须为 `None`，用 `expected_mesh_id` 严格验签 `leaf`；
     - `CertIssuer::DelegatedAdmin { issuer_node_id }`：`issuer_cert` 必须为 `Some(adm)`；`adm.payload.issuer == Root`；`adm.payload.role == Admin` 且含 `MESH_ADMIN`；`adm` 有效且通过 `expected_mesh_id` 严格验签；`leaf.payload.role != Admin` 且 `!leaf.granted_scopes.contains(MeshAdmin)` 且 `leaf.granted_scopes.is_subset_of(adm.granted_scopes)`；`leaf.expires_at <= adm.expires_at + 30 * 86400`；`leaf.root_recovery_pubkey == adm.root_recovery_pubkey`；用 `issuer_node_id` 严格验签 `leaf`；
  6. **吊销与级联检查**：`!revocations.is_revoked(leaf.node_id)`，且若为委派签发，签发者 `issuer_node_id` 未被以 `cascade_issued_certs == true` 吊销。
- **无感自动续期（Auto-Renewal）**：当设备进入最后 **14 天续期窗口**（`now >= expires_at - 14d`）且与任意在线 `Admin` 建立 `keel/ctrl/1` 连接时，自动发送 `CertRenewRequest { current_bundle, nonce, pop_sig }` 完成换证；若离线超时过期，握手直接以 `0x4B12 (CertExpired)` 拒绝，阻断被盗离线设备复活。

### 2.4 在线数据密钥轮换（`DataEpochKey` + `KeyRotationBundle`）

为解决「**日常吊销设备无需解锁冷 `MeshRootKey`，同时必须阻止被吊销设备读取未来 Tier 1/2 `SyncMailbox` 密文**」的矛盾，协议采用**信封加密的可轮换对称数据密钥**：

```rust
// crates/keel-mesh/src/key_rotation.rs

pub const DOMAIN_SEP_KEY_ROTATION: &[u8] = b"keel.mesh.v2.key_rotation\0";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrappedEpochKey {
    /// 接收者 NodeId（或全零 [0u8; 32] 表示面向 RootRecoveryEncPubKey 的灾备副本）。
    pub recipient_node_id: NodeId,
    /// 发送方为本次轮换生成的一次性 X25519 临时公钥。
    pub ephemeral_pubkey: [u8; 32],
    /// XChaCha20-Poly1305 密文（24B nonce + 32B key ciphertext + 16B tag = 72B），
    /// 封装密钥 K_wrap = blake3::derive_key(CTX_DATA_KEY_WRAP, ecdh_shared || mesh_id || epoch || recipient)。
    pub wrapped_ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyRotationPayload {
    pub version: u16,                    // = 2
    pub mesh_id: MeshId,
    pub revocation_epoch: u64,           // 对应触发轮换的吊销纪元
    pub data_key_id: [u8; 16],           // = blake3("keel.mesh.v2.dkid" || raw_data_key)[..16]
    pub issued_at: i64,
    pub issuer: CertIssuer,              // Root 或 DelegatedAdmin
    /// 包含所有未吊销活跃成员 + 1 份面向 RootRecoveryEncPubKey 的灾备密文。
    pub wrapped_keys: Vec<WrappedEpochKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyRotationBundle {
    pub payload: KeyRotationPayload,
    pub signature: [u8; 64],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer_cert: Option<NodeCert>,
}
```

**关键安全性质**：
- **零冷根解锁**：任意在线 `Admin` 吊销一台失陷 iPhone 或 `SuperNode` 时，立即生成全新 256-bit 随机 `DataEpochKey(E+1)`，仅向其余未吊销成员的 `enc_pubkey` 与公开的 `RootRecoveryEncPubKey` 封装 `KeyRotationBundle`（10 台设备总计 `< 1.2 KiB`），随 `RevocationBundle` 同步传播。
- **并发离线轮换零冲突**：每批 `SyncMailbox` 密文信封头部明文携带 `data_key_id: [u8; 16]`；若两台离线 `Admin` 并发执行吊销并各自生成了不同 `data_key_id`，全网保留两者用于解密历史批次，新写入确定性收敛到 `(revocation_epoch, data_key_id)` 字典序最大者。
- **12 词全灾备可读**：因每轮 `KeyRotationBundle` 都附带面向 `RootRecoveryEncPubKey` 的封装副本，哪怕所有历史设备同时损毁，在新机恢复 12 词助记词即可解开全部历史 `SyncMailbox` 密文。

---

## 3. 零服务器入网与 $O(N)$ 传递信任握手

### 3.1 阶段 0：离线创世（0 服务器）

1. 首台设备（如 MacBook `PCa`）调用 `MeshRootKey::generate("")` 生成 12 词 BIP-39 助记词，引导用户抄录并校验 3 个随机词，可选将 16B 熵封印至本机 `KeyVault`。
2. 本机生成独立 `DeviceKeyPair`（`NodeId_A` + `enc_pubkey_A`）与初始 `DataEpochKey(1)`。
3. `MeshRootKey` 离线自签 `NodeCert_A`（`issuer = Root`, `role = Admin`, `epoch = 1`, `expires_at = +90d`, `granted_scopes = ScopeSet::ALL`），生成初始 `KeyRotationBundle(epoch = 1)` 并持久化至 SQLite，随即清除内存助记词。全程 **0 网络请求**。

### 3.2 阶段 1：紧凑一次性入网票据（`EnrollTicketV2`）

```text
keel://enroll?v=2&t=<base64url_no_pad(postcard(EnrollTicketV2))>
```

```rust
// crates/keel-mesh/src/enroll.rs

pub const ENROLL_URI_PREFIX: &str = "keel://enroll?v=2&t=";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrollTicketV2 {
    pub v: u8,                             // = 2
    pub mesh_id: MeshId,                   // 32B 锚定目标 Mesh 根公钥
    pub mesh_name: String,                 // <= 32B 可读名
    pub enroller_addr: iroh::EndpointAddr, // 签发机 EndpointId + LAN IP + 可选 Relay URL
    pub token: [u8; 32],                   // 256-bit OS CSPRNG 一次性口令
    pub intended_role: NodeRole,           // 预设角色（入网端不可拔高）
    pub max_scopes: ScopeSet,              // 预设 Scope 上限（默认剥离 desktop_* 与 mesh_admin）
    pub expires_at: i64,                   // 默认 TTL 300s，允许范围 [30s, 600s]
}
```

- **单次消费防重放**：签发端内存 `PendingEnrollment` **仅存 `BLAKE3(token)` 哈希**，收到 `EnrollRequest` 后先哈希再以 `subtle::ConstantTimeEq` 常量时间比对，命中即原子 `remove()`。
- **无头 Linux 服务器入网**：避免在命令行参数中泄露 token（防 `ps aux` / shell history 窃取），统一使用环境变量或标准输入：
  `KEEL_ENROLL_TICKET="keel://enroll?v=2&t=..." keel-server --join-env`（或 `--join-stdin`）。即便 `PCa` 在家庭 NAT 后，`keel-server` 也能通过打洞或盲中继直连 `PCa` 完成单次入网。

### 3.3 阶段 2 与阶段 3：入网握手与零服务器 $O(N)$ 传递信任时序

```mermaid
sequenceDiagram
    autonumber
    participant A as Enroller (PCa Admin)
    participant B as Enrollee (PCb / iPhone / SuperNode)
    participant C as Peer C (已由 PCa 入网)

    Note over A: 内存生成 256-bit token，仅存 BLAKE3(token)，展示 QR/URI (TTL 300s)
    A-->>B: 带外传递 keel://enroll?v=2&t=...
    B->>A: iroh::Endpoint::connect(enroller_addr, ALPN="keel/ctrl/1")
    Note over A,B: L2 QUIC TLS 1.3 双向认证，锚定 conn.remote_id()

    B->>A: EnrollRequest (token, enc_pubkey_B, display_name, platform, scopes, csr_sig)
    Note over A: 常量时间校验并原子消费 token_hash；只收窄不扩权；高危强制 6 位 SAS 确认
    Note over A: 签发 CertBundle_B 并向 enc_pubkey_B 封装当前活跃 DataEpochKey
    A->>B: EnrollResponse (cert_bundle_B, revocations, key_rotations, peer_hints)
    Note over B: 离线验签 cert_bundle_B，解包并保存 DataEpochKey
    B-->>A: EnrollAck (ok=true)

    Note over A: 此后 PCa 可完全关机离线

    B->>C: QUIC Connect (ALPN="keel/ctrl/1"，零服务器首次直连)
    Note over B,C: L2 TLS 1.3 双向确认 NodeId_B 与 NodeId_C
    par 双向预鉴权握手 (Bi-Stream #0, PRI=+100)
        B->>C: AuthHello (cert_bundle_B, rev_epoch_B, rev_digest_B, key_rot_digest_B, nonce_B)
        C->>B: AuthHello (cert_bundle_C, rev_epoch_C, rev_digest_C, key_rot_digest_C, nonce_C)
    end
    opt rev_digest 或 key_rot_digest 不一致 (Pre-Auth Delta Sync)
        B<<->>C: RevocationAndKeyDeltaSync (互换缺失签名包 -> 验签 -> CRDT 合并)
    end
    Note over B,C: 双方离线执行 CertBundle::verify(local_mesh_id, conn.remote_id(), now, merged_revocations)
    B->>C: AuthOk (advertised_inbound_cap, current_rev_epoch)
    C->>B: AuthOk (advertised_inbound_cap, current_rev_epoch)
```

**核心安全不变量**：
- **Pre-Auth Delta Sync**：授予任何业务权限前，只要双方 `revocation_set_digest` 不一致，必须先完成签名吊销集增量补齐并重新验证对方证书；拒绝同步的对端立即以 `0x4B18 (EpochStale)` 断连。
- **全部 Admin 丢失灾备**：在新设备输入 12 词助记词重建 `MeshRootKey` 与 `RootRecoveryEncKey` → 自签新 `Admin` 证书 → 从在线节点或 `SyncMailbox` 拉取历史密文与最高 `revocation_epoch` → 用 `MeshRootKey` 签发 `RevocationRecord(cascade_issued_certs = true)` 级联废止丢失的旧 Admin 及其派生的全部 Leaf 证书，并轮换新 `DataEpochKey`。

---

## 4. 吊销传播、细粒度权限与高危会话级 Consent

### 4.1 签名 G-Set CRDT 吊销模型（免疫离线并发覆盖）

无中心环境下，两台离线 `Admin` 可能并发吊销不同设备并各自递增到相同的 `revocation_epoch`。协议以 **`record_hash = BLAKE3(DOMAIN_SEP_REVOCATION || postcard(payload) || signature)`** 为主键构成签名只增集合（G-Set CRDT），本地有效纪元取 `max(revocation_epoch)`，摘要取 `BLAKE3(sorted(record_hashes))`，彻底杜绝并发吊销静默丢失。

```rust
// crates/keel-mesh/src/revocation.rs

pub const DOMAIN_SEP_REVOCATION: &[u8] = b"keel.mesh.v2.revocation\0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevocationReason {
    Compromised,
    LostOrStolen,
    Retired,
    ScopeDowngrade,
    AdminRemoved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevocationPayload {
    pub version: u16,                // = 2
    pub mesh_id: MeshId,
    pub revocation_epoch: u64,       // local_max_epoch + 1
    pub target_node_id: NodeId,
    pub target_cert_expires_at: i64, // 墓碑仅可在 expires_at + 30d 后归档压缩
    pub revoked_at: i64,
    pub reason: RevocationReason,
    /// 若 target 为 Admin 且为 true：该 Admin 签发的所有 Leaf 证书全网原子级联失效！
    pub cascade_issued_certs: bool,
    pub issuer: CertIssuer,          // Root 可吊销任意角色；DelegatedAdmin 仅可吊销非 Admin 或自吊销
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevocationBundle {
    pub payload: RevocationPayload,
    pub signature: [u8; 64],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer_cert: Option<NodeCert>,
}
```

**五层立体吊销生效机制**：
1. **Path 1 即时踢断**：任何节点（无论来源是本地签发、Gossip、`AuthHello` 还是 `SyncMailbox`）合并新 `RevocationBundle` 时，立即触发 `MeshNode::on_revocation_merged`——扫描本地所有 ALPN 活跃 QUIC 连接，对匹配 `target_node_id`（及被级联的 Leaf）立即调用 `conn.close(0x4B10, b"node_revoked")`，同时销毁其内存 `SessionConsentGrant` 与 `ExecutionLease`。
2. **Path 2 Gossip 秒级泛洪**：在 `keel/ctrl/1` 上立即推送给所有在线 Peer 与可选 `SuperNode`（`< 1s`）。
3. **Path 3 异步信箱落盘 + 密钥轮换**：同步写入 Tier 1/2 `SyncMailbox`（`refs/keel/revocations` 或对象存储），并立即签发新 `KeyRotationBundle(epoch + 1)` 排除被吊销节点。
4. **Path 4 握手前强制补齐**：离线节点上线后在 `AuthHello` 阶段先补齐吊销集合再裁决证书。
5. **Path 5 证书到期兜底**：即使极端隔离离线，90d / 30d 短期证书到期后亦无法续期。

### 4.2 失陷设备爆炸半径隔离矩阵

| 失陷节点类型 | 本地可能暴露资产 | 绝对无法获取或越权的能力 | 应急收敛动作 |
|---|---|---|---|
| **失陷 iPhone (`Mobile`)** | `DeviceKeyPair_Mobile`、轻量会话缓存 | 无 `MeshRootKey`、无源码树与 `.env`/SSH Key、无 `exec`/`tunnel`/`desktop_control`/`mesh_admin` | 任意在线 PC 一键吊销 → 秒级断连 + 轮换 `DataEpochKey` |
| **失陷 Tier 2 公网 Linux (`SuperNode`)** | `DeviceKeyPair_SuperNode`、公网服务自身代码、E2EE 历史密文 | 无 `MeshRootKey`、无 `mesh_admin`/`approve`/`desktop_*`；个人 PC 入站策略默认拒绝 `SuperNode` 发起 `exec`/`tunnel` | 个人 PC 吊销 `SuperNode` + 轮换 `DataEpochKey`；全网无缝回退 Tier 0 + Tier 1，个人桌面零横向渗透 |
| **失陷工作站 (`Workstation`)** | `DeviceKeyPair_B`、该机按需工作树 | 无法签发新节点或吊销他人；无本地 Consent 无法控他机桌面；吊销后无法解密未来信箱 | `Admin` 吊销 → 自动释放/围栏其 `ExecutionLease` + 审计 `refs/keel/wip/*` |
| **失陷委派管理员 (`Admin`)** | `DeviceKeyPair_A`（未触发生物识别则无法解封 `MeshRootKey`） | 无法签发/吊销其他 `Admin`、无法伪造 `Root` 签名 | 干净设备输入 **12 词助记词** 签发 `Root` 级联吊销（`cascade_issued_certs = true`）→ 连坐作废全部幽灵 Leaf 证书 |

### 4.3 九大能力 Scope 位图与三层零信任鉴权公式

```rust
// crates/keel-mesh/src/scope.rs

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshScope {
    Read           = 0,  // 1 << 0
    #[serde(alias = "chat")]
    Interact       = 1,  // 1 << 1  (安全会话/Agent/记忆交互，不涉及宿主机 Shell)
    Approve        = 2,  // 1 << 2  (人类审批门禁：独立于 Interact，防 BOT 自批)
    #[serde(alias = "terminal")]
    Exec           = 3,  // 1 << 3  (PTY/Worktree/宿主机设置/能力借用命令执行)
    Tunnel         = 4,  // 1 << 4  (跨 NAT Loopback TCP 端口转发)
    RepoSync       = 5,  // 1 << 5  (Shadow WIP / Git Bundle / 借用工作树水化)
    #[serde(alias = "desktop:view")]
    DesktopView    = 6,  // 1 << 6  (远程桌面只读画面流，默认永不授予)
    #[serde(alias = "desktop:control")]
    DesktopControl = 7,  // 1 << 7  (远程桌面键鼠输入，默认永不授予，禁授 Mobile/SuperNode)
    #[serde(alias = "admin")]
    MeshAdmin      = 8,  // 1 << 8  (仅 Root 签发 Admin 持有)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScopeSet(pub u32);
```

> **v1 `DeviceScope` 向后兼容映射（零扩权原则）**：`read → Read`、`chat → Interact`、`approve → Approve`、`write → Interact | RepoSync`、`terminal → Exec`、`admin → MeshAdmin`、`desktop:view → DesktopView`、`desktop:control → DesktopControl`。

| Scope | 绑定 ALPN 通道 | 覆盖业务与现有 `KernelRpc` 方法 | 默认授予角色 | 会话级 Consent 要求 |
|---|---|---|---|---|
| `read` | `ctrl`, `rpc` | `ping`, `host_info`, `bootstrap_state`, `list_*`, `query_memories`, `git_diff_summary`, `read_local_file`（受 `firewall` 约束）, `SubscribeEvents` | 全部角色 | 无 |
| `interact` | `ctrl`, `rpc` | `create/save/delete_thread`, `append_stream_item`, `publish_artifact`, `add_inline_note`, `send_acp_prompt`, `start_swarm_run`, `delegate_child_task`, `upsert/delete_memory`, `global_agent` CRUD | Admin, Workstation, Mobile, Runner, SuperNode | 受单写者 `ExecutionLease` 协调 |
| `approve` | `rpc` | `resolve_decision`, `respond_acp_permission`, `reply_delegated_question` | Admin, Workstation, Mobile（**不授 SuperNode/Runner**） | 无（带 `caller_node_id` 审计） |
| `exec` | `rpc` | `pty_*`, `worktree_create/remove`, `add/remove_repo`, `update_settings`, 异构算力借用命令执行 | Admin, Workstation, Runner（**禁授 Mobile；个人桌面默认拒 SuperNode**） | `Supervised` 模式或新节点首次接入需一次确认 |
| `tunnel` | `tunnel` | 跨 NAT 端口转发（默认锁死 `127.0.0.1`/`::1` 白名单端口） | Admin, Workstation, Mobile, Runner, SuperNode | 转发非环回局域网地址强制会话 Consent |
| `repo_sync` | `tunnel`, `ctrl` | Shadow WIP Ref 同步、增量 Git Bundle / Blob 传输、借用 Worktree 水化 | Admin, Workstation, Runner, SuperNode | `RepoWorkspace.firewall == true` 强制拒绝；超 SSD 预算拒绝 |
| `desktop_view` | `media` | 接收 `keel/media/1` 屏幕编码流（严格只读） | **默认永不授予** | **强制三重锁实时 Consent** |
| `desktop_control` | `rpc` + `media` | 注入 `keel/rpc/1` 键鼠/滚轮/IME（运行时强制依赖活跃 `desktop_view`） | **默认永不授予**；`Mobile`/`SuperNode` 协议硬禁止 | **强制三重锁 + 视觉横幅 + 物理键鼠优先 + 防自我提权** |
| `mesh_admin` | `ctrl`, `rpc` | 签发委派证书、生成 `EnrollTicketV2`、吊销非 Admin 节点、轮换 `DataEpochKey` | **仅 Root 签发 Admin** | 高危签发/吊销需本地 UI 确认 |

**运行时三层交集鉴权公式**：宿主机 $T$ 收到对端 $P$ 发起的任意请求时，永远计算三层交集（`LocalInboundPolicy` 仅存本机 SQLite，**绝不同步**；`SessionConsentGrant` 仅存内存，重启/锁屏即清零）：

$$\text{EffectiveScope}(P \to T, \text{op}) = \text{CertScopes}(P) \;\cap\; \text{LocalInboundPolicy}(T, P) \;\cap\; \text{ActiveSessionConsent}(T, P, \text{op})$$

### 4.4 高危会话级 Consent 状态机（重点：Windows 调试 Mac 桌面）

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> PolicyCheck: 对端发送 CtrlConsentFrame RequestConsent
    PolicyCheck --> Denied: 证书缺 Scope / 本机开关关闭 / OS TCC 未授权
    PolicyCheck --> AwaitingLocalUser: 通过静态门控，本机弹出不可伪造确认窗

    AwaitingLocalUser --> Denied: 用户拒绝 或 45s 超时
    AwaitingLocalUser --> ActiveViewOnly: 用户选择 仅查看 (TTL <= 15m)
    AwaitingLocalUser --> ActiveControl: 用户允许控制 (TTL <= 15m)

    ActiveViewOnly --> ActiveControl: 对端申请升级 + 本机二次确认
    ActiveControl --> ActiveViewOnly: 本机点击 暂停控制

    ActiveViewOnly --> Revoked: TTL到期 / Kill-Switch / 锁屏休眠 / 断连
    ActiveControl --> Revoked: TTL到期 / 10m空闲 / Cmd+Shift+Esc / 锁屏休眠 / 断连

    Revoked --> Idle: 立即关停 keel/media/1，丢弃输入帧 (0x4B17)，写审计日志
    Denied --> Idle
```

**Windows 远控 Mac 桌面的六条安全铁律**：
1. **零默认静默接管**：证书与本机 `LocalInboundPolicy.allow_inbound_desktop_*` 均默认关闭；确认窗强制展示校验后的 `display_name + NodeId 短指纹 + 平台 + 链路类型与 RTT + 一键降级为仅查看`。可选「无人值守自控模式」仅允许物理在场经 Touch ID 显式开启、绑定单一 `peer_node_id` 与到期时间，且仍受系统锁屏密码与视觉横幅约束。
2. **输入-画面强绑定（禁盲注）**：`keel/rpc/1` 每条 `InputControlEnvelope` 携带 `grant_id` 与递增 `input_seq`；宿主机校验该 `grant_id` 活跃且**同一连接上存在活跃的 `keel/media/1` 画面流**，防止盲注快捷键。
3. **不可隐藏视觉横幅与物理键鼠优先**：活跃期 Mac 屏幕顶部常驻状态条（含剩余时长、一键暂停、断开）+ 原生 `ScreenCaptureKit` 录制指示器；检测到本地物理键鼠输入自动抑制远端指针 1.5s，硬件热键 `Cmd + Shift + Esc` 瞬时熔断。
4. **防远控自我提权（`RemoteControlledGuardMode`）**：当本机存在任意活跃 `DESKTOP_CONTROL` 授权时，Keel 自动锁定本机高危 UI（`MeshRootKey` 解锁、生成 `EnrollTicket`、修改 `LocalInboundPolicy`、吊销设备、授权新 Consent），拦截一切合成 HID 点击；同时 macOS Secure Input 阻断合成事件操作密码框与 Keychain。
5. **OS 电源与锁屏联动熔断**：监听 macOS `screensDidSleep` / `screenIsLocked`、Windows `WTS_SESSION_LOCK`，触发后 `< 100ms` 销毁全部桌面 `SessionConsentGrant` 并下发 `ReleaseAllKeys` 防卡键。
6. **高危 Consent 控制帧（在 `keel/ctrl/1` Bi-Stream #0 传输，`frame_type = 0x0160..0x0164`）**：包含 `RequestConsent`、`ConsentDecision`、`RenewConsent`、`DowngradeConsent`、`RevokeConsent`。

---

## 5. 四通道多路复用线协议规范（4-Channel ALPN & QoS）

### 5.1 通道拓扑与差异化 QUIC 传输参数

单一对称 `MeshNode` 在同一个 `iroh::Endpoint` 上注册 4 个核心 ALPN（外加 1 个过渡期兼容 ALPN）：

```rust
// crates/keel-mesh/src/alpn.rs

pub const ALPN_CTRL_V1:        &[u8] = b"keel/ctrl/1";   // 常驻控制面：认证、吊销、密钥轮换、心跳、Gossip、能力、租约、Consent、SyncEvent
pub const ALPN_RPC_V1:         &[u8] = b"keel/rpc/1";    // 交互业务面：KernelRpc、流式执行日志、高优远程桌面键鼠输入
pub const ALPN_TUNNEL_V1:      &[u8] = b"keel/tunnel/1"; // 懒建连数据面：跨 NAT Loopback TCP 转发、Git Bundle / Content-Addressed Blob
pub const ALPN_MEDIA_V1:       &[u8] = b"keel/media/1";  // 懒建连媒体面：远期远程桌面低延迟视频/音频/光标流
pub const ALPN_LEGACY_SYNC_V1: &[u8] = b"keel/sync/1";   // 过渡期兼容旧版 v1 客户端（feature = "legacy-sync-v1"）
```

| 通道 ALPN | 建连与回收策略 | 握手早拒绝门槛 (`EndpointHooks`) | `QuicTransportConfig` 关键调优 | `SendStream::set_priority(i32)` 分级（`send_fairness = false`） |
|---|---|---|---|---|
| `keel/ctrl/1` | Peer 在线即常驻 | 合法 `CertBundle`（或有效 `EnrollTicketV2`） | `keep_alive = 15s`, `max_idle_timeout = 45s`, `receive_window = 2 MiB`, `stream_receive_window = 512 KiB`, `max_concurrent_bidi = 32` | Bi#0 认证/吊销/心跳/租约/Consent: **`+100`**；Gossip/Capability: **`+60`**；`SyncEvent` 反熵流: **`+40`** |
| `keel/rpc/1` | 首次 RPC / 远控建连（空闲 5m 回收） | `MeshScope::Read`（逐方法再验三层交集） | `keep_alive = 20s`, `max_idle_timeout = 120s`, `receive_window = 4 MiB`, `stream_receive_window = 1 MiB`, `max_concurrent_bidi = 128` | `InputControl` 键鼠持久流: **`+100`**；审批/取消/抢占: **`+80`**；常规一元 RPC: **`+50`**；Exec/ACP/PTY 流: **`+10`** |
| `keel/tunnel/1` | 懒建连（开端口转发或传 Git/Blob 时） | `Tunnel` 或 `RepoSync` | `keep_alive = 25s`, `max_idle_timeout = 180s`, `receive_window = 16 MiB`, `stream_receive_window = 4 MiB`, `send_window = 16 MiB`, `BbrConfig`, `send_fairness = true` | `TcpForward` 交互预览: **`+20`**；`GitBundleStream` / `BlobTransfer`: **`-20`** |
| `keel/media/1` | 懒建连（仅持有活跃 `SessionConsentGrant`） | `DesktopView` + 活跃 `grant_id` | `keep_alive = 5s`, `max_idle_timeout = 15s`, `datagram_receive_buffer_size = 2 MiB`, `datagram_send_buffer_size = 1 MiB`, `BbrConfig`, `initial_mtu = 1200`, PMTUD 开启 | Bi#0 信令/SPS-PPS/PLI/REMB: **`+100`**；短生命周期 Uni IDR 关键帧: **`+60`**；Datagram P-Frame/FEC/光标: **无流队列、零 HoL** |

### 5.2 统一 8 字节流帧头与 QUIC 错误码注册表

除 `keel/tunnel/1` 握手升级后的原始 TCP 字节流和 `keel/media/1` 16 字节 Datagram 外，所有流消息均使用定长 **8 字节大端二进制帧头**（先校验 `payload_len` 上限再分配缓冲区，杜绝 OOM DoS）：

```text
 0                   1                   2                   3
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
| ver(4b)|cod(4b)|    flags      |         frame_type (u16)     |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                        payload_len (u32 BE)                   |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                       payload (0 .. MAX)                      |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

- `ver`（4 bit）：`0x2`（Protocol v2）。
- `codec`（4 bit）：`0x0 = Postcard`（内部控制/同步/输入高频帧）、`0x1 = JsonUtf8`（兼容 `KernelRpc` 开放参数与调试）、`0x2 = RawBytes`（Git/Blob/PTY 零拷贝块）。
- `flags`（8 bit）：`0x01 = COMPRESSED_DEFLATE`（纯 Rust `miniz_oxide`，强制校验 `MAX_DECOMPRESSED_BYTES` 防解压炸弹）、`0x02 = COMPRESSED_ZSTD`（可选协商）、`0x04 = END_OF_MESSAGE`、`0x08 = PRIORITY_URGENT`。
- **单帧长度硬上限**：`keel/ctrl/1 = 4 MiB`、`keel/rpc/1 = 16 MiB`、`keel/tunnel/1 分块 = 1 MiB`。

#### 统一 QUIC 应用关闭码与流重置码注册表（`0x4B00..0x4B3F`，ASCII `'K' = 0x4B`）

```rust
// crates/keel-mesh/src/error.rs

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshCloseCode {
    // 生命周期 (0x4B00..0x4B0F)
    NormalClose             = 0x4B00,
    ClientDisconnect        = 0x4B01,
    ReplacedByNewerConn     = 0x4B02,
    GoingToSleep            = 0x4B03,

    // 身份、鉴权与隐私 (0x4B10..0x4B1F)
    NodeRevoked             = 0x4B10,
    CertInvalid             = 0x4B11,
    CertExpired             = 0x4B12,
    MeshIdMismatch          = 0x4B13,
    EnrollRejected          = 0x4B14,
    ScopeForbidden          = 0x4B15,
    ConsentRequired         = 0x4B16,
    ConsentRevoked          = 0x4B17,
    EpochStale              = 0x4B18,
    PrivacyPolicyBlocked    = 0x4B19,

    // 线协议与安全防护 (0x4B20..0x4B2F)
    UnsupportedVersion      = 0x4B20,
    ProtocolViolation       = 0x4B21,
    FrameTooLarge           = 0x4B22,
    DecompressLimitExceeded = 0x4B23,

    // 流级重置与资源治理 (0x4B30..0x4B3F, RESET_STREAM / STOP_SENDING)
    StreamCancelled         = 0x4B30,
    MediaSupersededIdr      = 0x4B31,
    DiskBudgetExceeded      = 0x4B32,
    LeaseFenced             = 0x4B33,
    RelayQuotaBlocked       = 0x4B34,
}
```

### 5.3 通道 1：`keel/ctrl/1` 协议帧集

连接建立后，拨号方必须先开 **Bi-Stream #0（PRI `+100`）** 完成 `CtrlAuthFrame` 双向握手与预鉴权吊销同步；认证通过后开放全部控制子协议：

| `frame_type` 区间 | 所属子协议 | 传输流与优先级 | 关键载荷定义 |
|---|---|---|---|
| `0x0100..0x010F` | **认证、入网与续期** (`CtrlAuthFrame`) | Bi-Stream #0 (`+100`) | `EnrollRequest/Response/Ack`、`AuthHello`、`RevocationAndKeyDeltaRequest/Response`、`AuthOk/Reject`、`CertRenewRequest/Response` |
| `0x0110..0x011F` | **心跳与时钟观测** (`HeartbeatFrame`) | Bi-Stream #0 (`+100`) | `Ping { seq, sent_mono_us, active_path_hint }`、`Pong { seq, echo_mono_us, peer_unix_ms, cpu_load_permille }`（活跃期每 10s，连失 3 次进入 `Degraded`） |
| `0x0120..0x012F` | **Peer Gossip 拓扑同步** (`GossipFrame`) | Bi-Stream #0 (`+60`) | `Digest { peer_incarnations, rev_digest, key_rot_digest }`、`Delta { peers: Vec<PeerGossipRecord>, revocations, key_rotations }`；每条 `PeerGossipRecord` 由发端 Ed25519 自签，带单调 `incarnation` 与 `Online/Draining/Sleeping/Offline` 状态 |
| `0x0130..0x013F` | **异构能力清单** (`CapabilityFrame`) | Bi-Stream #0 (`+60`) | 仅在 `capability_digest` 变化时推送 `CapabilityManifest`（OS/架构、CPU/RAM、`DiskBudgetReport`、本地 ACP 引擎列表、能力标签如 `xcodebuild`/`cuda-gpu`、持有仓库 `project_key` 索引、`DesktopMediaCaps`、显式白名单 `forwardable_ports`） |
| `0x0140..0x014F` | **单写者租约协调** (`LeaseCtrlFrame`) | Bi-Stream #0 (`+100`) | `HandoffRequest { logical_thread_id, expected_epoch, requester }`、`HandoffAck { ok, final_wip_oid, released_epoch, deny_reason }`、`WitnessCasRequest/Response`（面向可选 Tier 2 SuperNode 见证）、`LeaseFencedNotice { logical_thread_id, new_epoch, new_holder }` |
| `0x0150..0x015F` | **Local-First 事件增量流** (`SyncStreamFrame`) | 独立 Bi-Stream (`+40`) | `Subscribe { origin_watermarks: BTreeMap<NodeId, u64>, topic_filter, max_batch_size }`、`EventBatch { envelopes }`、`Ack { origin_node_id, persisted_seq }`、`FrontierSummary` |
| `0x0160..0x016F` | **高危会话 Consent** (`CtrlConsentFrame`) | Bi-Stream #0 (`+100`) | `RequestConsent`、`ConsentDecision`、`RenewConsent`、`DowngradeConsent`、`RevokeConsent` |

### 5.4 通道 2：`keel/rpc/1` 协议帧集（业务 RPC、流式日志与高优输入控制）

```rust
// crates/keel-mesh/src/rpc/frames.rs

pub const PRI_INPUT_CONTROL: i32 = 100; // 远程桌面键鼠/滚轮/IME（严格抢占）
pub const PRI_RPC_URGENT:    i32 = 80;  // 审批决议、会话取消、Lease 通知
pub const PRI_RPC_NORMAL:    i32 = 50;  // 常规 KernelRpc 调用
pub const PRI_EXEC_STREAM:   i32 = 10;  // 远端构建/测试/ACP/PTY 流式输出

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RpcFrame {
    /// 0x0201: 兼容现有 KernelRpc::dispatch 全部 method 名，增加幂等键与租约围栏令牌
    Request {
        request_id: [u8; 16],
        idempotency_key: Option<String>,
        method: String,
        params: serde_json::Value,
        expect_stream: bool,
        fencing_token: Option<(u64, NodeId)>, // (lease_epoch, holder_node_id)
        deadline_ms: u32,                     // 默认 30_000
    },
    /// 0x0202: 流式输出分片（配合 RawBytes 零 JSON 转义）
    StreamChunk {
        request_id: [u8; 16],
        seq: u64,
        channel: ExecOutputChannel,           // Stdout | Stderr | AcpDelta | PtyRaw
        data: Vec<u8>,
    },
    /// 0x0203: 信用量背压（初始窗口 256 KiB，防止高频日志撑爆 iOS 内存）
    StreamCredit {
        request_id: [u8; 16],
        grant_bytes: u32,
    },
    /// 0x0204: 最终响应
    Response {
        request_id: [u8; 16],
        ok: bool,
        result: Option<serde_json::Value>,
        error: Option<RpcWireError>,
    },
    /// 0x0205: 主动取消（同步配合 QUIC STOP_SENDING / RESET_STREAM 0x4B30）
    Cancel {
        request_id: [u8; 16],
        reason: String,
    },
}

/// 0x0220: 远程桌面高优输入持久流（Postcard 编码，单事件 16–32B；队列深度 > 1 自动合并连续 PointerMove）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputControlEnvelope {
    pub grant_id: [u8; 16],                   // 强制绑定活跃 SessionConsentGrant
    pub session_id: u8,                       // 强制绑定活跃 keel/media/1 桌面会话
    pub input_seq: u32,                       // 严格递增
    pub client_mono_us: u32,
    pub event: InputControlEvent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InputControlEvent {
    PointerMoveAbs { display_id: u32, x_norm: u16, y_norm: u16 }, // 0..=65535 归一化
    PointerMoveRel { dx: i16, dy: i16 },
    MouseButton { button: u8, pressed: bool },
    Wheel { dx: i16, dy: i16, precise_pixels: bool },
    Key { usb_hid_usage: u16, pressed: bool, modifiers: u8 },     // 跨 OS 统一 USB HID Usage
    ImeCommitText { utf8_text: String },                          // 中文/IME 直传
    ClipboardSync { mime: String, payload: Vec<u8> },             // 上限 1 MiB，需 grant.allow_clipboard
    ReleaseAllKeys,                                               // 断链/失焦自动抬起全部修饰键防卡键
}
```

### 5.5 通道 3：`keel/tunnel/1` 协议帧集（跨 NAT 端口转发与 Git/Blob 流式传输）

每条双向流首帧标明子类型，随后分别进入**零拷贝 TCP 直通**或**配额守卫分块传输**：

1. **跨 NAT Loopback TCP-over-QUIC 端口转发（`0x0301 TcpTunnelOpen / 0x0302 TcpTunnelAck`，PRI `+20`）**：
   - **SSRF 防护铁律**：默认仅允许 `target_ip.is_loopback()`（`127.0.0.1` / `::1`）且 `target_port` 属于本机显式声明的 `forwardable_ports` 或活跃项目 Dev Server 白名单；默认拒绝 `169.254.169.254` 云元数据与局域网其他主机（非环回转发必须经会话 Consent 与 `MeshAdmin` 策略双重放行）。
   - **Raw Splice 升级**：`TcpTunnelAck { ok: true }` 发出后立即退出帧模式，执行 `tokio::io::copy_bidirectional_with_sizes(&mut tcp, &mut quic, 64 * 1024)`，半关闭 `EOF <-> FIN` 完整映射，天然兼容 Vite/Next.js HMR WebSocket、Chrome DevTools、DAP、LSP、PostgreSQL 等全双工 TCP 协议。
2. **流式 Git Bundle / Content-Addressed Blob 传输（`0x0310 TransferOpen / 0x0311 TransferAck`，PRI `-20`）**：
   - **磁盘预算前置守卫**：`TransferOpen` 必须声明 `expected_bytes` 与 `resume_offset`；接收端在落盘前检查本机 `NodeDiskBudget`（触发 LRU GC 后仍不足则返回 `DiskBudgetExceeded` 并重置流 `0x4B32`），保护 Mac SSD 与 iPhone 存储。
   - **边传边校验与直连亲和**：分片走 `FrameCodec::RawBytes`（默认 256 KiB，硬上限 1 MiB），流式计算 `BLAKE3` 校验和后原子 `rename`。当 `expected_bytes > 16 MiB` 且启用 `avoid_public_relay_for_bulk` 时，利用 `noq 1.7` 的 `SendStream::set_affinity(StreamAffinity::Sticky(direct_path_id))` 优先锁定直连路径，避免大包打满公共盲中继配额。

### 5.6 通道 4：`keel/media/1` 远期远程桌面即插即用合约

设计目标：未来接入 macOS `ScreenCaptureKit + VideoToolbox`（H.264/HEVC 硬编）→ Windows `WebCodecs`（`VideoDecoder`）/ iOS `VTDecompressionSession` 时，**零传输重写**，传输增量延迟 **LAN `< 8 ms`、WAN P2P `< 35 ms`**，彻底消灭 TCP/QUIC 队头阻塞。

```mermaid
flowchart LR
    subgraph Mac["采集与编码端 (ScreenCaptureKit + VideoToolbox)"]
        Enc["硬件编码器 (H.264 / HEVC)"]
        Cur["硬件光标监听 (120Hz)"]
        Pacer["1ms Token-Bucket Pacer + GCC ABR"]
        Enc --> Pacer
        Cur --> Pacer
    end

    subgraph Quic["keel/media/1 (单一 QUIC 连接 · 零 HoL 阻塞)"]
        CtrlBi["Bi-Stream #0 (可靠 · PRI +100): Offer/Answer · SPS/PPS · PLI · REMB"]
        IdrUni["短生命周期 Uni-Stream (PRI +60): IDR 关键帧 (新帧生成即 RESET 旧流 0x4B31)"]
        Dgram["QUIC Datagrams RFC 9221: P-Frame 分片 + 可选 XOR-FEC + 120Hz 光标"]
    end

    subgraph Win["解码与渲染端 (Windows WebCodecs / Canvas)"]
        Reasm["Datagram 重组器 (截止 35-80ms)"]
        Dec["硬件 VideoDecoder"]
        Reasm --> Dec
    end

    Pacer --> CtrlBi --> Dec
    Pacer --> IdrUni --> Dec
    Pacer --> Dgram --> Reasm
    Dec -->|"PLI(节流250ms) / REMB(100ms)"| CtrlBi --> Pacer
```

- **为何采用混合三平面**：一张 2K/Retina IDR 关键帧可达 `60–180 KiB`（50–150 个 Datagram），1% 丢包即令整帧丢包率高达 63%；将其放入短生命周期 `Uni-Stream` 既获单帧内部可靠重传，又与其他帧零耦合，且新 IDR 到来时直接 `send.reset(0x4B31)` 止损。小体积实时 P-Frame（`3–25 KiB`）与 `120Hz` 光标走 RFC 9221 Datagram 实现零重传膨胀。
- **16 字节定长 Datagram 二进制头（热路径零堆分配）**：

```text
 0                   1                   2                   3
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|ver|trk| flags |  session_id   |           frame_id (hi)       |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|        frame_id (lo)          |           frag_idx            |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|          frag_count           |      dep_frame_id_delta       |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                       capture_ts_us (u32)                     |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                 media fragment payload (<= MTU - 16)          |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

- `trk`（2 bit）：`00 = VideoDelta(P-Frame)`、`01 = AudioOpus`、`10 = HardwareCursor`、`11 = FecParity`。
- **动态 MTU 与轻量 XOR-FEC**：单片有效载荷 `min(conn.max_datagram_size().unwrap_or(1180), 1200) - 16`；丢包率位于 `1%..5%` 时每 `K = 6` 数据片追加 1 个 XOR 校验包（0-RTT 恢复单包 Wi-Fi 丢包），`< 1%` 关闭 FEC 节省带宽。
- **自适应码率（ABR）与边缘早丢弃**：
  - 每 `100ms` 上报 `ReceiverFeedback`（`loss_permille`、到达间隔抖动、单向延迟梯度、解码队列深度），驱动 AIMD 码率包络：LAN Direct `2–40 Mbps @ 60fps`、WAN P2P `1–12 Mbps @ 60fps`、Private Relay `0.8–6 Mbps @ 30fps`、Public Relay 软上限 `2.5 Mbps @ 24fps` 并给 UI 展示降级提示。
  - 发送端检查 `conn.datagram_send_buffer_space()`，帧龄 `> 50ms` 或缓冲不足直接丢弃非参考 P-Frame；接收端重组截止时间 `(2 * rtt + 25ms).clamp(35ms, 80ms)`，超时跳过依赖帧并以 `>= 250ms` 节流发送 `KeyframeRequest (PLI)`。

---

## 6. NAT 穿透、路径选择、严格隐私策略与自托管 Relay

### 6.1 四级路径优先级与防抖动滞回规则

```text
Tier A: LAN Direct    (mDNS / RFC1918 / IPv6 ULA 局域网直连，RTT ~0.5–2ms，零外网流量)
   │ 跨网段或不可达
   ▼
Tier B: WAN Direct    (QAD 反射 + UDP Hole-Punching / UPnP / PCP 直连，RTT ~5–45ms)
   │ 对称 NAT / 严格防火墙阻断
   ▼
Tier C: Private Relay (用户自托管 Tier 2 Linux Relay，零第三方元数据)
   │ 未部署私有 Relay 且策略允许
   ▼
Tier D: Public Relay  (n0 公共盲加密中继，端到端 TLS 1.3，Tier 0 零服务器兜底)
```

- **升级滞回（Relay → Direct / WAN → LAN）**：候选更优路径需连续 `2` 个路径探针存活且 `candidate_rtt < current_rtt * 1.25 + 5ms`，满足即无感升迁（实现「先经中继秒连，100–400ms 后自动升直连」）。
- **降级冷却（Direct → Relay）**：直连断开或连续 `3s` 丢包 `> 15%` 且 `direct_rtt > relay_rtt * 2.5 + 40ms` 时无缝回落中继，并对该不稳定直连路径施加 `5s` Hold-Down 冷却，杜绝 Wi-Fi 抖动引发乒乓切换。

### 6.2 四级 `PrivacyMode` 与零第三方元数据泄露矩阵

```rust
// crates/keel-mesh/src/config.rs

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyMode {
    /// Tier 0 默认：LAN mDNS + UDP P2P + 私有 Relay(若配) + 公共盲中继兜底
    /// 发布至 n0 Pkarr/DNS 时强制启用 AddrFilter::relay_only()，绝不泄露私网 IP
    Standard,
    /// 优先使用私有 Relay，仅持续不可达时回退公共盲中继
    PreferPrivateRelay,
    /// ★ 严格隐私模式：严禁连接任何公共 Relay，严禁向 n0 Pkarr/DNS 发送任何报文！
    /// 仅允许：LAN mDNS + UDP P2P + 显式配置 Private Relay + Gossip/SyncMailbox 地址交换
    DirectOrPrivateRelayOnly,
    /// 纯局域网隔离（离线内网 / 确定性集成测试）：关闭所有 Relay 与公网解析
    LanDirectOnly,
}
```

| 隐私模式 | `Endpoint::builder` 底座 | `RelayMode` | `AddressLookup` 装配 | `EndpointHooks::before_connect` 拦截 |
|---|---|---|---|---|
| `Standard` | `presets::Minimal` + 自定义装配 | `Custom(private ∪ n0)` | `KeelMdnsLookup` + `MemoryLookup` + `Pkarr(relay_only)` + `DnsLookup` | 放行合法地址 |
| `PreferPrivateRelay` | `presets::Minimal` | `Custom(private + n0_fallback)` | 同上（主发私有 Relay） | 私有优先 |
| **`DirectOrPrivateRelayOnly`** | **`presets::Minimal`**（绝不用 `presets::N0`） | **`Custom(private_only)`**（无私有则 `Disabled`） | **仅** `KeelMdnsLookup` + `MemoryLookup`（零 Pkarr/DNS） | 拒绝一切不在白名单中的 `TransportAddr::Relay`（`0x4B19`） |
| `LanDirectOnly` | `presets::Minimal` | `RelayMode::Disabled` | 仅 `KeelMdnsLookup` + `MemoryLookup` | 拒绝所有 Relay 与公网单播 IP |

### 6.3 Clash / 企业 VPN TUN 共存防护

- 纯 userspace UDP/QUIC 不占系统 VPN 槽位，局域网 mDNS（`224.0.0.251:5353`）与 RFC1918 地址天然绕过代理规则。
- 针对 Clash `fake-ip` 模式（返回 `198.18.0.0/15`）可能劫持私有 Relay 域名解析或拖慢 UDP 链路的问题：
  1. `RelayEndpointSpec` 支持可选 `pinned_bootstrap_ips: Vec<IpAddr>` 作为 DNS 异常兜底（TLS SNI 仍严格校验证书域名）；
  2. 遥测引擎检测到 Relay 解析 IP 落入 `198.18.0.0/15` 时，在 `LinkTelemetrySnapshot.warnings` 上报 `clash_fake_ip_detected`，引导用户将自托管 Relay 域名加入直连规则。

### 6.4 自托管 Relay 部署蓝图（Tier 2 可选公网 Linux Super-Node）

> **协议勘误（对齐 `iroh 1.6 / 1.7` 源码）**：`iroh 1.6/1.7` 已废弃传统明文 UDP STUN，改用基于 QUIC 的 **QAD（QUIC Address Discovery）**，默认 UDP 端口为 **`7842`**。如需适配常见云防火墙 `TCP 443 + UDP 3478` 规则，可在服务端 `tls.quic_bind_addr` 显式绑定 `3478` 并在 Keel 客户端配置 `RelayQuicConfig::new(3478)`。

- **部署推荐**：生产推荐 **独立 `iroh-relay` + `keel-server` 分离运行**（重启 `keel-server` 不中断个人 PC 间中继隧道）；也提供 `feature = "embedded-relay"` 单二进制极简模式（直接共享内存 `MeshTrustStore` 实现 `AccessControl`）。
- **最小端口暴露**：公网仅放行 `TCP 443`（HTTPS Relay `/relay`）与 `UDP 3478`（或 `7842` QAD）；按需开放 `TCP 80`（仅 ACME HTTP-01）；Metrics 严格绑定 `127.0.0.1:9090`。
- **严禁公网开放 `access = "everyone"`**：必须配置静态 `allowlist` 或对接本机 `127.0.0.1` 的动态成员准入回调（基于 `MeshNode` 信任名册与吊销表），并配置速率限制防滥用。

```toml
# /etc/keel-relay/relay.toml（全合成示例配置，无任何真实域名或令牌）
enable_relay = true
enable_quic_addr_discovery = true
min_protocol_version = "iroh-relay-v3"
relay_urls = ["https://relay.keel.example.com/"]
http_bind_addr = "[::]:80"
enable_metrics = true
metrics_bind_addr = "127.0.0.1:9090"

[tls]
https_bind_addr = "[::]:443"
quic_bind_addr = "[::]:3478"
hostname = ["relay.keel.example.com"]
cert_mode = "LetsEncrypt"
cert_dir = "/var/lib/keel-relay/certs"
prod_tls = true
contact = "ops@example.com"

[access.http]
url = "http://127.0.0.1:18443/internal/relay-auth"
# Bearer Token 通过 systemd EnvironmentFile 注入 IROH_RELAY_HTTP_BEARER_TOKEN

[limits]
accept_conn_limit = 50.0
accept_conn_burst = 100
```

- **非 Root `systemd` 安全加固**：以专用系统用户 `keel-relay` 运行，仅授予 `AmbientCapabilities=CAP_NET_BIND_SERVICE`，开启 `NoNewPrivileges=true`、`ProtectSystem=strict`、`ProtectHome=true`。

---

## 7. 连接生命周期状态机、可观测遥测与 Crate 工程布局

### 7.1 `PeerSupervisor` 连接生命周期状态机

```mermaid
stateDiagram-v2
    [*] --> Disconnected
    Disconnected --> Discovering: 启动 / 收到Gossip / 用户触发
    Discovering --> Dialing: 获取候选地址 (mDNS / Memory / Relay)
    Discovering --> BackoffWaiting: 暂无可达地址

    Dialing --> Authenticating: QUIC + TLS 1.3 握手完成
    Dialing --> BackoffWaiting: 拨号超时 (8s)

    Authenticating --> ConnectedRelayed: 证书与预鉴权通过 (仅中继)
    Authenticating --> ConnectedDirect: 证书与预鉴权通过 (含直连)
    Authenticating --> Revoked: 吊销/证书无效 (终态 0x4B10..12)

    ConnectedRelayed --> ConnectedDirect: 打洞或 mDNS 成功 (滞回升迁)
    ConnectedDirect --> ConnectedRelayed: 直连中断或严重丢包 (5s 冷却回落)

    ConnectedDirect --> Degraded: 心跳连续失败 >= 2
    ConnectedRelayed --> Degraded: 心跳连续失败 >= 2
    Degraded --> ConnectedDirect: 探测恢复直连
    Degraded --> ConnectedRelayed: 探测恢复中继
    Degraded --> Migrating: 路径全失 / 网卡变更

    ConnectedDirect --> Migrating: Wi-Fi <-> 5G 切换
    ConnectedRelayed --> Migrating: Wi-Fi <-> 5G 切换
    Migrating --> ConnectedDirect: QUIC 迁移成功 (直连)
    Migrating --> ConnectedRelayed: QUIC 迁移成功 (中继)
    Migrating --> BackoffWaiting: 迁移超时 (6s)

    ConnectedDirect --> Suspended: OS 休眠 / iOS 进后台
    ConnectedRelayed --> Suspended: OS 休眠 / iOS 进后台
    Suspended --> Migrating: OS 唤醒 / iOS 回前台 (归零退避)

    BackoffWaiting --> Discovering: 退避到期 / 网络恢复 (归零退避)
    ConnectedDirect --> Revoked: 合并新吊销记录 (立即 conn.close)
    ConnectedRelayed --> Revoked: 合并新吊销记录 (立即 conn.close)
    Revoked --> [*]
```

**关键边缘规程**：
- **OS 休眠 / iOS 进后台**：发送 `SessionClose("os_suspend")` 关闭 `keel/media/1`、best-effort 发出 `Gossip(Sleeping)`、冻结心跳与重连定时器（零后台耗电，离线提醒交由现有盲推送 `remote/push.rs`）。
- **OS 唤醒 / Wi-Fi ↔ 5G 切换**：接入 OS 原生事件（macOS `NSWorkspace` / `NWPathMonitor`、Windows `WM_POWERBROADCAST`、Linux `systemd-logind`、iOS `scenePhase`）立即调用 **`endpoint.network_change().await`** 并将退避计数归零；在 `max_idle_timeout` 内 QUIC 通过 Connection ID 无感迁移不断流，超时 6s 则 `0ms` 快速重拨。
- **带抖动指数退避**：`0ms → ~500ms → ~1s → ~2s → ~4s → ~8s → ~15s → ~30s`（±25% Full Jitter，后台节能上限 `120s`）。

### 7.2 面向 UI 的链路遥测契约（Desktop React 19 + iOS SwiftUI）

`TelemetryHub` 事件驱动订阅 `Connection::path_events()`，路径切换时立即上报，诊断面板打开时每 `2s` 节流推送，常规状态每 `10s` 低频刷新：

```rust
// crates/keel-mesh/src/telemetry.rs

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    LanDirect,    // 局域网直连
    WanDirect,    // 广域网 UDP 打洞直连
    PrivateRelay, // 自托管私有中继
    PublicRelay,  // 公共盲中继（降级提示）
    Offline,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkTelemetrySnapshot {
    pub peer_id: String,                       // 64-char hex NodeId
    pub device_name: String,
    pub role: NodeRole,
    pub state: String,                         // connected | degraded | migrating | backoff | suspended | offline | revoked
    pub path_kind: PathKind,
    pub selected_remote_addr: Option<String>,
    pub rtt_ms: Option<u32>,
    pub rtt_min_ms: Option<u32>,
    pub jitter_ms: Option<u32>,
    pub packet_loss_permille: u16,
    pub tx_bps: u64,
    pub rx_bps: u64,
    pub active_mtu: u16,
    pub active_channels: Vec<String>,          // ["keel/ctrl/1", "keel/rpc/1", ...]
    pub remote_desktop_ready: bool,            // 已授 DesktopView 且 RTT/丢包达流畅阈值
    pub nat_type: String,
    pub warnings: Vec<String>,                 // ["clash_fake_ip_detected", "public_relay_throttled", "clock_skew_warning"]
    pub sampled_at_unix_ms: i64,
}
```

### 7.3 统一 Cargo Workspace、Crate 模块布局与依赖计划

```text
keel/
├── Cargo.toml                     # 统一 Workspace (resolver = "2", 唯一 Cargo.lock)
├── crates/
│   ├── keel-mesh/                 # ★ L3 个人网格基础库（零 tauri / 零 uniffi / 零 C-OpenSSL）
│   │   ├── Cargo.toml             # features: desktop / server / mobile / mdns / tunnel / media / legacy-sync-v1 / embedded-relay
│   │   └── src/
│   │       ├── lib.rs             # MeshNode 统一对称入口 & MeshApplicationHooks trait
│   │       ├── config.rs          # MeshConfig, PrivacyMode, RelayEndpointSpec, QuicProfile
│   │       ├── error.rs           # MeshError, MeshCloseCode (0x4B00..0x4B3F)
│   │       ├── identity.rs        # MeshId, NodeId, MeshRootKey (BIP-39), KeyVault trait
│   │       ├── cert.rs            # NodeCertPayload, NodeCert, CertBundle, Depth<=1 校验与续期
│   │       ├── revocation.rs      # RevocationBundle (G-Set CRDT) 与级联失效引擎
│   │       ├── key_rotation.rs    # DataEpochKey + X25519 KeyRotationBundle 信封轮换
│   │       ├── scope.rs           # 9 位 MeshScope / ScopeSet(u32) + v1 兼容映射
│   │       ├── policy.rs          # LocalInboundPolicy, SessionConsentGrant, authorize_operation()
│   │       ├── enroll.rs          # EnrollTicketV2 (keel://enroll?v=2&t=...) 与 SAS 校验
│   │       ├── alpn.rs            # 4 通道 ALPN + legacy keel/sync/1
│   │       ├── wire.rs            # 8B MeshFrameHeader + Postcard/Json/RawBytes + Deflate 防炸弹编解码
│   │       ├── node.rs            # 单一对称 MeshNode (单 Endpoint + Router + 吊销实时踢断)
│   │       ├── hooks.rs           # iroh EndpointHooks (握手前隐私过滤 + 握手后早拒绝)
│   │       ├── discovery/         # MemoryLookup + #[cfg(feature="mdns")] _keel-mesh._udp + 可选 Pkarr(relay_only)
│   │       ├── routing/           # 4 级路径策略 + KeelPathSelector 滞回切换
│   │       ├── ctrl/              # keel/ctrl/1 会话机、心跳、Gossip、Capability、Lease、Consent、SyncStream
│   │       ├── rpc/               # keel/rpc/1 优先级调度、信用量流控、InputControl 合并流
│   │       ├── tunnel/            # keel/tunnel/1 Loopback TCP Raw Splice + Git/Blob BLAKE3 传输
│   │       ├── media/             # keel/media/1 16B Datagram、XOR-FEC、IDR Uni-Stream、Pacer/ABR
│   │       ├── lifecycle.rs       # PeerSupervisor、OS 休眠唤醒、Wi-Fi<->5G 迁移、Full-Jitter 退避
│   │       ├── telemetry.rs       # PathEvent 监听与 LinkTelemetrySnapshot 聚合
│   │       └── relay_server.rs    # #[cfg(feature="embedded-relay")] 嵌入式 iroh-relay 封装
│   ├── keel-sync/                 # Local-First SyncEvent、SyncMailbox、Shadow WIP、Rehydration（见架构文档）
│   ├── keel-mobile-ffi/           # 薄 UniFFI 0.29 胶水（删除重复 protocol.rs，iOS Keychain 注入 KeyVault）
│   └── keel-server/               # 无头 Linux 7x24 守护进程（独立拆出，彻底解除对 tauri GUI 依赖）
└── src-tauri/                     # Tauri v2 桌面微内核（依赖 keel-mesh[desktop] + keel-sync）
```

#### 核心依赖兼容性矩阵（全纯 Rust，验证覆盖 `aarch64-apple-ios` / macOS / Windows / Linux）

| Crate | 锁定版本 | 来源与用途说明 |
|---|---|---|
| `iroh` / `iroh-relay` | `1.7`（`noq 1.7`） | 已在 `keel-mobile-ffi/Cargo.lock` 验证；`tls-ring-ml-kem` + `fast-apple-datapath`；`iroh-relay/server` 仅挂于 `embedded-relay` feature |
| `ed25519-dalek` / `x25519-dalek` | `3.0` / `2.0` | Ed25519 严格验签 + 独立 X25519 密钥协商（复用现有 `curve25519-dalek 5.1`） |
| `chacha20poly1305` / `blake3` | `0.10` / `1.8` | 标准 AEAD（`XChaCha20Poly1305`）与高速哈希/KDF；纯 Rust 零 OpenSSL |
| `bip39` / `subtle` / `zeroize` | `2.1` / `2.6` / `1.9` | 12 词根助记词、常量时间比对、内存密钥自动清零（`subtle`/`zeroize` 已在现有锁文件中） |
| `postcard` / `serde_json` / `flate2` | `1.2` / `1` / `1.1` | 紧凑规范二进制编码、兼容 RPC JSON、`flate2(rust_backend/miniz_oxide)` 零 C 依赖压缩 |
| `mdns-sd` | `0.13`（可选 `mdns`） | 纯 userspace 局域网发现；iOS `Info.plist` 声明 `NSLocalNetworkUsageDescription` 与 `_keel-mesh._udp` |
| `tokio` / `uniffi` | `1.54` / `0.29` | `keel-mesh` 仅依赖最小 `tokio` 子集且不引入 `uniffi`；iOS 构建维持 `IPHONEOS_DEPLOYMENT_TARGET=17.0` |

### 7.4 SQLite 身份与安全治理表（幂等增量迁移）

保留现有 `paired_devices` 与 `remote_hosts` 表支持 v1 过渡兼容，在 `src-tauri/src/store/schema.rs` 的 WAL + `foreign_keys = ON` 数据库中新增 6 张幂等表：

```sql
-- 1. 本机所属 Personal Mesh 身份锚点（单行）
CREATE TABLE IF NOT EXISTS mesh_identity (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    mesh_id TEXT NOT NULL,                  -- 64-char hex (MeshRootPubKey)
    mesh_name TEXT NOT NULL,
    root_recovery_pubkey TEXT NOT NULL,     -- 64-char hex (RootRecoveryEncPubKey)
    self_node_id TEXT NOT NULL,             -- 64-char hex (iroh::EndpointId)
    self_enc_pubkey TEXT NOT NULL,          -- 64-char hex (local X25519 pubkey)
    self_cert_bundle_blob BLOB NOT NULL,    -- postcard(CertBundle)
    effective_revocation_epoch INTEGER NOT NULL DEFAULT 1,
    active_data_key_id TEXT NOT NULL,       -- 32-char hex
    last_revocation_sync_at INTEGER,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- 2. 全网已发现节点目录与证书缓存
CREATE TABLE IF NOT EXISTS mesh_node_certs (
    node_id TEXT PRIMARY KEY,
    mesh_id TEXT NOT NULL,
    enc_pubkey TEXT NOT NULL,
    role TEXT NOT NULL,                     -- admin | workstation | mobile | runner | super_node
    platform TEXT NOT NULL,
    display_name TEXT NOT NULL,
    granted_scopes_mask INTEGER NOT NULL,
    issuer_node_id TEXT,                    -- NULL == Root
    issued_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    cert_epoch INTEGER NOT NULL,
    cert_bundle_blob BLOB NOT NULL,
    last_endpoint_addr_json TEXT,
    last_seen_at INTEGER,
    is_revoked INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_mesh_certs_issuer ON mesh_node_certs(issuer_node_id);

-- 3. 签名吊销集合（G-Set CRDT，主键为 record_hash，免疫并发同 epoch 覆盖）
CREATE TABLE IF NOT EXISTS mesh_revocations (
    record_hash TEXT PRIMARY KEY,           -- 64-char hex BLAKE3
    mesh_id TEXT NOT NULL,
    revocation_epoch INTEGER NOT NULL,
    target_node_id TEXT NOT NULL,
    target_cert_expires_at INTEGER NOT NULL,
    revoked_at INTEGER NOT NULL,
    reason TEXT NOT NULL,
    cascade_issued_certs INTEGER NOT NULL DEFAULT 1,
    issuer_node_id TEXT,
    bundle_blob BLOB NOT NULL               -- postcard(RevocationBundle)
);
CREATE INDEX IF NOT EXISTS idx_mesh_rev_target ON mesh_revocations(target_node_id);
CREATE INDEX IF NOT EXISTS idx_mesh_rev_epoch  ON mesh_revocations(revocation_epoch DESC);

-- 4. 签名数据密钥轮换记录（用于新节点补拉与跨纪元解密）
CREATE TABLE IF NOT EXISTS mesh_key_rotations (
    bundle_hash TEXT PRIMARY KEY,           -- 64-char hex BLAKE3
    mesh_id TEXT NOT NULL,
    revocation_epoch INTEGER NOT NULL,
    data_key_id TEXT NOT NULL,              -- 32-char hex
    issued_at INTEGER NOT NULL,
    bundle_blob BLOB NOT NULL               -- postcard(KeyRotationBundle)
);
CREATE INDEX IF NOT EXISTS idx_mesh_krot_epoch ON mesh_key_rotations(revocation_epoch DESC);

-- 5. 本机入站策略防火墙（严格永不同步）
CREATE TABLE IF NOT EXISTS mesh_inbound_policy (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    policy_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- 6. 不可变安全审计日志（入网、续期、吊销、密钥轮换、高危 Consent 申请/授权/熔断）
CREATE TABLE IF NOT EXISTS mesh_audit_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    timestamp INTEGER NOT NULL,
    event_kind TEXT NOT NULL,
    actor_node_id TEXT,
    target_node_id TEXT,
    scope_mask INTEGER,
    detail_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_mesh_audit_ts ON mesh_audit_log(timestamp DESC);
```
