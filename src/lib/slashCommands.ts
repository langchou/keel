/**
 * Pure slash-command catalog, TUI filter, path-word guard, argument-completion helpers,
 * and pre-draft-materialization command resolver for Keel Composer (`/` menu).
 *
 * Strictly zero DOM/React dependencies so Node unit tests (`scripts/test-slash-commands.mjs`)
 * can exercise every branch directly.
 */
import type { AcpConfigOption, RuleOrSkillEntry } from '../types/ipc';

export type SlashMenuGroup = 'session' | 'collab' | 'engine_skill';
export type SlashArgMode = 'none' | 'optional' | 'required';

export interface AcpAvailableCommand {
  name: string;
  description?: string;
  input?: { hint?: string } | null;
  inputHint?: string | null;
}

export interface ComposerSlashItem {
  id: string;
  /** Canonical command name without leading `/` (e.g. `btw`, `plan`, `skill:review`) */
  name: string;
  /** Searchable aliases without leading `/` (e.g. `['side']` for `btw`) */
  aliases?: readonly string[];
  description: string;
  inputHint?: string;
  source: 'builtin' | 'acp' | 'skill';
  group: SlashMenuGroup;
  argMode: SlashArgMode;
  /** Only shown for ACP engine commands (`ACP`) and skills (`项目技能` / `Bot 技能` / `个人技能`). Built-ins intentionally omit redundant badges. */
  badge?: string;
  /** Optional replacement override (defaults to `/${name}`) */
  insertText?: string;
  /** Hide in empty `/` menu; surfaces immediately once user types a matching prefix */
  hiddenWhenEmpty?: boolean;
  /** Only include when current thread is bound to a Git workspace */
  requiresGitRepo?: boolean;
  /** Optional skill scope metadata */
  skillScope?: 'workspace' | 'bot' | 'global';
}

export const SLASH_MENU_GROUP_TITLES: Record<SlashMenuGroup, string> = {
  session: '会话与模式',
  collab: '协作与审查',
  engine_skill: '引擎命令与技能',
};

/**
 * Pure terminal / TUI-only commands reported by underlying CLI ACP adapters that
 * must NEVER appear in Keel's desktop slash menu.
 */
export const HIDDEN_TUI_ACP_COMMANDS: ReadonlySet<string> = new Set([
  'exit',
  'quit',
  'login',
  'logout',
  'vim',
  'theme',
  'terminal-setup',
  'ide',
  'setup',
  'restart',
]);

/**
 * Commands owned and intercepted by Keel host so engine-reported duplicates never
 * cause client/session state desynchronization or double entries.
 */
export const HOST_OWNED_SLASH_COMMANDS: ReadonlySet<string> = new Set([
  'clear',
  'fork',
  'rewind',
  'btw',
  'side',
  'compact',
  'plan',
  'model',
  'models',
  'new',
  'retry',
  'review',
  'handoff',
  'swarm',
  'group',
]);

/**
 * Lean, high-signal Keel client slash catalog (M1 overhaul):
 * - Dropped `/checkpoint` and fake-arg `/commit`
 * - Folded `/delegate` out of default menu (still hand-typable via `resolveKeelSlashCommand`)
 * - Added `/btw` (alias `/side`), `/clear`, `/plan`, `/model`, `/fork`, `/rewind`, `/new`, `/retry`, `/group`
 */
export const KEEL_BUILTIN_SLASH_COMMANDS: ReadonlyArray<ComposerSlashItem> = [
  // Group 1: 会话与模式
  {
    id: 'builtin:btw',
    name: 'btw',
    aliases: ['side'],
    description: '旁路追问当前智能体（右栏边聊，不打断运行中主轮次）',
    inputHint: '<追问内容>',
    source: 'builtin',
    group: 'session',
    argMode: 'required',
  },
  {
    id: 'builtin:plan',
    name: 'plan',
    description: '切换只读规划模式，或直接以规划模式发起任务',
    inputHint: '[目标或 on/off]',
    source: 'builtin',
    group: 'session',
    argMode: 'optional',
  },
  {
    id: 'builtin:compact',
    name: 'compact',
    description: '压缩对话历史并保留关键事实（忙时预约本轮结束后执行）',
    inputHint: '[保留重点]',
    source: 'builtin',
    group: 'session',
    argMode: 'optional',
  },
  {
    id: 'builtin:clear',
    name: 'clear',
    description: '清空上下文并重置会话，保留历史消息与未发附件',
    source: 'builtin',
    group: 'session',
    argMode: 'none',
  },
  {
    id: 'builtin:model',
    name: 'model',
    aliases: ['models'],
    description: '打开模型选择器，或直接输入名称与思考档位秒切',
    inputHint: '[模型或思考档位]',
    source: 'builtin',
    group: 'session',
    argMode: 'optional',
  },
  {
    id: 'builtin:fork',
    name: 'fork',
    description: '从当前最新轮次分叉创建独立新会话',
    source: 'builtin',
    group: 'session',
    argMode: 'none',
  },
  {
    id: 'builtin:rewind',
    name: 'rewind',
    description: '打开当前会话的轮次检查点回退选择器',
    source: 'builtin',
    group: 'session',
    argMode: 'none',
    hiddenWhenEmpty: true,
    requiresGitRepo: true,
  },
  {
    id: 'builtin:new',
    name: 'new',
    description: '在当前工作区即刻新建空白对话',
    source: 'builtin',
    group: 'session',
    argMode: 'none',
    hiddenWhenEmpty: true,
  },
  {
    id: 'builtin:retry',
    name: 'retry',
    description: '重试上一轮失败或中断的回复',
    source: 'builtin',
    group: 'session',
    argMode: 'none',
    hiddenWhenEmpty: true,
  },

  // Group 2: 协作与审查
  {
    id: 'builtin:review',
    name: 'review',
    description: '对当前未提交 Git 变更或指定范围发起 AI 代码审查',
    inputHint: '[路径或分支]',
    source: 'builtin',
    group: 'collab',
    argMode: 'optional',
    requiresGitRepo: true,
  },
  {
    id: 'builtin:handoff',
    name: 'handoff',
    description: '整理上下文并交接至新会话、独立工作树或专职 Bot',
    inputHint: '[@bot 或交接重点]',
    source: 'builtin',
    group: 'collab',
    argMode: 'optional',
  },
  {
    id: 'builtin:swarm',
    name: 'swarm',
    description: '启动多智能体并行读写施工（与只读讨论 /group 区分）',
    inputHint: '<协同目标>',
    source: 'builtin',
    group: 'collab',
    argMode: 'required',
  },
  {
    id: 'builtin:group',
    name: 'group',
    description: '发起多 AI 临时只读讨论群',
    inputHint: '[讨论议题]',
    source: 'builtin',
    group: 'collab',
    argMode: 'optional',
  },
];

export function normalizeSlashCommandName(raw: string): string {
  return raw.trim().replace(/^\/+/, '');
}

/**
 * Returns true when a `/` token looks like a filesystem path (e.g. `/src/App.tsx`,
 * `/Users/example/code`) so typing Unix paths never triggers the slash command popover.
 */
export function isPathWord(rawToken: string): boolean {
  const token = rawToken.trim();
  if (!token.startsWith('/')) return false;
  // Any second `/` inside the word (e.g. `/src/a.ts`, `/Users/...`, `//comment`) is a path
  return token.indexOf('/', 1) !== -1;
}

export interface LocalSkillCandidate {
  name: string;
  description?: string | null;
  scope: 'workspace' | 'bot' | 'global';
}

export function ruleEntriesToSkillCandidates(
  entries: readonly RuleOrSkillEntry[] | undefined,
  botSkillNames?: readonly string[],
): LocalSkillCandidate[] {
  const seen = new Set<string>();
  const out: LocalSkillCandidate[] = [];

  for (const entry of entries ?? []) {
    if (entry.kind !== 'skill' || !entry.exists) continue;
    const clean = entry.name.trim();
    if (!clean) continue;
    const key = clean.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push({
      name: clean,
      description: entry.description ?? `来自 ${entry.sourceLabel} 的本地技能`,
      scope: entry.scope === 'workspace' ? 'workspace' : 'global',
    });
  }

  for (const rawSkill of botSkillNames ?? []) {
    const clean = rawSkill.trim();
    if (!clean) continue;
    const key = clean.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push({
      name: clean,
      description: '当前 Bot 专属技能',
      scope: 'bot',
    });
  }

  return out;
}

function skillScopeBadge(scope: LocalSkillCandidate['scope']): string {
  if (scope === 'workspace') return '项目技能';
  if (scope === 'bot') return 'Bot 技能';
  return '个人技能';
}

export interface BuildSlashCatalogOptions {
  includeBuiltins?: boolean;
  hasGitRepo?: boolean;
  swarmInstalled?: boolean;
  localSkills?: readonly LocalSkillCandidate[];
  extraCommands?: readonly ComposerSlashItem[];
}

/**
 * Builds the ordered 3-group `/` command catalog:
 * 1) `会话与模式` -> 2) `协作与审查` -> 3) `引擎命令与技能` (filtered ACP + pre-scanned `/skill:<name>`).
 */
export function buildSlashCatalog(
  acpCommands?: readonly AcpAvailableCommand[],
  opts?: BuildSlashCatalogOptions,
): ComposerSlashItem[] {
  const includeBuiltins = opts?.includeBuiltins !== false;
  const hasGitRepo = opts?.hasGitRepo !== false;
  const swarmInstalled = opts?.swarmInstalled !== false;

  const sessionGroup: ComposerSlashItem[] = [];
  const collabGroup: ComposerSlashItem[] = [];
  const engineSkillGroup: ComposerSlashItem[] = [];
  const seenNames = new Set<string>();

  if (includeBuiltins) {
    for (const cmd of KEEL_BUILTIN_SLASH_COMMANDS) {
      if (cmd.requiresGitRepo && !hasGitRepo) continue;
      if (cmd.name === 'swarm' && !swarmInstalled) continue;
      seenNames.add(cmd.name.toLowerCase());
      for (const alias of cmd.aliases ?? []) {
        seenNames.add(alias.toLowerCase());
      }
      if (cmd.group === 'session') {
        sessionGroup.push(cmd);
      } else {
        collabGroup.push(cmd);
      }
    }
  }

  // Dynamic ACP engine commands (filtered against TUI blacklist & host-owned commands)
  for (const raw of acpCommands ?? []) {
    const name = normalizeSlashCommandName(raw.name);
    if (!name) continue;
    const lower = name.toLowerCase();
    if (HIDDEN_TUI_ACP_COMMANDS.has(lower)) continue;
    if (HOST_OWNED_SLASH_COMMANDS.has(lower)) continue;
    if (seenNames.has(lower)) continue;
    seenNames.add(lower);

    const hint = raw.inputHint ?? raw.input?.hint ?? undefined;
    const requiresArg = Boolean(hint && /<[^>]+>/.test(hint));
    engineSkillGroup.push({
      id: `acp:${name}`,
      name,
      description: raw.description?.trim() || `由当前 ACP 引擎提供的 /${name} 命令`,
      inputHint: hint || undefined,
      source: 'acp',
      group: 'engine_skill',
      argMode: requiresArg ? 'required' : hint ? 'optional' : 'optional',
      badge: 'ACP',
    });
  }

  // Pre-scanned local / workspace / Bot skills exposed as `/skill:<name>`
  for (const skill of opts?.localSkills ?? []) {
    const clean = skill.name.trim().replace(/^\/+/, '');
    if (!clean) continue;
    const cmdName = `skill:${clean}`;
    const lower = cmdName.toLowerCase();
    if (seenNames.has(lower)) continue;
    seenNames.add(lower);
    engineSkillGroup.push({
      id: `skill:${skill.scope}:${clean}`,
      name: cmdName,
      aliases: [clean],
      description: skill.description?.trim() || `调用本地技能 ${clean}`,
      inputHint: '[参数或目标]',
      source: 'skill',
      group: 'engine_skill',
      argMode: 'required',
      badge: skillScopeBadge(skill.scope),
      skillScope: skill.scope,
    });
  }

  for (const extra of opts?.extraCommands ?? []) {
    const name = normalizeSlashCommandName(extra.name);
    if (!name) continue;
    const lower = name.toLowerCase();
    if (seenNames.has(lower)) continue;
    seenNames.add(lower);
    engineSkillGroup.push({ ...extra, name });
  }

  return [...sessionGroup, ...collabGroup, ...engineSkillGroup];
}

/**
 * Determine whether selecting a slash item via `Enter` vs `Tab` should execute immediately
 * or complete inline `/<cmd> ` for argument entry.
 */
export function resolveSlashSelectionBehavior(
  item: ComposerSlashItem,
  key: 'Enter' | 'Tab' | 'Click',
): 'execute_now' | 'complete_for_args' {
  if (item.argMode === 'none') {
    return key === 'Tab' ? 'complete_for_args' : 'execute_now';
  }
  if (item.argMode === 'optional') {
    return key === 'Tab' ? 'complete_for_args' : 'execute_now';
  }
  // `argMode === 'required'` (e.g. `/btw <q>`, `/swarm <goal>`, `/skill:<name>`)
  return 'complete_for_args';
}

/* ============================================================================
   Pre-Draft-Materialization Slash Command Resolver
   ============================================================================ */

export type ResolvedSlashAction =
  | {
      kind: 'btw';
      question: string;
      requiresMaterializedThread: false;
      preserveAttachments: true;
    }
  | {
      kind: 'clear';
      requiresMaterializedThread: false;
      preserveAttachments: true;
    }
  | {
      kind: 'plan';
      modeToggle: 'toggle' | 'on' | 'off';
      goal: string | null;
      requiresMaterializedThread: boolean;
      preserveAttachments: boolean;
    }
  | {
      kind: 'compact';
      focus: string | null;
      requiresMaterializedThread: false;
      preserveAttachments: true;
    }
  | {
      kind: 'model';
      query: string;
      requiresMaterializedThread: false;
      preserveAttachments: true;
    }
  | {
      kind: 'fork';
      requiresMaterializedThread: false;
      preserveAttachments: true;
    }
  | {
      kind: 'rewind';
      requiresMaterializedThread: false;
      preserveAttachments: true;
    }
  | {
      kind: 'new';
      requiresMaterializedThread: false;
      preserveAttachments: true;
    }
  | {
      kind: 'retry';
      requiresMaterializedThread: false;
      preserveAttachments: true;
    }
  | {
      kind: 'review';
      target: string | null;
      requiresMaterializedThread: true;
      preserveAttachments: false;
    }
  | {
      kind: 'handoff';
      goal: string | null;
      requiresMaterializedThread: false;
      preserveAttachments: true;
    }
  | {
      kind: 'delegate';
      goal: string | null;
      requiresMaterializedThread: false;
      preserveAttachments: true;
    }
  | {
      kind: 'swarm';
      goal: string | null;
      requiresMaterializedThread: boolean;
      preserveAttachments: boolean;
    }
  | {
      kind: 'group';
      topic: string | null;
      requiresMaterializedThread: false;
      preserveAttachments: true;
    }
  | {
      kind: 'skill';
      skillName: string;
      args: string;
      requiresMaterializedThread: true;
      preserveAttachments: false;
    };

/**
 * Parses a submitted Composer draft BEFORE ephemeral draft materialization so local
 * client slash commands never create garbage `"/xxx"` threads in SQLite and preserve
 * unsent attachments cleanly.
 */
export function resolveKeelSlashCommand(rawInput: string): ResolvedSlashAction | null {
  const trimmed = rawInput.trim();
  if (!trimmed.startsWith('/')) return null;

  const spaceIdx = trimmed.search(/\s/);
  const headToken = spaceIdx >= 0 ? trimmed.slice(0, spaceIdx) : trimmed;
  if (isPathWord(headToken)) return null;

  const cmdRaw = headToken.slice(1);
  if (!cmdRaw) return null;
  const cmd = cmdRaw.toLowerCase();
  const rest = spaceIdx >= 0 ? trimmed.slice(spaceIdx).trim() : '';

  if (cmd === 'btw' || cmd === 'side') {
    return {
      kind: 'btw',
      question: rest,
      requiresMaterializedThread: false,
      preserveAttachments: true,
    };
  }

  if (cmd === 'clear') {
    return {
      kind: 'clear',
      requiresMaterializedThread: false,
      preserveAttachments: true,
    };
  }

  if (cmd === 'plan') {
    const restLower = rest.toLowerCase();
    if (!rest) {
      return {
        kind: 'plan',
        modeToggle: 'toggle',
        goal: null,
        requiresMaterializedThread: false,
        preserveAttachments: true,
      };
    }
    if (restLower === 'on' || restLower === 'enter') {
      return {
        kind: 'plan',
        modeToggle: 'on',
        goal: null,
        requiresMaterializedThread: false,
        preserveAttachments: true,
      };
    }
    if (restLower === 'off' || restLower === 'exit' || restLower === 'default') {
      return {
        kind: 'plan',
        modeToggle: 'off',
        goal: null,
        requiresMaterializedThread: false,
        preserveAttachments: true,
      };
    }
    return {
      kind: 'plan',
      modeToggle: 'on',
      goal: rest,
      requiresMaterializedThread: true,
      preserveAttachments: false,
    };
  }

  if (cmd === 'compact') {
    return {
      kind: 'compact',
      focus: rest || null,
      requiresMaterializedThread: false,
      preserveAttachments: true,
    };
  }

  if (cmd === 'model' || cmd === 'models') {
    return {
      kind: 'model',
      query: rest,
      requiresMaterializedThread: false,
      preserveAttachments: true,
    };
  }

  if (cmd === 'fork') {
    return {
      kind: 'fork',
      requiresMaterializedThread: false,
      preserveAttachments: true,
    };
  }

  if (cmd === 'rewind') {
    return {
      kind: 'rewind',
      requiresMaterializedThread: false,
      preserveAttachments: true,
    };
  }

  if (cmd === 'new') {
    return {
      kind: 'new',
      requiresMaterializedThread: false,
      preserveAttachments: true,
    };
  }

  if (cmd === 'retry') {
    return {
      kind: 'retry',
      requiresMaterializedThread: false,
      preserveAttachments: true,
    };
  }

  if (cmd === 'review') {
    return {
      kind: 'review',
      target: rest || null,
      requiresMaterializedThread: true,
      preserveAttachments: false,
    };
  }

  if (cmd === 'handoff') {
    return {
      kind: 'handoff',
      goal: rest || null,
      requiresMaterializedThread: false,
      preserveAttachments: true,
    };
  }

  // Backward-compatible hand-typed `/delegate <goal>` (removed from default `/` menu)
  if (cmd === 'delegate') {
    return {
      kind: 'delegate',
      goal: rest || null,
      requiresMaterializedThread: false,
      preserveAttachments: true,
    };
  }

  if (cmd === 'swarm') {
    return {
      kind: 'swarm',
      goal: rest || null,
      requiresMaterializedThread: Boolean(rest),
      preserveAttachments: !rest,
    };
  }

  if (cmd === 'group') {
    return {
      kind: 'group',
      topic: rest || null,
      requiresMaterializedThread: false,
      preserveAttachments: true,
    };
  }

  if (cmd.startsWith('skill:')) {
    const skillName = cmdRaw.slice('skill:'.length).trim();
    if (!skillName) return null;
    return {
      kind: 'skill',
      skillName,
      args: rest,
      requiresMaterializedThread: true,
      preserveAttachments: false,
    };
  }

  return null;
}

/* ============================================================================
   `/model [query] [effort]` Direct Matching Helper
   ============================================================================ */

const EFFORT_KEYWORDS = new Set([
  'low',
  'medium',
  'med',
  'high',
  'xhigh',
  'extra',
  'max',
  'minimal',
  'none',
]);

export interface ModelQueryMatchResult {
  modelConfigId?: string;
  modelValue?: string;
  modelName?: string;
  effortConfigId?: string;
  effortValue?: string;
  effortName?: string;
  /** When non-null, open ModelEffortPicker pre-filled with this search filter */
  openPickerWithSearch: string | null;
}

function isModelConfigOption(opt: AcpConfigOption): boolean {
  const cat = opt.category.toLowerCase();
  const id = opt.id.toLowerCase();
  return cat === 'model' || id === 'model' || id === '__legacy_model__';
}

function isEffortConfigOption(opt: AcpConfigOption): boolean {
  const cat = opt.category.toLowerCase();
  const id = opt.id.toLowerCase();
  return (
    cat === 'effort' ||
    cat === 'thought_level' ||
    cat === 'reasoning_effort' ||
    id === 'thought_level' ||
    id === 'reasoning_effort' ||
    id === 'effort'
  );
}

/**
 * Matches `/model [query]` against current engine `configOptions`.
 * Supports direct effort-only switches (`/model high`), direct unique model switches
 * (`/model opus`), combined switches (`/model sonnet high`), or fallback picker prefill.
 */
export function matchModelAndEffortFromQuery(
  rawQuery: string,
  configOptions: readonly AcpConfigOption[],
): ModelQueryMatchResult {
  const trimmed = rawQuery.trim();
  if (!trimmed) {
    return { openPickerWithSearch: '' };
  }

  const modelOpt = configOptions.find((o) => isModelConfigOption(o) && o.options.length > 0);
  const effortOpt = configOptions.find((o) => isEffortConfigOption(o) && o.options.length > 0);

  const tokens = trimmed.split(/\s+/).filter(Boolean);
  let effortToken: string | null = null;
  let modelTokens = tokens;

  if (tokens.length >= 1) {
    const lastLower = tokens[tokens.length - 1].toLowerCase();
    if (EFFORT_KEYWORDS.has(lastLower)) {
      effortToken = lastLower;
      modelTokens = tokens.slice(0, -1);
    }
  }

  let matchedEffort: { id: string; value: string; name: string } | null = null;
  if (effortToken && effortOpt) {
    const alias = effortToken === 'med' ? 'medium' : effortToken;
    const hit =
      effortOpt.options.find(
        (c) =>
          c.value.toLowerCase() === alias ||
          c.name.toLowerCase() === alias ||
          c.value.toLowerCase().includes(alias),
      ) ?? null;
    if (hit) {
      matchedEffort = { id: effortOpt.id, value: hit.value, name: hit.name || hit.value };
    }
  }

  const modelQuery = modelTokens.join(' ').trim();
  if (!modelQuery) {
    if (matchedEffort) {
      return {
        effortConfigId: matchedEffort.id,
        effortValue: matchedEffort.value,
        effortName: matchedEffort.name,
        openPickerWithSearch: null,
      };
    }
    return { openPickerWithSearch: trimmed };
  }

  if (!modelOpt) {
    return { openPickerWithSearch: modelQuery };
  }

  const needle = modelQuery.toLowerCase();
  const exact = modelOpt.options.filter(
    (c) => c.value.toLowerCase() === needle || c.name.toLowerCase() === needle,
  );
  if (exact.length === 1) {
    return {
      modelConfigId: modelOpt.id,
      modelValue: exact[0].value,
      modelName: exact[0].name || exact[0].value,
      ...(matchedEffort
        ? {
            effortConfigId: matchedEffort.id,
            effortValue: matchedEffort.value,
            effortName: matchedEffort.name,
          }
        : {}),
      openPickerWithSearch: null,
    };
  }

  const matches = modelOpt.options.filter(
    (c) =>
      c.name.toLowerCase().includes(needle) ||
      c.value.toLowerCase().includes(needle) ||
      (c.description?.toLowerCase().includes(needle) ?? false),
  );
  if (matches.length === 1) {
    return {
      modelConfigId: modelOpt.id,
      modelValue: matches[0].value,
      modelName: matches[0].name || matches[0].value,
      ...(matchedEffort
        ? {
            effortConfigId: matchedEffort.id,
            effortValue: matchedEffort.value,
            effortName: matchedEffort.name,
          }
        : {}),
      openPickerWithSearch: null,
    };
  }

  return { openPickerWithSearch: modelQuery };
}

/**
 * Check if the user is typing a secondary inline argument after `/model ` or `/handoff `.
 */
export interface SlashArgTriggerMatch {
  command: 'model' | 'handoff';
  argStart: number;
  argEnd: number;
  query: string;
}

export function detectSlashArgTrigger(
  draft: string,
  caretPos: number = draft.length,
): SlashArgTriggerMatch | null {
  const safeCaret = Math.max(0, Math.min(draft.length, caretPos));
  const before = draft.slice(0, safeCaret);
  if (before.includes('\n')) return null;

  const match = /^\s*\/(model|models|handoff)\s+(.*)$/i.exec(before);
  if (!match) return null;
  const cmd = match[1].toLowerCase() === 'handoff' ? 'handoff' : 'model';
  const query = match[2];
  return {
    command: cmd,
    argStart: safeCaret - query.length,
    argEnd: safeCaret,
    query,
  };
}
