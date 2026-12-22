import React from 'react';
import { Cpu } from 'kubai-icons-react/line';
import ampColorLogo from '@lobehub/icons-static-svg/icons/amp-color.svg';
import antigravityColorLogo from '@lobehub/icons-static-svg/icons/antigravity-color.svg';
import chatglmColorLogo from '@lobehub/icons-static-svg/icons/chatglm-color.svg';
import claudeColorLogo from '@lobehub/icons-static-svg/icons/claude-color.svg';
import claudeCodeColorLogo from '@lobehub/icons-static-svg/icons/claudecode-color.svg';
import clineMonoLogo from '@lobehub/icons-static-svg/icons/cline.svg';
import cohereColorLogo from '@lobehub/icons-static-svg/icons/cohere-color.svg';
import cursorMonoLogo from '@lobehub/icons-static-svg/icons/cursor.svg';
import deepseekColorLogo from '@lobehub/icons-static-svg/icons/deepseek-color.svg';
import devinColorLogo from '@lobehub/icons-static-svg/icons/devin-color.svg';
import doubaoColorLogo from '@lobehub/icons-static-svg/icons/doubao-color.svg';
import figmaColorLogo from '@lobehub/icons-static-svg/icons/figma-color.svg';
import geminiColorLogo from '@lobehub/icons-static-svg/icons/gemini-color.svg';
import geminiCliColorLogo from '@lobehub/icons-static-svg/icons/geminicli-color.svg';
import githubMonoLogo from '@lobehub/icons-static-svg/icons/github.svg';
import githubCopilotMonoLogo from '@lobehub/icons-static-svg/icons/githubcopilot.svg';
import googleColorLogo from '@lobehub/icons-static-svg/icons/google-color.svg';
import gooseMonoLogo from '@lobehub/icons-static-svg/icons/goose.svg';
import grokMonoLogo from '@lobehub/icons-static-svg/icons/grok.svg';
import hunyuanColorLogo from '@lobehub/icons-static-svg/icons/hunyuan-color.svg';
import kimiColorLogo from '@lobehub/icons-static-svg/icons/kimi-color.svg';
import kiroColorLogo from '@lobehub/icons-static-svg/icons/kiro-color.svg';
import metaColorLogo from '@lobehub/icons-static-svg/icons/meta-color.svg';
import minimaxColorLogo from '@lobehub/icons-static-svg/icons/minimax-color.svg';
import mistralColorLogo from '@lobehub/icons-static-svg/icons/mistral-color.svg';
import nvidiaColorLogo from '@lobehub/icons-static-svg/icons/nvidia-color.svg';
import ollamaMonoLogo from '@lobehub/icons-static-svg/icons/ollama.svg';
import openaiMonoLogo from '@lobehub/icons-static-svg/icons/openai.svg';
import opencodeMonoLogo from '@lobehub/icons-static-svg/icons/opencode.svg';
import perplexityColorLogo from '@lobehub/icons-static-svg/icons/perplexity-color.svg';
import piMonoLogo from '@lobehub/icons-static-svg/icons/pi.svg';
import qwenColorLogo from '@lobehub/icons-static-svg/icons/qwen-color.svg';
import stepfunColorLogo from '@lobehub/icons-static-svg/icons/stepfun-color.svg';
import yiColorLogo from '@lobehub/icons-static-svg/icons/yi-color.svg';
import {
  ENGINE_GROUPS,
  ENGINE_META,
  ENGINE_ORDER,
  MORE_ENGINE_ORDER,
  PRIMARY_ENGINE_ORDER,
} from '../data/engines';
import type { EngineGroupId, EngineGroupSpec, EngineMeta } from '../data/engines';
import type { EngineId, KeelExtension, ProjectRun, VendorLogoId } from '../types/ipc';

export { ENGINE_GROUPS, ENGINE_META, ENGINE_ORDER, MORE_ENGINE_ORDER, PRIMARY_ENGINE_ORDER };
export type { EngineGroupId, EngineGroupSpec, EngineMeta };

const COLOR_VENDOR_SRCS: Partial<Record<VendorLogoId, string>> = {
  antigravity: antigravityColorLogo,
  claudecode: claudeCodeColorLogo,
  gemini: geminiCliColorLogo,
  amp: ampColorLogo,
  devin: devinColorLogo,
  kimi: kimiColorLogo,
  qwen: qwenColorLogo,
  deepseek: deepseekColorLogo,
  kiro: kiroColorLogo,
  mistral: mistralColorLogo,
  figma: figmaColorLogo,
  google: googleColorLogo,
};

const MONO_VENDOR_SRCS: Partial<Record<VendorLogoId, string>> = {
  codex: openaiMonoLogo,
  opencode: opencodeMonoLogo,
  goose: gooseMonoLogo,
  pi: piMonoLogo,
  cursor: cursorMonoLogo,
  githubcopilot: githubCopilotMonoLogo,
  cline: clineMonoLogo,
  github: githubMonoLogo,
};

/** Clean minimal monochrome fallback mark for Aider (not bundled in @lobehub/icons-static-svg). */
function AiderMonoMark({
  size,
  color,
  title,
}: {
  size: number;
  color: string;
  title?: string;
}) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      role="img"
      aria-label="aider"
      style={{ display: 'block', flexShrink: 0, color }}
    >
      {title && <title>{title}</title>}
      <path
        d="M12 3.2L4.2 20.4H7.55L9.25 16.4H14.75L16.45 20.4H19.8L12 3.2ZM10.4 13.6L12 9.75L13.6 13.6H10.4Z"
        fill="currentColor"
      />
      <rect x="9.6" y="18.2" width="4.8" height="2.2" rx="1.1" fill="currentColor" fillOpacity="0.82" />
    </svg>
  );
}

export function VendorLogo({
  vendor,
  size = 16,
  color,
  title,
}: {
  vendor: VendorLogoId;
  size?: number;
  color?: string;
  title?: string;
}) {
  const colorSrc = COLOR_VENDOR_SRCS[vendor];
  if (colorSrc) {
    return (
      <img
        src={colorSrc}
        alt={vendor}
        title={title}
        width={size}
        height={size}
        draggable={false}
        style={{
          width: size,
          height: size,
          display: 'block',
          objectFit: 'contain',
          flexShrink: 0,
        }}
      />
    );
  }

  if (vendor === 'aider') {
    return <AiderMonoMark size={size} color={color ?? 'var(--ink-primary)'} title={title} />;
  }

  const maskUrl = MONO_VENDOR_SRCS[vendor] ?? githubMonoLogo;
  return (
    <span
      className="vendor-mono"
      role="img"
      aria-label={vendor}
      title={title}
      style={{
        width: size,
        height: size,
        backgroundColor: color ?? 'var(--ink-primary)',
        WebkitMaskImage: `url("${maskUrl}")`,
        maskImage: `url("${maskUrl}")`,
      }}
    />
  );
}

export function EngineLogo({ engine, size = 16 }: { engine: EngineId; size?: number }) {
  const meta = ENGINE_META[engine] ?? ENGINE_META.AGY;
  return <VendorLogo vendor={meta.vendor} size={size} color="var(--ink-primary)" title={meta.name} />;
}

export type ModelBrandId =
  | 'gemini'
  | 'claude'
  | 'openai'
  | 'deepseek'
  | 'qwen'
  | 'kimi'
  | 'zhipu'
  | 'grok'
  | 'minimax'
  | 'mistral'
  | 'meta'
  | 'doubao'
  | 'cohere'
  | 'perplexity'
  | 'stepfun'
  | 'yi'
  | 'hunyuan'
  | 'nvidia'
  | 'ollama'
  | 'antigravity';

const MODEL_COLOR_SRCS: Partial<Record<ModelBrandId, string>> = {
  gemini: geminiColorLogo,
  claude: claudeColorLogo,
  deepseek: deepseekColorLogo,
  qwen: qwenColorLogo,
  kimi: kimiColorLogo,
  zhipu: chatglmColorLogo,
  minimax: minimaxColorLogo,
  mistral: mistralColorLogo,
  meta: metaColorLogo,
  doubao: doubaoColorLogo,
  cohere: cohereColorLogo,
  perplexity: perplexityColorLogo,
  stepfun: stepfunColorLogo,
  yi: yiColorLogo,
  hunyuan: hunyuanColorLogo,
  nvidia: nvidiaColorLogo,
  antigravity: antigravityColorLogo,
};

const MODEL_MONO_SRCS: Partial<Record<ModelBrandId, string>> = {
  openai: openaiMonoLogo,
  grok: grokMonoLogo,
  ollama: ollamaMonoLogo,
};

/**
 * Resolve a model family brand logo from its ACP model id + display name,
 * falling back to the engine's canonical family when single-vendor.
 */
export function resolveModelBrand(
  modelId?: string | null,
  modelName?: string | null,
  engine?: EngineId,
): ModelBrandId | null {
  const haystack = `${modelId ?? ''} ${modelName ?? ''}`.toLowerCase();

  if (/\b(gemini|gemma|imagen|veo)\b|google\//.test(haystack)) return 'gemini';
  if (/\b(claude|sonnet|opus|haiku)\b|anthropic\//.test(haystack)) return 'claude';
  if (
    /\b(gpt|chatgpt|codex)\b|openai\/|(^|[\s/_:-])(o1|o3|o4)([\s/_:.-]|$)/.test(haystack)
  ) {
    return 'openai';
  }
  if (/deepseek/.test(haystack)) return 'deepseek';
  if (/\b(qwen|qwq|tongyi)\b|dashscope/.test(haystack)) return 'qwen';
  if (/\b(kimi|moonshot)\b/.test(haystack)) return 'kimi';
  if (/\b(glm|chatglm|zhipu)\b|(^|[\s/_:-])(glm-[0-9]|zai\/)/.test(haystack)) return 'zhipu';
  if (/\bgrok\b|x-?ai\//.test(haystack)) return 'grok';
  if (/\b(minimax|abab)\b/.test(haystack)) return 'minimax';
  if (/\b(mistral|mixtral|codestral|devstral|pixtral|ministral|magistral)\b/.test(haystack)) {
    return 'mistral';
  }
  if (/\bllama\b|meta-llama|meta\//.test(haystack)) return 'meta';
  if (/\b(doubao|bytedance)\b|seed-/.test(haystack)) return 'doubao';
  if (/\b(cohere|command-r|command-a)\b/.test(haystack)) return 'cohere';
  if (/\b(perplexity|sonar)\b/.test(haystack)) return 'perplexity';
  if (/\bstepfun\b|(^|[\s/_:-])step-/.test(haystack)) return 'stepfun';
  if (/\b01-ai\b|(^|[\s/_:-])yi-/.test(haystack)) return 'yi';
  if (/hunyuan/.test(haystack)) return 'hunyuan';
  if (/\b(nemotron|nvidia)\b/.test(haystack)) return 'nvidia';
  if (/ollama\//.test(haystack)) return 'ollama';

  if (engine === 'GEMINI') return 'gemini';
  if (engine === 'CLAUDE') return 'claude';
  if (engine === 'CDX') return 'openai';
  if (engine === 'AGY') return 'antigravity';
  if (engine === 'KIMI') return 'kimi';
  if (engine === 'QWEN') return 'qwen';
  if (engine === 'DSH') return 'deepseek';
  if (engine === 'VIBE') return 'mistral';
  return null;
}

export function ModelLogo({
  modelId,
  modelName,
  engine,
  size = 14,
}: {
  modelId?: string | null;
  modelName?: string | null;
  engine?: EngineId;
  size?: number;
}) {
  const brand = resolveModelBrand(modelId, modelName, engine);
  if (brand) {
    const colorSrc = MODEL_COLOR_SRCS[brand];
    if (colorSrc) {
      return (
        <img
          src={colorSrc}
          alt=""
          aria-hidden="true"
          width={size}
          height={size}
          draggable={false}
          style={{
            width: size,
            height: size,
            display: 'block',
            objectFit: 'contain',
            flexShrink: 0,
          }}
        />
      );
    }
    const monoSrc = MODEL_MONO_SRCS[brand];
    if (monoSrc) {
      return (
        <span
          className="vendor-mono"
          aria-hidden="true"
          style={{
            width: size,
            height: size,
            backgroundColor: 'var(--ink-primary)',
            WebkitMaskImage: `url("${monoSrc}")`,
            maskImage: `url("${monoSrc}")`,
          }}
        />
      );
    }
  }
  if (engine) {
    return <EngineLogo engine={engine} size={size} />;
  }
  return <Cpu size={size} strokeWidth={1.6} trigger="none" />;
}

/**
 * Neutral plate avatar: official brand logo sits on a clean neutral plate, never a tinted tile.
 */
export function AgentAvatar({
  engine,
  size = 'md',
}: {
  engine: EngineId | 'USER';
  size?: 'xs' | 'sm' | 'md';
}) {
  const iconSz = size === 'xs' ? 12 : size === 'sm' ? 14 : 16;
  if (engine === 'USER') {
    return <span className={`avatar user ${size}`}>J</span>;
  }
  const meta = ENGINE_META[engine] ?? ENGINE_META.AGY;
  return (
    <span className={`avatar mark ${size}`} title={meta.name}>
      <EngineLogo engine={engine} size={iconSz} />
    </span>
  );
}

/**
 * Sculpted geometric K keel brand mark matching Keel's anodized obsidian macOS/iOS app icon.
 */
export function KeelBrandMark({ size = 20 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      aria-label="Keel"
      role="img"
      style={{ display: 'block', flexShrink: 0 }}
    >
      <rect x="0" y="0" width="24" height="24" rx="6" fill="var(--ink-primary)" />
      {/* Sculpted vertical keel spine */}
      <path d="M6.6 5.4H9.5V18.6H6.6V5.4Z" fill="var(--on-ink)" />
      {/* Upper swept blade */}
      <path d="M17.6 5.4H14.1L9.5 11.45L11.35 13.15L17.6 5.4Z" fill="var(--on-ink)" />
      {/* Lower beveled strut */}
      <path
        d="M11.65 11.85L17.8 18.6H14.25L9.9 13.55L11.65 11.85Z"
        fill="var(--on-ink)"
        fillOpacity="0.86"
      />
    </svg>
  );
}

/**
 * Restrained session & project title (State Stated Once — DESIGN.md):
 * - running: calm high-contrast primary ink (`st-run`), letting the single row-tail spinner carry motion
 * - unread / attention: crisp semibold (`st-unread`)
 */
export type SessionState = ProjectRun['projectState'];

export function SessionTitle({
  state,
  unread,
  className = '',
  children,
}: {
  state: SessionState | 'idle';
  unread?: boolean;
  className?: string;
  children: React.ReactNode;
}) {
  const fx = state === 'running' ? 'st-run' : state === 'ready' && unread ? 'st-done' : '';
  return (
    <span
      className={`${className} ${fx} ${unread ? 'st-unread' : ''}`.trim()}
      aria-label={state === 'running' ? `${String(children)}（进行中）` : undefined}
    >
      {children}
    </span>
  );
}

export function getExtensionVendorLogo(ext: Pick<KeelExtension, 'id' | 'vendorLogo'>): VendorLogoId | null {
  if (ext.vendorLogo) return ext.vendorLogo;
  const id = ext.id.toLowerCase();
  if (id.includes('claude')) return 'claudecode';
  if (id.includes('opencode')) return 'opencode';
  if (id.includes('goose')) return 'goose';
  if (id.includes('gemini')) return 'gemini';
  if (id.includes('cursor')) return 'cursor';
  if (id.includes('copilot')) return 'githubcopilot';
  if (id.includes('amp')) return 'amp';
  if (id.includes('devin')) return 'devin';
  if (id.includes('cline')) return 'cline';
  if (id.includes('kimi')) return 'kimi';
  if (id.includes('qwen')) return 'qwen';
  if (id.includes('deepseek') || id.includes('dsh')) return 'deepseek';
  if (id.includes('kiro')) return 'kiro';
  if (id.includes('mistral') || id.includes('vibe')) return 'mistral';
  if (id.includes('aider')) return 'aider';
  if (id === 'pi' || id.includes('pi-agent') || id.includes('pi-acp')) return 'pi';
  if (id.includes('figma')) return 'figma';
  if (id.includes('github')) return 'github';
  if (id.includes('antigravity') || id.includes('agy')) return 'antigravity';
  if (id.includes('codex')) return 'codex';
  return null;
}
