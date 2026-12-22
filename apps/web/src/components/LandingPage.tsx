import { useState } from 'react';
import type { AccountUser, AuthProvidersResponse } from '../api';
import { buildGoogleAuthStartUrl } from '../api';
import {
  EngineBrandIcon,
  GoogleLogo,
  KeelLogo,
  type PreviewEngineId,
} from './KeelLogo';

export interface LandingPageProps {
  user: AccountUser | null;
  providers: AuthProvidersResponse | null;
  onNavigate: (to: string, hash?: string) => void;
  highlightDownload?: boolean;
}

type PreviewTab = 'chat' | 'mesh' | 'remote';
type DeployTab = 'supernode' | 'portal';

const RELEASES_URL = 'https://github.com/langchou/keel/releases';

const PREVIEW_ENGINES: ReadonlyArray<{
  id: PreviewEngineId;
  name: string;
  model: string;
}> = [
  { id: 'antigravity', name: 'Antigravity', model: 'Gemini 2.5 Pro' },
  { id: 'claudecode', name: 'Claude Code', model: 'Claude Sonnet 4' },
  { id: 'codex', name: 'Codex', model: 'o4-mini' },
  { id: 'gemini', name: 'Gemini CLI', model: 'Gemini 2.5 Flash' },
  { id: 'opencode', name: 'OpenCode', model: 'DeepSeek R1' },
  { id: 'goose', name: 'Goose', model: 'Local / MCP' },
];

const DEPLOY_SNIPPETS: Record<
  DeployTab,
  { label: string; title: string; command: string; hint: string }
> = {
  supernode: {
    label: '一键安装 Super-Node',
    title: 'Linux VPS · Tier 2 私人中继 & 7×24 共享 BOT',
    command: `curl -fsSL https://github.com/langchou/keel/releases/latest/download/install-keel-server.sh \\
  | KEEL_ENROLL_TICKET='keel://enroll?v=2&t=...' bash`,
    hint: '纯 Rust 无头守护进程（零 Tauri/WebKit 依赖），仅保存 XChaCha20-Poly1305 盲密文，绝不持有 MeshRootKey。',
  },
  portal: {
    label: '启动官网与账号门户',
    title: '自托管 Google OAuth 2.0 + 个人网格目录 + Web 门户',
    command: `KEEL_PUBLIC_URL="https://keel.example.com" \\
KEEL_GOOGLE_CLIENT_ID="<your-google-client-id>" \\
KEEL_GOOGLE_CLIENT_SECRET="<your-google-client-secret>" \\
KEEL_WEB_DIST_DIR="/var/www/keel-web" \\
keel-server account-serve --listen 127.0.0.1:8791`,
    hint: '配合 Caddy / Nginx 自动签发 HTTPS 证书，即可为桌面端与 Web 端提供统一 Google OAuth 登录与零知识保险库同步。',
  },
};

export function LandingPage({
  user,
  providers,
  onNavigate,
  highlightDownload = false,
}: LandingPageProps) {
  const [previewTab, setPreviewTab] = useState<PreviewTab>('chat');
  const [activeEngine, setActiveEngine] = useState<PreviewEngineId>('antigravity');
  const [deployTab, setDeployTab] = useState<DeployTab>('supernode');
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const selectedEngineMeta =
    PREVIEW_ENGINES.find((item) => item.id === activeEngine) || PREVIEW_ENGINES[0];

  const versionLabel = providers?.version ? `v${providers.version.replace(/^v/i, '')}` : 'v0.4.24';

  const handleGoogleAction = () => {
    if (user) {
      onNavigate('/account');
      return;
    }
    if (providers?.googleEnabled) {
      window.location.assign(buildGoogleAuthStartUrl({ client: 'web', redirectUri: '/account' }));
    } else {
      onNavigate('/login');
    }
  };

  const handleCopy = async (key: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedKey(key);
      window.setTimeout(() => {
        setCopiedKey((current) => (current === key ? null : current));
      }, 2000);
    } catch {
      // fallback for restricted clipboard
      const textarea = document.createElement('textarea');
      textarea.value = text;
      textarea.style.position = 'fixed';
      textarea.style.opacity = '0';
      document.body.appendChild(textarea);
      textarea.select();
      document.execCommand('copy');
      document.body.removeChild(textarea);
      setCopiedKey(key);
      window.setTimeout(() => {
        setCopiedKey((current) => (current === key ? null : current));
      }, 2000);
    }
  };

  return (
    <main className="landing-main">
      {/* ==================== Hero Section ==================== */}
      <section className="hero-section">
        <div className="container hero-container">
          <div className="hero-badge">
            <span className="hero-badge-dot" aria-hidden="true" />
            <span className="mono">{versionLabel}</span>
            <span className="hero-badge-sep" aria-hidden="true">·</span>
            <span>Local-First Personal Mesh ADE</span>
          </div>

          <h1 className="hero-title">一个工作台，连通你的所有智能体与设备</h1>

          <p className="hero-subhead">
            基于 Tauri v2 与 Rust 微内核打造的本地优先智能体开发环境。统一多引擎对话工作台、纯用户态
            Personal Mesh 个人设备网格、跨系统原生远程调试与零知识账号同步，让工作流在 macOS / Windows /
            Linux / iOS 之间无缝延续。
          </p>

          <div className="hero-actions">
            <button
              type="button"
              className="btn btn-primary btn-lg"
              onClick={() => onNavigate('/download', 'download')}
            >
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
                <polyline points="7 10 12 15 17 10" />
                <line x1="12" y1="15" x2="12" y2="3" />
              </svg>
              <span>下载桌面客户端</span>
            </button>

            <button
              type="button"
              className="btn btn-surface btn-lg"
              onClick={handleGoogleAction}
            >
              {user ? (
                <>
                  <span>进入账号中心</span>
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                    <path d="M5 12h14" />
                    <path d="m12 5 7 7-7 7" />
                  </svg>
                </>
              ) : (
                <>
                  <GoogleLogo size={16} />
                  <span>使用 Google 登录账号</span>
                </>
              )}
            </button>
          </div>

          <p className="hero-footnote">
            macOS · Windows · Linux · iPhone Companion · 本地优先，无需注册即可离线完整运行
          </p>

          {/* Interactive Miniature Keel Desktop Workbench Preview */}
          <div className="workbench-showcase">
            <div className="workbench-tabs" role="tablist" aria-label="Keel 桌面工作台交互预览">
              <button
                type="button"
                role="tab"
                aria-selected={previewTab === 'chat'}
                className={`workbench-tab ${previewTab === 'chat' ? 'active' : ''}`}
                onClick={() => setPreviewTab('chat')}
              >
                <span className="workbench-tab-idx mono">01</span>
                <span>多引擎对话</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={previewTab === 'mesh'}
                className={`workbench-tab ${previewTab === 'mesh' ? 'active' : ''}`}
                onClick={() => setPreviewTab('mesh')}
              >
                <span className="workbench-tab-idx mono">02</span>
                <span>Personal Mesh</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={previewTab === 'remote'}
                className={`workbench-tab ${previewTab === 'remote' ? 'active' : ''}`}
                onClick={() => setPreviewTab('remote')}
              >
                <span className="workbench-tab-idx mono">03</span>
                <span>远程调试</span>
              </button>
            </div>

            <div className="wb-window">
              {/* Native macOS-inspired 38px TitleBar */}
              <div className="wb-titlebar">
                <div className="wb-titlebar-left">
                  <div className="wb-lights" aria-hidden="true">
                    <span />
                    <span />
                    <span />
                  </div>
                  <div className="wb-brand-lockup">
                    <KeelLogo size={15} />
                    <span>Keel</span>
                  </div>
                </div>
                <div className="wb-titlebar-center mono">
                  {previewTab === 'chat' && 'keel-core · 跨平台账户与 Mesh 集成'}
                  {previewTab === 'mesh' && 'Personal Mesh · kmesh#7a9f…3c1e'}
                  {previewTab === 'remote' && 'Remote Debug · MacBook Pro ← Windows RTX'}
                </div>
                <div className="wb-titlebar-right">
                  <span className="wb-mesh-pill mono">
                    <span className="wb-dot-ok" aria-hidden="true" />
                    4 节点 · 12ms
                  </span>
                  <kbd className="wb-kbd mono">⌘K</kbd>
                </div>
              </div>

              {/* Workbench Body */}
              <div className="wb-body">
                {/* Quiet Orca-style Sidebar */}
                <aside className="wb-sidebar" aria-hidden="true">
                  <div className="wb-new-chat">
                    <span>+ 新对话</span>
                    <kbd className="mono">⌘N</kbd>
                  </div>

                  <div className="wb-side-group">
                    <div className="wb-side-label">工作区项目</div>
                    <div className={`wb-side-item ${previewTab === 'chat' ? 'active' : ''}`}>
                      <span className="wb-side-title">keel-core</span>
                      <span className="wb-side-count mono">3</span>
                    </div>
                    <div className="wb-side-sub">重构零知识恢复保险库</div>
                    <div className="wb-side-sub muted">优化 iroh-relay 握手延迟</div>
                    <div className={`wb-side-item ${previewTab === 'remote' ? 'active' : ''}`}>
                      <span className="wb-side-title">ios-companion</span>
                      <span className="wb-side-count mono">2</span>
                    </div>
                    <div className={`wb-side-item ${previewTab === 'mesh' ? 'active' : ''}`}>
                      <span className="wb-side-title">sg-oracle-bot</span>
                      <span className="wb-side-count mono">1</span>
                    </div>
                  </div>

                  <div className="wb-side-group">
                    <div className="wb-side-label">常驻共享 BOT</div>
                    <div className="wb-bot-row">
                      <span>release-watcher</span>
                      <span className="wb-tag-ok mono">7×24</span>
                    </div>
                    <div className="wb-bot-row">
                      <span>ci-triage-agent</span>
                      <span className="wb-tag-muted mono">IDLE</span>
                    </div>
                  </div>

                  <div className="wb-side-dock">
                    <span>智能体</span>
                    <span>·</span>
                    <span>网格</span>
                    <span>·</span>
                    <span>设置</span>
                  </div>
                </aside>

                {/* Main Interactive Stage */}
                <div className="wb-stage">
                  {previewTab === 'chat' && (
                    <div className="wb-chat-stage">
                      <div className="wb-chat-stream">
                        <div className="wb-msg-user">
                          帮我在 Mac Studio 节点跑完 Rust 测试，并生成零知识恢复保险库的加密单元测试。
                        </div>

                        <div className="wb-msg-ai">
                          <div className="wb-ai-head">
                            <EngineBrandIcon
                              engine={selectedEngineMeta.id}
                              size={15}
                              title={selectedEngineMeta.name}
                            />
                            <span className="wb-ai-engine">{selectedEngineMeta.name}</span>
                            <span className="wb-ai-model mono">{selectedEngineMeta.model}</span>
                          </div>

                          <div className="wb-tool-pill">
                            <span className="wb-tool-badge mono">MESH EXEC</span>
                            <span className="wb-tool-cmd mono">
                              cargo test --lib account @ mac-studio
                            </span>
                            <span className="wb-tool-meta mono">14 passed · 0.84s</span>
                          </div>

                          <p className="wb-ai-prose">
                            已在远程节点 <code className="mono">mac-studio</code> 完成校验：PBKDF2-HMAC-SHA256
                            密钥派生与 <code className="mono">XChaCha20-Poly1305</code> 密文认证全部通过，错误口令会严格触发
                            AEAD 拒绝。
                          </p>

                          <div className="wb-diff-snippet mono">
                            <div className="wb-diff-head">
                              <span>src-tauri/src/account.rs</span>
                              <span className="wb-diff-stats">
                                <span className="diff-add">+28</span>
                                <span className="diff-del">-4</span>
                              </span>
                            </div>
                            <div className="wb-diff-line add">
                              + let cipher = XChaCha20Poly1305::new(Key::from_slice(&amp;key));
                            </div>
                            <div className="wb-diff-line add">
                              + cipher.encrypt(XNonce::from_slice(&amp;nonce), Payload &#123; msg, aad &#125;)?
                            </div>
                          </div>
                        </div>
                      </div>

                      {/* Interactive Composer with Clickable Engine Switcher */}
                      <div className="wb-composer">
                        <div className="wb-composer-input">
                          继续对话，或输入 <span className="mono">/swarm</span> 启动多代理并行任务…
                        </div>
                        <div className="wb-composer-bar">
                          <div className="wb-engine-pills" aria-label="切换预览引擎">
                            {PREVIEW_ENGINES.map((engine) => (
                              <button
                                key={engine.id}
                                type="button"
                                className={`wb-engine-pill ${activeEngine === engine.id ? 'active' : ''}`}
                                onClick={() => setActiveEngine(engine.id)}
                                title={`切换为 ${engine.name}`}
                              >
                                <EngineBrandIcon engine={engine.id} size={13} title={engine.name} />
                                <span>{engine.name}</span>
                              </button>
                            ))}
                          </div>
                          <span className="wb-send-pill mono">⏎ 发送</span>
                        </div>
                      </div>
                    </div>
                  )}

                  {previewTab === 'mesh' && (
                    <div className="wb-mesh-stage">
                      <div className="wb-mesh-summary">
                        <div>
                          <div className="wb-panel-eyebrow">PERSONAL MESH · ZERO-PRIVILEGE</div>
                          <div className="wb-panel-title">4 台个人设备已端到端互联</div>
                        </div>
                        <div className="wb-crypto-badge mono">XChaCha20-Poly1305 · E2EE</div>
                      </div>

                      <div className="wb-mesh-grid">
                        <div className="wb-node-card">
                          <div className="wb-node-top">
                            <span className="wb-node-name">MacBook Pro M4</span>
                            <span className="wb-role-pill primary">Admin</span>
                          </div>
                          <div className="wb-node-meta mono">macOS · arm64 · Local Host</div>
                          <div className="wb-node-foot">
                            <span className="wb-cap-pill">Chat</span>
                            <span className="wb-cap-pill">DesktopView</span>
                            <span className="wb-rtt mono">0ms</span>
                          </div>
                        </div>

                        <div className="wb-node-card">
                          <div className="wb-node-top">
                            <span className="wb-node-name">Windows RTX 4090</span>
                            <span className="wb-role-pill">Workstation</span>
                          </div>
                          <div className="wb-node-meta mono">Windows 11 · x86_64 · Tier 0 P2P</div>
                          <div className="wb-node-foot">
                            <span className="wb-cap-pill">Exec</span>
                            <span className="wb-cap-pill">Tunnel</span>
                            <span className="wb-rtt ok mono">12ms</span>
                          </div>
                        </div>

                        <div className="wb-node-card">
                          <div className="wb-node-top">
                            <span className="wb-node-name">SG-Oracle Hub</span>
                            <span className="wb-role-pill accent">Super-Node</span>
                          </div>
                          <div className="wb-node-meta mono">Linux · arm64 · Tier 2 Blind Relay</div>
                          <div className="wb-node-foot">
                            <span className="wb-cap-pill">Relay</span>
                            <span className="wb-cap-pill">7×24 BOT</span>
                            <span className="wb-rtt mono">38ms</span>
                          </div>
                        </div>

                        <div className="wb-node-card">
                          <div className="wb-node-top">
                            <span className="wb-node-name">iPhone 16 Pro</span>
                            <span className="wb-role-pill">Companion</span>
                          </div>
                          <div className="wb-node-meta mono">iOS 18 · SwiftUI · 移动审批</div>
                          <div className="wb-node-foot">
                            <span className="wb-cap-pill">Approve</span>
                            <span className="wb-cap-pill">Steer</span>
                            <span className="wb-rtt mono">41ms</span>
                          </div>
                        </div>
                      </div>

                      <div className="wb-tier-bar">
                        <div className="wb-tier-step active">
                          <span className="mono">Tier 0</span>
                          <span>零服务器 NAT 直连</span>
                        </div>
                        <span className="wb-tier-arrow" aria-hidden="true">→</span>
                        <div className="wb-tier-step active">
                          <span className="mono">Tier 1</span>
                          <span>异步加密信箱</span>
                        </div>
                        <span className="wb-tier-arrow" aria-hidden="true">→</span>
                        <div className="wb-tier-step active">
                          <span className="mono">Tier 2</span>
                          <span>公网 Super-Node</span>
                        </div>
                      </div>
                    </div>
                  )}

                  {previewTab === 'remote' && (
                    <div className="wb-remote-stage">
                      <div className="wb-remote-chat">
                        <div className="wb-remote-label mono">LOCAL AGENT · WINDOWS</div>
                        <div className="wb-mini-bubble">
                          在远程 Mac 上启动 iOS 模拟器，验证 SwiftUI 底部安全区边距。
                        </div>
                        <div className="wb-mini-ai">
                          <div className="wb-tool-pill compact">
                            <span className="wb-tool-badge mono">TUNNEL</span>
                            <span className="mono">:5173 → mac:5173</span>
                          </div>
                          <p>
                            已通过 <code className="mono">keel/media/1</code> 建立低延迟视口流，并触发 Xcode
                            预览构建。右侧实时画面可直接交互调试。
                          </p>
                        </div>
                        <div className="wb-remote-term mono">
                          <div>$ xcodebuild -scheme KeelMobile -destination &quot;iPhone 16 Pro&quot;</div>
                          <div className="term-ok">** BUILD SUCCEEDED (3.4s) **</div>
                        </div>
                      </div>

                      <div className="wb-remote-viewport">
                        <div className="wb-viewport-bar mono">
                          <span>
                            <span className="wb-dot-ok" aria-hidden="true" /> MacBook Pro M4 · Screen
                          </span>
                          <span>1440×900 · 60fps · 14ms</span>
                        </div>
                        <div className="wb-viewport-canvas">
                          <div className="wb-sim-chrome">
                            <div className="wb-sim-notch" />
                            <div className="wb-sim-header">
                              <span className="wb-sim-title">Keel Mobile</span>
                              <span className="wb-tag-ok mono">Mesh 4</span>
                            </div>
                            <div className="wb-sim-card">
                              <div className="wb-sim-card-t">等待审批 · 部署发布脚本</div>
                              <div className="wb-sim-card-s mono">sg-oracle-hub · SHA256 verified</div>
                              <div className="wb-sim-actions">
                                <span className="wb-sim-btn primary">批准执行</span>
                                <span className="wb-sim-btn">查看日志</span>
                              </div>
                            </div>
                          </div>
                          <div className="wb-viewport-hint">
                            <span>原生双步确认防护 · 无需 SSH / VNC / 第三方 VPN</span>
                          </div>
                        </div>
                      </div>
                    </div>
                  )}
                </div>
              </div>
            </div>
          </div>
        </div>
      </section>

      {/* ==================== Core Architecture Grid (4 Cards) ==================== */}
      <section id="features" className="section-block">
        <div className="container">
          <div className="section-header">
            <div className="section-eyebrow mono">ARCHITECTURE</div>
            <h2 className="section-title">为跨设备、多引擎的日常工程流而生</h2>
            <p className="section-desc">
              用克制的原生交互收敛复杂基础设施——单机离线时极速专注，多机互联时自动升级为你的私人分布式开发环境。
            </p>
          </div>

          <div className="arch-grid">
            {/* Card 1 */}
            <article className="arch-card">
              <div className="arch-card-top">
                <span className="arch-index mono">01</span>
                <span className="arch-tag mono">Multi-Engine ACP</span>
              </div>
              <h3 className="arch-card-title">统一多引擎对话工作台</h3>
              <p className="arch-card-desc">
                在一个安静、无干扰的 Chat 工作台中自由调用 Antigravity、Claude Code、Codex、Gemini、OpenCode
                与 Goose，统一模型选择、思考强度、工具折叠与 Diff 审查体验。
              </p>
              <div className="arch-engine-strip">
                {PREVIEW_ENGINES.map((engine) => (
                  <span key={engine.id} className="arch-engine-chip" title={engine.name}>
                    <EngineBrandIcon engine={engine.id} size={14} title={engine.name} />
                    <span>{engine.name}</span>
                  </span>
                ))}
              </div>
            </article>

            {/* Card 2 */}
            <article className="arch-card">
              <div className="arch-card-top">
                <span className="arch-index mono">02</span>
                <span className="arch-tag mono">Zero-Privilege Mesh</span>
              </div>
              <h3 className="arch-card-title">三层渐进 Personal Mesh</h3>
              <p className="arch-card-desc">
                纯用户态网络架构，无需 Tailscale 或系统 TUN/root 权限。开箱即支持 NAT 后双机 P2P
                直连，自动平滑升级至异步加密信箱与公网 Super-Node，跨地域稳定低延迟。
              </p>
              <div className="arch-meta-list mono">
                <span>Tier 0 · 零服务器直连</span>
                <span>Tier 1 · 异步加密信箱</span>
                <span>Tier 2 · 公网 Super-Node</span>
              </div>
            </article>

            {/* Card 3 */}
            <article className="arch-card">
              <div className="arch-card-top">
                <span className="arch-index mono">03</span>
                <span className="arch-tag mono">Cross-OS &amp; 7×24 BOT</span>
              </div>
              <h3 className="arch-card-title">跨系统原生远程调试 &amp; 7×24 共享 BOT</h3>
              <p className="arch-card-desc">
                在 Windows 工作站里直接观察并操控远程 Mac 的 Xcode / iOS Simulator 视口与端口预览；合上笔记本后，常驻
                Linux 节点上的共享 BOT 继续值守，iPhone 随时接收脱敏审批。
              </p>
              <div className="arch-meta-list mono">
                <span>macOS</span>
                <span>Windows</span>
                <span>Linux</span>
                <span>iPhone</span>
              </div>
            </article>

            {/* Card 4 */}
            <article className="arch-card">
              <div className="arch-card-top">
                <span className="arch-index mono">04</span>
                <span className="arch-tag mono">Zero-Knowledge Account</span>
              </div>
              <h3 className="arch-card-title">本地优先 · 零知识账号联动</h3>
              <p className="arch-card-desc">
                不登录也可离线完整使用全部本地功能；随时使用 Google OAuth 一键登录，自动发现名下多端设备，并以本地口令端到端加密备份
                Mesh 根密钥恢复保险库，服务器全程不可见明文。
              </p>
              <div className="arch-meta-list mono">
                <span>Google OAuth 2.0 + PKCE</span>
                <span>XChaCha20-Poly1305</span>
                <span>Self-Hostable</span>
              </div>
            </article>
          </div>
        </div>
      </section>

      {/* ==================== Personal Mesh Three-Tier Strip ==================== */}
      <section id="mesh" className="section-block section-tinted">
        <div className="container">
          <div className="section-header">
            <div className="section-eyebrow mono">PERSONAL MESH</div>
            <h2 className="section-title">三层渐进式个人网格，按需升级</h2>
            <p className="section-desc">
              轻量会话事件全网同步，重型代码仓库按需留在执行节点。从零服务器双机直连起步，随你的设备规模自然演进。
            </p>
          </div>

          <div className="tier-grid">
            <div className="tier-card">
              <div className="tier-badge mono">TIER 0</div>
              <h3>零服务器直连</h3>
              <p>
                两台位于 NAT 后的 Mac / PC 之间直接通过 QUIC / ICE 穿透加密通信，零配置、零云端依赖，本地局域网毫秒级响应。
              </p>
              <ul className="tier-specs mono">
                <li>纯用户态，无 root / TUN 冲突</li>
                <li>端到端设备身份双向认证</li>
              </ul>
            </div>

            <div className="tier-card">
              <div className="tier-badge mono">TIER 1</div>
              <h3>异步加密信箱</h3>
              <p>
                当其中一台设备休眠或离线时，加密会话增量自动写入异步信箱，另一端上线后瞬时追平上下文，切换设备不丢进度。
              </p>
              <ul className="tier-specs mono">
                <li>仅同步会话事件，不强搬代码仓库</li>
                <li>支持 Git / 文件夹 / 私人中继</li>
              </ul>
            </div>

            <div className="tier-card">
              <div className="tier-badge accent mono">TIER 2</div>
              <h3>公网 Super-Node</h3>
              <p>
                在任意轻量 Linux VPS 上运行单二进制 <code className="mono">keel-server</code>，解锁盲中继、7×24
                共享 BOT 与自托管 Google OAuth 账号门户。
              </p>
              <ul className="tier-specs mono">
                <li>零知识架构，绝不接触 MeshRootKey</li>
                <li>单机可吊销，瞬间轮换数据密钥</li>
              </ul>
            </div>
          </div>
        </div>
      </section>

      {/* ==================== Download & Self-Host Section ==================== */}
      <section
        id="download"
        className={`section-block ${highlightDownload ? 'section-download-focused' : ''}`}
      >
        <div className="container">
          <div className="section-header">
            <div className="section-eyebrow mono">DOWNLOAD &amp; SELF-HOST</div>
            <h2 className="section-title">下载 Keel 客户端，或部署你的私人节点</h2>
            <p className="section-desc">
              全平台原生安装包均发布于官方 Release 仓库；你也可以用一行命令在自己的 Linux 服务器上托管
              Super-Node 与账号门户。
            </p>
          </div>

          <div className="download-grid">
            <a
              href={RELEASES_URL}
              target="_blank"
              rel="noopener noreferrer"
              className="download-card"
            >
              <div className="download-card-head">
                <span className="platform-icon" aria-hidden="true">
                  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.65" strokeLinecap="round" strokeLinejoin="round">
                    <rect x="3" y="4" width="18" height="12" rx="2" />
                    <path d="M2 20h20" />
                  </svg>
                </span>
                <span className="platform-arch mono">Apple Silicon / Intel</span>
              </div>
              <h3 className="download-card-title">macOS</h3>
              <p className="download-card-desc">
                原生 Tauri v2 + Swift 辅助能力，支持 macOS 13+（arm64 &amp; x64 `.dmg` 安装包）。
              </p>
              <div className="download-card-cta">
                <span>前往 Releases 下载</span>
                <span aria-hidden="true">↗</span>
              </div>
            </a>

            <a
              href={RELEASES_URL}
              target="_blank"
              rel="noopener noreferrer"
              className="download-card"
            >
              <div className="download-card-head">
                <span className="platform-icon" aria-hidden="true">
                  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.65" strokeLinecap="round" strokeLinejoin="round">
                    <rect x="3" y="3" width="8" height="8" rx="1" />
                    <rect x="13" y="3" width="8" height="8" rx="1" />
                    <rect x="3" y="13" width="8" height="8" rx="1" />
                    <rect x="13" y="13" width="8" height="8" rx="1" />
                  </svg>
                </span>
                <span className="platform-arch mono">Windows 10 / 11 x64</span>
              </div>
              <h3 className="download-card-title">Windows</h3>
              <p className="download-card-desc">
                支持 WSL2 与本地原生工作区，内置远程 Mac 调试画布与跨 NAT 端口转发（`.msi` / `.exe`）。
              </p>
              <div className="download-card-cta">
                <span>前往 Releases 下载</span>
                <span aria-hidden="true">↗</span>
              </div>
            </a>

            <a
              href={RELEASES_URL}
              target="_blank"
              rel="noopener noreferrer"
              className="download-card"
            >
              <div className="download-card-head">
                <span className="platform-icon" aria-hidden="true">
                  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.65" strokeLinecap="round" strokeLinejoin="round">
                    <polyline points="4 17 10 11 4 5" />
                    <line x1="12" y1="19" x2="20" y2="19" />
                  </svg>
                </span>
                <span className="platform-arch mono">x86_64 / ARM64</span>
              </div>
              <h3 className="download-card-title">Linux</h3>
              <p className="download-card-desc">
                提供桌面端 AppImage / `.deb` / `.rpm` 以及纯无头服务器二进制 `keel-server`。
              </p>
              <div className="download-card-cta">
                <span>前往 Releases 下载</span>
                <span aria-hidden="true">↗</span>
              </div>
            </a>

            <a
              href={RELEASES_URL}
              target="_blank"
              rel="noopener noreferrer"
              className="download-card"
            >
              <div className="download-card-head">
                <span className="platform-icon" aria-hidden="true">
                  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.65" strokeLinecap="round" strokeLinejoin="round">
                    <rect x="6" y="2" width="12" height="20" rx="2.5" />
                    <line x1="12" y1="18" x2="12.01" y2="18" />
                  </svg>
                </span>
                <span className="platform-arch mono">iOS 17+ SwiftUI</span>
              </div>
              <h3 className="download-card-title">iPhone Companion</h3>
              <p className="download-card-desc">
                原生 SwiftUI 伴侣应用，专注移动异步审批、实时进度追踪与远程指令纠偏。
              </p>
              <div className="download-card-cta">
                <span>前往 Releases 获取</span>
                <span aria-hidden="true">↗</span>
              </div>
            </a>
          </div>

          {/* Self-Host Terminal Snippet */}
          <div className="selfhost-card">
            <div className="selfhost-head">
              <div>
                <div className="selfhost-title">自托管 Linux Super-Node &amp; 账号门户</div>
                <div className="selfhost-sub">{DEPLOY_SNIPPETS[deployTab].title}</div>
              </div>
              <div className="selfhost-tabs" role="tablist">
                {(Object.keys(DEPLOY_SNIPPETS) as DeployTab[]).map((tab) => (
                  <button
                    key={tab}
                    type="button"
                    role="tab"
                    aria-selected={deployTab === tab}
                    className={`selfhost-tab ${deployTab === tab ? 'active' : ''}`}
                    onClick={() => setDeployTab(tab)}
                  >
                    {DEPLOY_SNIPPETS[tab].label}
                  </button>
                ))}
              </div>
            </div>

            <div className="code-box">
              <pre className="mono">
                <code>{DEPLOY_SNIPPETS[deployTab].command}</code>
              </pre>
              <button
                type="button"
                className="copy-btn"
                onClick={() => void handleCopy(deployTab, DEPLOY_SNIPPETS[deployTab].command)}
              >
                {copiedKey === deployTab ? (
                  <>
                    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                      <polyline points="20 6 9 17 4 12" />
                    </svg>
                    <span>已复制</span>
                  </>
                ) : (
                  <>
                    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                      <rect x="9" y="9" width="13" height="13" rx="2" />
                      <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
                    </svg>
                    <span>复制命令</span>
                  </>
                )}
              </button>
            </div>

            <p className="selfhost-hint">{DEPLOY_SNIPPETS[deployTab].hint}</p>
          </div>
        </div>
      </section>

      {/* ==================== Minimalist Footer ==================== */}
      <footer className="site-footer">
        <div className="container footer-inner">
          <div className="footer-left">
            <KeelLogo size={18} />
            <span className="footer-copy">
              Keel · Local-First Personal Mesh ADE
            </span>
          </div>

          <div className="footer-links">
            <a
              href="/#features"
              onClick={(e) => {
                e.preventDefault();
                onNavigate('/', 'features');
              }}
            >
              架构特性
            </a>
            <a
              href="/#mesh"
              onClick={(e) => {
                e.preventDefault();
                onNavigate('/', 'mesh');
              }}
            >
              Personal Mesh
            </a>
            <a
              href={RELEASES_URL}
              target="_blank"
              rel="noopener noreferrer"
            >
              版本发布 ↗
            </a>
            <a
              href={user ? '/account' : '/login'}
              onClick={(e) => {
                e.preventDefault();
                onNavigate(user ? '/account' : '/login');
              }}
            >
              {user ? '账号中心' : '账号登录'}
            </a>
          </div>
        </div>
      </footer>
    </main>
  );
}
