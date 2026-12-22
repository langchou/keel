use crate::acp::config::{AcpConfigChoice, AcpConfigOption};
use crate::types::EngineId;

/// Visual & organizational grouping matching the frontend (`主力推荐` vs `更多编码引擎`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineTier {
    Primary,
    More,
}

/// How Keel probes and launches a local AI coding engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeStrategy {
    /// Engine CLI natively speaks ACP JSON-RPC over stdio (e.g. `agy acp --stdio`, `opencode acp`).
    NativeAcp,
    /// Engine uses a dedicated ACP adapter binary (e.g. `claude-code-acp`, `codex-acp`),
    /// while falling back to detecting the underlying CLI so the UI can report `adapter_needed`.
    AcpAdapterOrCli,
}

/// Baseline model + effort metadata exposed by the central catalog.
/// Live ACP `configOptions` returned at handshake always take precedence when available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultModelSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub default_effort: Option<&'static str>,
    pub supported_efforts: &'static [&'static str],
}

/// Central catalog entry for each of the 18 Orca-parity AI coding engines.
#[derive(Debug, Clone, Copy)]
pub struct EngineCatalogEntry {
    pub id: EngineId,
    /// Canonical Orca CLI slug accepted by `EngineId::from_str_lossy`.
    pub cli_slug: &'static str,
    pub name: &'static str,
    pub vendor: &'static str,
    pub tier: EngineTier,
    pub probe_strategy: ProbeStrategy,
    /// Ordered ACP-capable executable candidates (`primary_binaries[0]` is the canonical display name).
    pub primary_binaries: &'static [&'static str],
    pub primary_args: &'static [&'static str],
    /// Underlying non-ACP CLI binaries probed to detect installation when no ACP adapter is present.
    pub fallback_binaries: &'static [&'static str],
    pub fallback_args: &'static [&'static str],
    pub extra_primary_paths: &'static [&'static str],
    pub extra_fallback_paths: &'static [&'static str],
    pub install_hint: &'static str,
    pub description: &'static str,
    /// CLI effort/thinking flag convention (e.g. `--thinking` for Pi, `--effort` for Codex/Claude/DSH).
    pub effort_flag: Option<&'static str>,
    pub default_models: &'static [DefaultModelSpec],
}

impl EngineCatalogEntry {
    pub fn primary_binary(&self) -> &'static str {
        self.primary_binaries
            .first()
            .copied()
            .unwrap_or(self.cli_slug)
    }

    pub fn is_primary_binary(&self, basename: &str) -> bool {
        self.primary_binaries
            .iter()
            .any(|cand| cand.eq_ignore_ascii_case(basename))
    }

    pub fn is_fallback_binary(&self, basename: &str) -> bool {
        self.fallback_binaries
            .iter()
            .any(|cand| cand.eq_ignore_ascii_case(basename))
    }
}

const EFFORT_THREE_TIER: &[&str] = &["low", "medium", "high"];
const EFFORT_FOUR_TIER: &[&str] = &["low", "medium", "high", "xhigh"];
const EFFORT_PI_THINKING: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const EFFORT_NONE: &[&str] = &[];

/// Full 18-engine Orca-parity catalog in canonical display order (`主力推荐` first, `更多编码引擎` second).
pub const ENGINE_CATALOG: &[EngineCatalogEntry] = &[
    // --- 主力推荐 (6 Primary Engines) ---
    EngineCatalogEntry {
        id: EngineId::Agy,
        cli_slug: "antigravity",
        name: "Antigravity",
        vendor: "antigravity",
        tier: EngineTier::Primary,
        probe_strategy: ProbeStrategy::NativeAcp,
        primary_binaries: &["agy"],
        primary_args: &["acp", "--stdio"],
        fallback_binaries: &[],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/agy",
            "/opt/homebrew/bin/agy",
            "/usr/local/bin/agy",
        ],
        extra_fallback_paths: &[],
        install_hint: "安装 Antigravity CLI 并执行 agy login（或 agy acp --login）",
        description: "Google Antigravity 编程智能体",
        effort_flag: Some("--effort"),
        default_models: &[
            DefaultModelSpec {
                id: "gemini-4-neon",
                label: "Gemini 4 Neon",
                default_effort: Some("high"),
                supported_efforts: EFFORT_FOUR_TIER,
            },
            DefaultModelSpec {
                id: "gemini-4-carbon",
                label: "Gemini 4 Carbon",
                default_effort: Some("medium"),
                supported_efforts: EFFORT_THREE_TIER,
            },
            DefaultModelSpec {
                id: "gemini-4-hydrogen",
                label: "Gemini 4 Hydrogen",
                default_effort: Some("high"),
                supported_efforts: EFFORT_FOUR_TIER,
            },
            DefaultModelSpec {
                id: "claude-opus-5-5",
                label: "Claude Opus 5.5",
                default_effort: Some("medium"),
                supported_efforts: EFFORT_THREE_TIER,
            },
            DefaultModelSpec {
                id: "claude-sonnet-5-5",
                label: "Claude Sonnet 5.5",
                default_effort: Some("medium"),
                supported_efforts: EFFORT_THREE_TIER,
            },
        ],
    },
    EngineCatalogEntry {
        id: EngineId::Claude,
        cli_slug: "claude",
        name: "Claude Code",
        vendor: "claudecode",
        tier: EngineTier::Primary,
        probe_strategy: ProbeStrategy::AcpAdapterOrCli,
        primary_binaries: &["claude-code-acp"],
        primary_args: &[],
        fallback_binaries: &["claude"],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/claude-code-acp",
            "~/.cargo/bin/claude-code-acp",
            "~/.npm-global/bin/claude-code-acp",
            "/opt/homebrew/bin/claude-code-acp",
            "/usr/local/bin/claude-code-acp",
        ],
        extra_fallback_paths: &[
            "~/.local/bin/claude",
            "~/.npm-global/bin/claude",
            "/opt/homebrew/bin/claude",
            "/usr/local/bin/claude",
        ],
        install_hint: "npm i -g @zed-industries/claude-code-acp",
        description: "Anthropic Claude Code 编程智能体",
        effort_flag: Some("--effort"),
        default_models: &[
            DefaultModelSpec {
                id: "claude-sonnet-4-5",
                label: "Claude Sonnet 4.5",
                default_effort: Some("medium"),
                supported_efforts: EFFORT_THREE_TIER,
            },
            DefaultModelSpec {
                id: "claude-opus-4-5",
                label: "Claude Opus 4.5",
                default_effort: Some("high"),
                supported_efforts: EFFORT_THREE_TIER,
            },
        ],
    },
    EngineCatalogEntry {
        id: EngineId::Cdx,
        cli_slug: "codex",
        name: "Codex",
        vendor: "codex",
        tier: EngineTier::Primary,
        probe_strategy: ProbeStrategy::AcpAdapterOrCli,
        primary_binaries: &["codex-acp"],
        primary_args: &[],
        fallback_binaries: &["codex"],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/codex-acp",
            "~/.cargo/bin/codex-acp",
            "~/.npm-global/bin/codex-acp",
            "/opt/homebrew/bin/codex-acp",
            "/usr/local/bin/codex-acp",
        ],
        extra_fallback_paths: &[
            "~/.local/bin/codex",
            "~/.npm-global/bin/codex",
            "/opt/homebrew/bin/codex",
            "/usr/local/bin/codex",
        ],
        install_hint: "npm i -g @zed-industries/codex-acp",
        description: "OpenAI Codex 编程智能体",
        effort_flag: Some("--effort"),
        default_models: &[
            DefaultModelSpec {
                id: "gpt-5.2-codex",
                label: "GPT-5.2 Codex",
                default_effort: Some("medium"),
                supported_efforts: EFFORT_FOUR_TIER,
            },
            DefaultModelSpec {
                id: "gpt-5.1-codex-mini",
                label: "GPT-5.1 Codex Mini",
                default_effort: Some("low"),
                supported_efforts: EFFORT_THREE_TIER,
            },
        ],
    },
    EngineCatalogEntry {
        id: EngineId::Opencode,
        cli_slug: "opencode",
        name: "OpenCode",
        vendor: "opencode",
        tier: EngineTier::Primary,
        probe_strategy: ProbeStrategy::NativeAcp,
        primary_binaries: &["opencode"],
        primary_args: &["acp"],
        fallback_binaries: &[],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.opencode/bin/opencode",
            "~/.local/bin/opencode",
            "/opt/homebrew/bin/opencode",
            "/usr/local/bin/opencode",
        ],
        extra_fallback_paths: &[],
        install_hint: "brew install opencode 或 curl -fsSL https://opencode.ai/install | bash",
        description: "OpenCode 开源编程智能体",
        effort_flag: Some("--effort"),
        default_models: &[DefaultModelSpec {
            id: "opencode/big-pickle",
            label: "opencode/big-pickle",
            default_effort: None,
            supported_efforts: EFFORT_NONE,
        }],
    },
    EngineCatalogEntry {
        id: EngineId::Gemini,
        cli_slug: "gemini",
        name: "Gemini CLI",
        vendor: "gemini",
        tier: EngineTier::Primary,
        probe_strategy: ProbeStrategy::NativeAcp,
        primary_binaries: &["gemini"],
        primary_args: &["--experimental-acp"],
        fallback_binaries: &[],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/gemini",
            "~/.npm-global/bin/gemini",
            "/opt/homebrew/bin/gemini",
            "/usr/local/bin/gemini",
        ],
        extra_fallback_paths: &[],
        install_hint: "npm i -g @google/gemini-cli",
        description: "Google Gemini CLI 原生 ACP 服务 (gemini --experimental-acp)",
        effort_flag: None,
        default_models: &[
            DefaultModelSpec {
                id: "gemini-2.5-pro",
                label: "Gemini 2.5 Pro",
                default_effort: Some("medium"),
                supported_efforts: EFFORT_THREE_TIER,
            },
            DefaultModelSpec {
                id: "gemini-2.5-flash",
                label: "Gemini 2.5 Flash",
                default_effort: Some("low"),
                supported_efforts: EFFORT_THREE_TIER,
            },
        ],
    },
    EngineCatalogEntry {
        id: EngineId::Goose,
        cli_slug: "goose",
        name: "Goose",
        vendor: "goose",
        tier: EngineTier::Primary,
        probe_strategy: ProbeStrategy::NativeAcp,
        primary_binaries: &["goose"],
        primary_args: &["acp"],
        fallback_binaries: &[],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/goose",
            "/opt/homebrew/bin/goose",
            "/usr/local/bin/goose",
        ],
        extra_fallback_paths: &[],
        install_hint: "brew install block-goose-cli",
        description: "Block Goose 原生 ACP stdio 服务 (goose acp)",
        effort_flag: None,
        default_models: &[DefaultModelSpec {
            id: "default",
            label: "Goose Default",
            default_effort: None,
            supported_efforts: EFFORT_NONE,
        }],
    },
    // --- 更多编码引擎 (12 Additional Orca-Parity Engines) ---
    EngineCatalogEntry {
        id: EngineId::Pi,
        cli_slug: "pi",
        name: "Pi",
        vendor: "pi",
        tier: EngineTier::More,
        probe_strategy: ProbeStrategy::AcpAdapterOrCli,
        primary_binaries: &["pi-acp"],
        primary_args: &[],
        fallback_binaries: &["pi"],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/pi-acp",
            "~/.npm-global/bin/pi-acp",
            "~/.cargo/bin/pi-acp",
            "/opt/homebrew/bin/pi-acp",
            "/usr/local/bin/pi-acp",
        ],
        extra_fallback_paths: &[
            "~/.local/bin/pi",
            "~/.npm-global/bin/pi",
            "~/.bun/bin/pi",
            "/opt/homebrew/bin/pi",
            "/usr/local/bin/pi",
        ],
        install_hint: "npm i -g @mariozechner/pi-coding-agent",
        description: "Pi Coding Agent（支持 --thinking 思考强度映射）",
        effort_flag: Some("--thinking"),
        default_models: &[DefaultModelSpec {
            id: "anthropic/claude-sonnet-4-5",
            label: "Claude Sonnet 4.5 (Pi)",
            default_effort: Some("medium"),
            supported_efforts: EFFORT_PI_THINKING,
        }],
    },
    EngineCatalogEntry {
        id: EngineId::Cursor,
        cli_slug: "cursor",
        name: "Cursor CLI",
        vendor: "cursor",
        tier: EngineTier::More,
        probe_strategy: ProbeStrategy::NativeAcp,
        primary_binaries: &["cursor-agent", "agent"],
        primary_args: &["acp"],
        fallback_binaries: &[],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/cursor-agent",
            "~/.local/bin/agent",
            "/opt/homebrew/bin/cursor-agent",
            "/usr/local/bin/cursor-agent",
        ],
        extra_fallback_paths: &[],
        install_hint: "curl https://cursor.com/install -fsS | bash",
        description: "Cursor CLI 原生 ACP 服务 (cursor-agent acp)",
        effort_flag: Some("--effort"),
        default_models: &[DefaultModelSpec {
            id: "auto",
            label: "Auto",
            default_effort: Some("medium"),
            supported_efforts: EFFORT_THREE_TIER,
        }],
    },
    EngineCatalogEntry {
        id: EngineId::Copilot,
        cli_slug: "copilot",
        name: "GitHub Copilot",
        vendor: "githubcopilot",
        tier: EngineTier::More,
        probe_strategy: ProbeStrategy::NativeAcp,
        primary_binaries: &["copilot"],
        primary_args: &["--acp"],
        fallback_binaries: &[],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/copilot",
            "~/.npm-global/bin/copilot",
            "/opt/homebrew/bin/copilot",
            "/usr/local/bin/copilot",
        ],
        extra_fallback_paths: &[],
        install_hint: "npm i -g @github/copilot",
        description: "GitHub Copilot CLI 原生 ACP 服务 (copilot --acp)",
        effort_flag: None,
        default_models: &[
            DefaultModelSpec {
                id: "claude-sonnet-4.5",
                label: "Claude Sonnet 4.5",
                default_effort: None,
                supported_efforts: EFFORT_NONE,
            },
            DefaultModelSpec {
                id: "gpt-5",
                label: "GPT-5",
                default_effort: Some("medium"),
                supported_efforts: EFFORT_THREE_TIER,
            },
        ],
    },
    EngineCatalogEntry {
        id: EngineId::Amp,
        cli_slug: "amp",
        name: "Amp",
        vendor: "amp",
        tier: EngineTier::More,
        probe_strategy: ProbeStrategy::AcpAdapterOrCli,
        primary_binaries: &["amp-acp"],
        primary_args: &[],
        fallback_binaries: &["amp"],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/amp-acp",
            "~/.npm-global/bin/amp-acp",
            "/opt/homebrew/bin/amp-acp",
            "/usr/local/bin/amp-acp",
        ],
        extra_fallback_paths: &[
            "~/.local/bin/amp",
            "~/.amp/bin/amp",
            "~/.npm-global/bin/amp",
            "/opt/homebrew/bin/amp",
            "/usr/local/bin/amp",
        ],
        install_hint: "curl -fsSL https://ampcode.com/install.sh | bash",
        description: "Sourcegraph Amp 编程智能体 (amp-acp / amp)",
        effort_flag: None,
        default_models: &[DefaultModelSpec {
            id: "amp-default",
            label: "Amp Smart",
            default_effort: Some("medium"),
            supported_efforts: EFFORT_THREE_TIER,
        }],
    },
    EngineCatalogEntry {
        id: EngineId::Devin,
        cli_slug: "devin",
        name: "Devin CLI",
        vendor: "devin",
        tier: EngineTier::More,
        probe_strategy: ProbeStrategy::NativeAcp,
        primary_binaries: &["devin"],
        primary_args: &["acp"],
        fallback_binaries: &[],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/devin",
            "/opt/homebrew/bin/devin",
            "/usr/local/bin/devin",
        ],
        extra_fallback_paths: &[],
        install_hint: "curl -fsSL https://cli.devin.ai/install.sh | sh",
        description: "Cognition Devin CLI 原生 ACP 服务 (devin acp)",
        effort_flag: Some("--effort"),
        default_models: &[DefaultModelSpec {
            id: "devin-default",
            label: "Devin Default",
            default_effort: Some("medium"),
            supported_efforts: EFFORT_THREE_TIER,
        }],
    },
    EngineCatalogEntry {
        id: EngineId::Cline,
        cli_slug: "cline",
        name: "Cline CLI",
        vendor: "cline",
        tier: EngineTier::More,
        probe_strategy: ProbeStrategy::NativeAcp,
        primary_binaries: &["cline"],
        primary_args: &["--acp"],
        fallback_binaries: &[],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/cline",
            "~/.npm-global/bin/cline",
            "/opt/homebrew/bin/cline",
            "/usr/local/bin/cline",
        ],
        extra_fallback_paths: &[],
        install_hint: "npm i -g cline",
        description: "Cline CLI 原生 ACP 服务 (cline --acp)",
        effort_flag: None,
        default_models: &[DefaultModelSpec {
            id: "cline-default",
            label: "Cline Default",
            default_effort: None,
            supported_efforts: EFFORT_NONE,
        }],
    },
    EngineCatalogEntry {
        id: EngineId::Kimi,
        cli_slug: "kimi",
        name: "Kimi CLI",
        vendor: "kimi",
        tier: EngineTier::More,
        probe_strategy: ProbeStrategy::NativeAcp,
        primary_binaries: &["kimi"],
        primary_args: &["acp"],
        fallback_binaries: &[],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/kimi",
            "/opt/homebrew/bin/kimi",
            "/usr/local/bin/kimi",
        ],
        extra_fallback_paths: &[],
        install_hint: "uv tool install kimi-cli",
        description: "Moonshot Kimi CLI 原生 ACP 服务 (kimi acp)",
        effort_flag: None,
        default_models: &[DefaultModelSpec {
            id: "kimi-k2",
            label: "Kimi K2",
            default_effort: Some("medium"),
            supported_efforts: EFFORT_THREE_TIER,
        }],
    },
    EngineCatalogEntry {
        id: EngineId::Qwen,
        cli_slug: "qwen",
        name: "Qwen Code",
        vendor: "qwen",
        tier: EngineTier::More,
        probe_strategy: ProbeStrategy::NativeAcp,
        primary_binaries: &["qwen"],
        primary_args: &["--acp"],
        fallback_binaries: &[],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/qwen",
            "~/.npm-global/bin/qwen",
            "/opt/homebrew/bin/qwen",
            "/usr/local/bin/qwen",
        ],
        extra_fallback_paths: &[],
        install_hint: "npm i -g @qwen-code/qwen-code",
        description: "Alibaba Qwen Code 原生 ACP 服务 (qwen --acp)",
        effort_flag: None,
        default_models: &[DefaultModelSpec {
            id: "qwen3-coder-plus",
            label: "Qwen3 Coder Plus",
            default_effort: Some("medium"),
            supported_efforts: EFFORT_THREE_TIER,
        }],
    },
    EngineCatalogEntry {
        id: EngineId::Dsh,
        cli_slug: "dsh",
        name: "DeepSeek Harness",
        vendor: "deepseek",
        tier: EngineTier::More,
        probe_strategy: ProbeStrategy::NativeAcp,
        primary_binaries: &["dsh"],
        primary_args: &["acp"],
        fallback_binaries: &[],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/dsh",
            "~/.cargo/bin/dsh",
            "/opt/homebrew/bin/dsh",
            "/usr/local/bin/dsh",
        ],
        extra_fallback_paths: &[],
        install_hint: "安装 DeepSeek Harness CLI (dsh)",
        description: "DeepSeek Harness 原生 ACP 服务 (dsh acp)",
        effort_flag: Some("--effort"),
        default_models: &[
            DefaultModelSpec {
                id: "deepseek-reasoner",
                label: "DeepSeek Reasoner",
                default_effort: Some("high"),
                supported_efforts: EFFORT_THREE_TIER,
            },
            DefaultModelSpec {
                id: "deepseek-chat",
                label: "DeepSeek Chat",
                default_effort: None,
                supported_efforts: EFFORT_NONE,
            },
        ],
    },
    EngineCatalogEntry {
        id: EngineId::Kiro,
        cli_slug: "kiro",
        name: "Kiro CLI",
        vendor: "kiro",
        tier: EngineTier::More,
        probe_strategy: ProbeStrategy::NativeAcp,
        primary_binaries: &["kiro-cli", "kiro"],
        primary_args: &["acp"],
        fallback_binaries: &[],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/kiro-cli",
            "~/.local/bin/kiro",
            "/opt/homebrew/bin/kiro-cli",
            "/usr/local/bin/kiro-cli",
        ],
        extra_fallback_paths: &[],
        install_hint: "curl -fsSL https://cli.kiro.dev/install | bash",
        description: "AWS Kiro CLI 原生 ACP 服务 (kiro-cli acp)",
        effort_flag: None,
        default_models: &[DefaultModelSpec {
            id: "auto",
            label: "Kiro Auto",
            default_effort: None,
            supported_efforts: EFFORT_NONE,
        }],
    },
    EngineCatalogEntry {
        id: EngineId::Vibe,
        cli_slug: "vibe",
        name: "Mistral Vibe",
        vendor: "mistral",
        tier: EngineTier::More,
        probe_strategy: ProbeStrategy::AcpAdapterOrCli,
        primary_binaries: &["vibe-acp"],
        primary_args: &[],
        fallback_binaries: &["vibe"],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/vibe-acp",
            "/opt/homebrew/bin/vibe-acp",
            "/usr/local/bin/vibe-acp",
        ],
        extra_fallback_paths: &[
            "~/.local/bin/vibe",
            "/opt/homebrew/bin/vibe",
            "/usr/local/bin/vibe",
        ],
        install_hint: "uv tool install mistral-vibe",
        description: "Mistral Vibe ACP 服务 (vibe-acp / vibe)",
        effort_flag: None,
        default_models: &[DefaultModelSpec {
            id: "devstral-2",
            label: "Devstral 2",
            default_effort: Some("medium"),
            supported_efforts: EFFORT_THREE_TIER,
        }],
    },
    EngineCatalogEntry {
        id: EngineId::Aider,
        cli_slug: "aider",
        name: "Aider",
        vendor: "aider",
        tier: EngineTier::More,
        probe_strategy: ProbeStrategy::AcpAdapterOrCli,
        primary_binaries: &["aider-acp"],
        primary_args: &[],
        fallback_binaries: &["aider"],
        fallback_args: &[],
        extra_primary_paths: &[
            "~/.local/bin/aider-acp",
            "~/.npm-global/bin/aider-acp",
            "/opt/homebrew/bin/aider-acp",
            "/usr/local/bin/aider-acp",
        ],
        extra_fallback_paths: &[
            "~/.local/bin/aider",
            "/opt/homebrew/bin/aider",
            "/usr/local/bin/aider",
        ],
        install_hint: "uv tool install aider-chat",
        description: "Aider AI 结对编程助手 (aider-acp / aider)",
        effort_flag: None,
        default_models: &[DefaultModelSpec {
            id: "sonnet",
            label: "Claude Sonnet",
            default_effort: None,
            supported_efforts: EFFORT_NONE,
        }],
    },
];

/// Exhaustive compile-time lookup of the catalog entry for any `EngineId`.
pub fn catalog_entry(engine: EngineId) -> &'static EngineCatalogEntry {
    let idx = match engine {
        EngineId::Agy => 0,
        EngineId::Claude => 1,
        EngineId::Cdx => 2,
        EngineId::Opencode => 3,
        EngineId::Gemini => 4,
        EngineId::Goose => 5,
        EngineId::Pi => 6,
        EngineId::Cursor => 7,
        EngineId::Copilot => 8,
        EngineId::Amp => 9,
        EngineId::Devin => 10,
        EngineId::Cline => 11,
        EngineId::Kimi => 12,
        EngineId::Qwen => 13,
        EngineId::Dsh => 14,
        EngineId::Kiro => 15,
        EngineId::Vibe => 16,
        EngineId::Aider => 17,
    };
    &ENGINE_CATALOG[idx]
}

/// Return all 18 Orca-parity engine catalog entries in canonical order.
pub fn all_entries() -> &'static [EngineCatalogEntry] {
    ENGINE_CATALOG
}

/// Synthesize baseline `AcpConfigOption` choices (model + effort) from catalog defaults
/// for engines before a live ACP handshake snapshot is cached.
pub fn default_config_options(engine: EngineId) -> Vec<AcpConfigOption> {
    let entry = catalog_entry(engine);
    let Some(first) = entry.default_models.first() else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(2);
    out.push(AcpConfigOption {
        id: "model".to_string(),
        name: "Model".to_string(),
        category: "model".to_string(),
        current_value: first.id.to_string(),
        options: entry
            .default_models
            .iter()
            .map(|m| AcpConfigChoice {
                value: m.id.to_string(),
                name: m.label.to_string(),
                description: None,
            })
            .collect(),
    });

    if !first.supported_efforts.is_empty() {
        let effort_id = if entry.effort_flag == Some("--thinking") {
            "thinking_level"
        } else {
            "effort"
        };
        let current = first
            .default_effort
            .unwrap_or(first.supported_efforts[0])
            .to_string();
        out.push(AcpConfigOption {
            id: effort_id.to_string(),
            name: if effort_id == "thinking_level" {
                "Thinking".to_string()
            } else {
                "Effort".to_string()
            },
            category: "effort".to_string(),
            current_value: current,
            options: first
                .supported_efforts
                .iter()
                .map(|lvl| AcpConfigChoice {
                    value: (*lvl).to_string(),
                    name: capitalize_effort(lvl),
                    description: None,
                })
                .collect(),
        });
    }

    out
}

fn capitalize_effort(raw: &str) -> String {
    match raw {
        "xhigh" => "Extra High".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        }
    }
}
