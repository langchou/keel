import { extractRoutedTargets, type RoutedMentionTarget } from './mentionRouting.ts';
import { extractConfigOptionValue, normalizeConfigValue } from './queueModelConfig.ts';
import type {
  AcpConfigOption,
  EngineId,
  GlobalAgent,
  ProjectRun,
  SharedBotRecord,
} from '../types/ipc';

export interface ThreadComposerSelection {
  engine: EngineId;
  model?: string | null;
  effort?: string | null;
  hasModelSelection?: boolean;
  hasEffortSelection?: boolean;
}

export interface PromptTurnRoutingResult {
  /** Bot owning the thread itself (home chat or bot-linked standalone thread). */
  threadBoundBot: SharedBotRecord | null;
  /** Effective Bot governing persona, remote routing, and lastSummary for this turn. */
  activeBot: SharedBotRecord | null;
  /** Effective GlobalAgent when explicitly targeting a different specialist agent. */
  detectedGlobal: GlobalAgent | null;
  /** True when the turn explicitly targets a different Bot or GlobalAgent via `@mention`. */
  isCrossTargetMention: boolean;
  mentionUsed: string | undefined;
  targetEngine: EngineId;
  customAgentId: string | null;
  agentHandle: string | null;
  modelOverride: string | null;
  effortOverride: string | null;
}

export interface BotChatHeaderDisplay {
  engine: EngineId;
  model: string | null;
}

export function normalizeBotHandleKey(raw?: string | null): string {
  if (typeof raw !== 'string') return '';
  return raw.trim().replace(/^@+/, '').toLowerCase();
}

export function isModelConfigOption(opt: Pick<AcpConfigOption, 'id' | 'category'>): boolean {
  const cat = (opt.category || '').trim().toLowerCase();
  const id = (opt.id || '').trim().toLowerCase();
  return cat === 'model' || cat === 'models' || id === 'model' || id === '__legacy_model__';
}

export function isEffortConfigOption(opt: Pick<AcpConfigOption, 'id' | 'category'>): boolean {
  const cat = (opt.category || '').trim().toLowerCase();
  const id = (opt.id || '').trim().toLowerCase();
  return (
    cat === 'effort' ||
    cat === 'thought_level' ||
    cat === 'thoughtlevel' ||
    cat === 'thinking_level' ||
    cat === 'thinkinglevel' ||
    cat === 'reasoning_effort' ||
    cat === 'reasoningeffort' ||
    cat === 'reasoning' ||
    id === 'effort' ||
    id === 'thought_level' ||
    id === 'thinking_level' ||
    id === 'reasoning_effort'
  );
}

export function classifyConfigOptionKind(
  configId: string,
  options?: ReadonlyArray<Pick<AcpConfigOption, 'id' | 'category'>>,
): 'model' | 'effort' | 'other' {
  const matched = options?.find((o) => o.id === configId);
  if (matched) {
    if (isModelConfigOption(matched)) return 'model';
    if (isEffortConfigOption(matched)) return 'effort';
    return 'other';
  }
  const probe = { id: configId, category: '' };
  if (isModelConfigOption(probe)) return 'model';
  if (isEffortConfigOption(probe)) return 'effort';
  return 'other';
}

/**
 * Resolves the Bot bound to a thread itself (either home chat via `bot.threadId`
 * or any thread whose `delegatedAgentHandle` matches a registered Bot).
 */
export function findThreadBoundBot(
  thread: Pick<ProjectRun, 'id' | 'delegatedAgentHandle' | 'threadSource'> | null | undefined,
  bots: readonly SharedBotRecord[],
  options?: { excludeSubagent?: boolean },
): SharedBotRecord | null {
  if (!thread || bots.length === 0) return null;
  const byHome = bots.find((b) => b.threadId === thread.id);
  if (byHome) return byHome;
  if (options?.excludeSubagent && thread.threadSource === 'subagent') {
    return null;
  }
  const handleKey = normalizeBotHandleKey(thread.delegatedAgentHandle);
  if (!handleKey) return null;
  return bots.find((b) => normalizeBotHandleKey(b.handle) === handleKey) ?? null;
}

/**
 * Resolves the Bot for standalone 1-on-1 Bot chat UI chrome (top header badge,
 * welcome card, placeholder). Excludes delegated `subagent` child threads.
 */
export function findStandaloneChatBot(
  thread: Pick<ProjectRun, 'id' | 'delegatedAgentHandle' | 'threadSource'> | null | undefined,
  bots: readonly SharedBotRecord[],
): SharedBotRecord | null {
  if (!thread || bots.length === 0) return null;
  const byHome = bots.find((b) => b.threadId === thread.id);
  if (byHome) return byHome;
  if (
    thread.delegatedAgentHandle &&
    (thread.threadSource === 'bot' ||
      thread.id.startsWith('bot-chat-') ||
      thread.id.startsWith('bot-thread-'))
  ) {
    const handleKey = normalizeBotHandleKey(thread.delegatedAgentHandle);
    if (!handleKey) return null;
    return bots.find((b) => normalizeBotHandleKey(b.handle) === handleKey) ?? null;
  }
  return null;
}

export function inferLastAssistantEngine(
  thread: Pick<ProjectRun, 'stream'> | null | undefined,
): EngineId | null {
  if (!thread?.stream?.length) return null;
  for (let i = thread.stream.length - 1; i >= 0; i -= 1) {
    const item = thread.stream[i];
    if (item.type === 'assistant' && item.engine) {
      return item.engine;
    }
  }
  return null;
}

/**
 * Computes the effective engine to initialize the Composer with when entering or
 * reopening a Bot standalone chat (or subagent/persisted thread).
 *
 * Priority:
 * 1. Explicit in-session user selection for this thread (`selection.engine`).
 * 2. Active conversation engine once the thread has history or a bound ACP session
 *    (`thread.acpEngine` -> last assistant message's engine).
 * 3. `boundBot.engine` (first entry into a fresh Bot chat).
 * 4. `thread.acpEngine` / `thread.delegatedEngine`.
 * 5. `fallbackEngine`.
 */
export function resolveBotChatInitialEngine(params: {
  thread?: Pick<
    ProjectRun,
    'id' | 'acpEngine' | 'acpSessionId' | 'stream' | 'threadSource' | 'delegatedEngine'
  > | null;
  boundBot?: Pick<SharedBotRecord, 'engine'> | null;
  selection?: ThreadComposerSelection | null;
  fallbackEngine: EngineId;
}): EngineId {
  const { thread, boundBot, selection, fallbackEngine } = params;
  if (selection?.engine) {
    return selection.engine;
  }
  const hasActiveHistory = Boolean(
    thread && ((thread.stream?.length ?? 0) > 0 || thread.acpSessionId),
  );
  if (hasActiveHistory) {
    if (thread?.acpEngine) return thread.acpEngine;
    const lastAssistant = inferLastAssistantEngine(thread);
    if (lastAssistant) return lastAssistant;
  }
  if (boundBot?.engine) {
    return boundBot.engine;
  }
  if (thread?.acpEngine) {
    return thread.acpEngine;
  }
  if (thread?.threadSource === 'subagent' && thread.delegatedEngine) {
    return thread.delegatedEngine;
  }
  return fallbackEngine;
}

export function updateSelectionForEngineSwitch(
  prev: ThreadComposerSelection | undefined,
  nextEngine: EngineId,
): ThreadComposerSelection {
  if (prev && prev.engine === nextEngine) {
    return prev;
  }
  // Switching to a different engine drops any previous engine's model/effort override
  // so e.g. AGY's model/effort never leaks onto PI.
  return { engine: nextEngine };
}

export function updateSelectionForConfigChange(params: {
  prev: ThreadComposerSelection | undefined;
  engine: EngineId;
  configId: string;
  value: string;
  options?: ReadonlyArray<AcpConfigOption>;
  effortByModel?: Record<string, AcpConfigOption | null>;
}): ThreadComposerSelection {
  const { prev, engine, configId, value, options, effortByModel } = params;
  const base: ThreadComposerSelection =
    prev && prev.engine === engine ? { ...prev } : { engine };
  const kind = classifyConfigOptionKind(configId, options);
  const cleanVal = normalizeConfigValue(value);

  if (kind === 'model') {
    const next: ThreadComposerSelection = {
      ...base,
      engine,
      model: cleanVal,
      hasModelSelection: true,
    };
    if (
      cleanVal &&
      effortByModel &&
      Object.prototype.hasOwnProperty.call(effortByModel, cleanVal)
    ) {
      const effOpt = effortByModel[cleanVal];
      next.effort =
        effOpt && effOpt.options.length > 0
          ? normalizeConfigValue(effOpt.currentValue)
          : null;
      next.hasEffortSelection = true;
    } else {
      // Clear stale effort override from the previous model until ACP reports/user selects one
      next.effort = null;
      next.hasEffortSelection = false;
    }
    return next;
  }

  if (kind === 'effort') {
    return {
      ...base,
      engine,
      effort: cleanVal,
      hasEffortSelection: true,
    };
  }

  return base;
}

/**
 * Filters `extractRoutedTargets` output in `sendPrompt`:
 * Inside a Bot's own standalone conversation, mentioning that Bot itself (`@self`) must NOT
 * be hijacked into a child-task delegation on `boundBot.engine` — it stays in the current
 * conversation using the user's active engine. Any OTHER `@Bot`, `@Agent`, or `@Worker`
 * targets remain delegatable as normal.
 */
export function filterDelegatableMentionTargets(
  targets: readonly RoutedMentionTarget[],
  standaloneChatBot: Pick<SharedBotRecord, 'id' | 'handle'> | null | undefined,
): RoutedMentionTarget[] {
  if (!standaloneChatBot || targets.length === 0) {
    return targets as RoutedMentionTarget[];
  }
  const selfKey = normalizeBotHandleKey(standaloneChatBot.handle);
  const filtered = targets.filter((t) => {
    if (t.kind === 'worker') return true;
    if (t.botId && t.botId === standaloneChatBot.id) return false;
    if (selfKey && t.key === selfKey) return false;
    return true;
  });
  return filtered.length === targets.length ? (targets as RoutedMentionTarget[]) : filtered;
}

function findExplicitMentionedTargets(params: {
  text: string;
  mention?: string | null;
  bots: readonly SharedBotRecord[];
  globalAgents: readonly GlobalAgent[];
  excludeBotId?: string | null;
  excludeHandleKey?: string | null;
}): { mentionedBot: SharedBotRecord | null; mentionedGlobal: GlobalAgent | null } {
  const { text, mention, bots, globalAgents, excludeBotId, excludeHandleKey } = params;
  const isSelfBot = (b: SharedBotRecord): boolean =>
    Boolean(
      (excludeBotId && b.id === excludeBotId) ||
        (excludeHandleKey && normalizeBotHandleKey(b.handle) === excludeHandleKey),
    );
  const isSelfHandle = (handle: string): boolean =>
    Boolean(excludeHandleKey && normalizeBotHandleKey(handle) === excludeHandleKey);

  const explicitMentionKey = normalizeBotHandleKey(mention);
  if (explicitMentionKey && !isSelfHandle(explicitMentionKey)) {
    const botByMention =
      bots.find((b) => normalizeBotHandleKey(b.handle) === explicitMentionKey) ?? null;
    const globalByMention =
      globalAgents.find((a) => normalizeBotHandleKey(a.handle) === explicitMentionKey) ?? null;
    if (botByMention || globalByMention) {
      return { mentionedBot: botByMention, mentionedGlobal: globalByMention };
    }
  }

  const routed = extractRoutedTargets(text, { bots, globalAgents });
  let mentionedBot: SharedBotRecord | null = null;
  let mentionedGlobal: GlobalAgent | null = null;
  for (const target of routed) {
    if (!mentionedBot && target.kind === 'bot') {
      const candidate =
        bots.find((b) => b.id === target.botId || normalizeBotHandleKey(b.handle) === target.key) ??
        null;
      // Skip self-mentions so `@chief 请让 @ops-hk 检查` never shadows `@ops-hk`.
      if (candidate && !isSelfBot(candidate)) {
        mentionedBot = candidate;
      }
    }
    if (!mentionedGlobal && target.kind === 'agent') {
      const candidate =
        globalAgents.find(
          (a) => a.id === target.agentId || normalizeBotHandleKey(a.handle) === target.key,
        ) ?? null;
      if (candidate && !isSelfHandle(candidate.handle)) {
        mentionedGlobal = candidate;
      }
    }
  }

  // Also resolve a GlobalAgent matching the same handle if a Bot was mentioned first
  if (mentionedBot && !mentionedGlobal) {
    const botKey = normalizeBotHandleKey(mentionedBot.handle);
    mentionedGlobal =
      globalAgents.find((a) => normalizeBotHandleKey(a.handle) === botKey) ?? null;
  }

  return { mentionedBot, mentionedGlobal };
}

/**
 * Authoritative prompt turn routing for `dispatchAcpPromptTurn`:
 * - Distinguishes the current conversation's own `threadBoundBot` from an explicit
 *   cross-Bot / cross-Agent `@mention` (`@ops-hk`, `@prd`, etc.).
 * - In a Bot's own standalone conversation, respects the user's selected `engine`,
 *   `model`, and `effort` instead of unconditionally overwriting them with `boundBot.engine`.
 * - When a live session already exists on `boundBot.engine` and the user did not pass an
 *   explicit per-thread override, leaves `modelOverride`/`effortOverride` as `null` so live
 *   or mid-turn pending session config changes are never clobbered back to `boundBot.modelId`.
 * - When explicitly mentioning a different Bot or specialist Agent, preserves that target's
 *   configured engine, model, effort, and handle.
 */
export function resolvePromptTurnRouting(params: {
  threadId: string;
  thread?: Pick<ProjectRun, 'id' | 'delegatedAgentHandle' | 'threadSource'> | null;
  text: string;
  mention?: string | null;
  engine: EngineId;
  customAgentId?: string | null;
  bots: readonly SharedBotRecord[];
  globalAgents: readonly GlobalAgent[];
  threadSelection?: ThreadComposerSelection | null;
  hasLiveSessionForThread?: boolean;
}): PromptTurnRoutingResult {
  const {
    threadId,
    thread,
    text,
    mention,
    engine,
    customAgentId,
    bots,
    globalAgents,
    threadSelection,
    hasLiveSessionForThread = false,
  } = params;

  const threadProbe = thread ?? { id: threadId, delegatedAgentHandle: null, threadSource: null };
  const threadBoundBot = findThreadBoundBot(threadProbe, bots);
  const threadBotKey = normalizeBotHandleKey(threadBoundBot?.handle);
  const { mentionedBot, mentionedGlobal } = findExplicitMentionedTargets({
    text,
    mention,
    bots,
    globalAgents,
    excludeBotId: threadBoundBot?.id ?? null,
    excludeHandleKey: threadBotKey || null,
  });

  const mentionedBotKey = normalizeBotHandleKey(mentionedBot?.handle);
  const mentionedGlobalKey = normalizeBotHandleKey(mentionedGlobal?.handle);

  const isDifferentMentionedBot = Boolean(
    mentionedBot &&
      (!threadBoundBot ||
        (mentionedBot.id !== threadBoundBot.id && mentionedBotKey !== threadBotKey)),
  );
  const isDifferentMentionedGlobal = Boolean(
    !isDifferentMentionedBot &&
      mentionedGlobal &&
      (!threadBoundBot || mentionedGlobalKey !== threadBotKey),
  );

  // 1. Explicit `@other-bot` routing (including remote Bots such as `@ops-hk`)
  if (isDifferentMentionedBot && mentionedBot) {
    return {
      threadBoundBot,
      activeBot: mentionedBot,
      detectedGlobal: mentionedGlobal,
      isCrossTargetMention: true,
      mentionUsed: mention ?? mentionedBot.handle,
      targetEngine: mentionedBot.engine,
      customAgentId: null,
      agentHandle: mentionedBot.handle,
      modelOverride: normalizeConfigValue(mentionedBot.modelId),
      effortOverride: normalizeConfigValue(mentionedBot.effort),
    };
  }

  // 2. Explicit `@other-global-agent` routing
  if (isDifferentMentionedGlobal && mentionedGlobal) {
    return {
      threadBoundBot,
      activeBot: null,
      detectedGlobal: mentionedGlobal,
      isCrossTargetMention: true,
      mentionUsed: mention ?? mentionedGlobal.handle,
      targetEngine: mentionedGlobal.engine,
      customAgentId: null,
      agentHandle: mentionedGlobal.handle,
      modelOverride: null,
      effortOverride: null,
    };
  }

  // 3. Current conversation's own Bot standalone chat: honor user's active engine/model/effort
  if (threadBoundBot) {
    const targetEngine: EngineId = engine;
    const resolvedCustomId = customAgentId ?? null;
    const sameEngineAsBot = !resolvedCustomId && targetEngine === threadBoundBot.engine;
    const matchingSelection =
      !resolvedCustomId && threadSelection && threadSelection.engine === targetEngine
        ? threadSelection
        : null;

    let modelOverride: string | null = null;
    let effortOverride: string | null = null;

    if (sameEngineAsBot) {
      const botModel = normalizeConfigValue(threadBoundBot.modelId);
      const botEffort = normalizeConfigValue(threadBoundBot.effort);

      if (matchingSelection?.hasModelSelection) {
        modelOverride = normalizeConfigValue(matchingSelection.model);
        const modelChangedFromBot =
          modelOverride !== null &&
          (botModel === null || modelOverride.toLowerCase() !== botModel.toLowerCase());
        if (matchingSelection.hasEffortSelection) {
          effortOverride = normalizeConfigValue(matchingSelection.effort);
        } else if (!modelChangedFromBot && !hasLiveSessionForThread) {
          effortOverride = botEffort;
        } else {
          effortOverride = null;
        }
      } else if (hasLiveSessionForThread) {
        // Live session already established on `boundBot.engine`: never re-inject `boundBot.modelId`
        // so live/pending mid-turn `set_session_config` switches stay authoritative.
        modelOverride = null;
        effortOverride = matchingSelection?.hasEffortSelection
          ? normalizeConfigValue(matchingSelection.effort)
          : null;
      } else {
        modelOverride = botModel;
        effortOverride = matchingSelection?.hasEffortSelection
          ? normalizeConfigValue(matchingSelection.effort)
          : botEffort;
      }
    } else {
      // Switched away from `boundBot.engine` (e.g. AGY -> PI): NEVER leak `boundBot.modelId`/`effort`!
      modelOverride = matchingSelection?.hasModelSelection
        ? normalizeConfigValue(matchingSelection.model)
        : null;
      effortOverride = matchingSelection?.hasEffortSelection
        ? normalizeConfigValue(matchingSelection.effort)
        : null;
    }

    return {
      threadBoundBot,
      activeBot: threadBoundBot,
      detectedGlobal: null,
      isCrossTargetMention: false,
      mentionUsed: mention ?? undefined,
      targetEngine,
      customAgentId: resolvedCustomId,
      agentHandle: threadBoundBot.handle,
      modelOverride,
      effortOverride,
    };
  }

  // 4. Ordinary non-Bot conversation
  const resolvedCustomId = customAgentId ?? null;
  const ordinaryMatchingSelection =
    !resolvedCustomId &&
    !hasLiveSessionForThread &&
    threadSelection &&
    threadSelection.engine === engine
      ? threadSelection
      : null;
  return {
    threadBoundBot: null,
    activeBot: null,
    detectedGlobal: null,
    isCrossTargetMention: false,
    mentionUsed: mention ?? undefined,
    targetEngine: engine,
    customAgentId: resolvedCustomId,
    agentHandle: null,
    modelOverride: ordinaryMatchingSelection?.hasModelSelection
      ? normalizeConfigValue(ordinaryMatchingSelection.model)
      : null,
    effortOverride: ordinaryMatchingSelection?.hasEffortSelection
      ? normalizeConfigValue(ordinaryMatchingSelection.effort)
      : null,
  };
}

function matchChoiceValue(opt: AcpConfigOption, target: string): string | null {
  const clean = normalizeConfigValue(target);
  if (!clean) return null;
  if (opt.options.length === 0) return clean;
  const exact = opt.options.find((c) => c.value === clean);
  if (exact) return exact.value;
  const ci = opt.options.find((c) => c.value.toLowerCase() === clean.toLowerCase());
  return ci ? ci.value : null;
}

/**
 * Applies effective per-thread (or initial Bot default) model & effort selection onto the
 * engine's `AcpConfigOption[]` passed to `ModelEffortPicker`, so:
 * - Entering a Bot standalone chat initializes the picker to `boundBot.modelId` / `boundBot.effort`
 *   when on `boundBot.engine` (before any live session overrides or manual switches);
 * - Switching to another engine (e.g., `PI`) uses that engine's real models (never leaking `boundBot`'s);
 * - Manually picking a model or effort in the thread reflects immediately without flicker.
 */
export function applyEffectiveThreadConfigOptions(params: {
  baseOptions: readonly AcpConfigOption[];
  effortByModel?: Record<string, AcpConfigOption | null>;
  engine: EngineId;
  boundBot?: Pick<SharedBotRecord, 'engine' | 'modelId' | 'effort'> | null;
  selection?: ThreadComposerSelection | null;
  hasLiveSessionForThread?: boolean;
}): AcpConfigOption[] {
  const {
    baseOptions,
    effortByModel,
    engine,
    boundBot,
    selection,
    hasLiveSessionForThread = false,
  } = params;

  if (baseOptions.length === 0) return [];

  const matchingSelection = selection && selection.engine === engine ? selection : null;
  const sameEngineAsBot = Boolean(boundBot && boundBot.engine === engine);

  let desiredModel: string | null = null;
  let desiredEffort: string | null | undefined = undefined;
  let clearEffortIfUnspecified = false;

  if (matchingSelection?.hasModelSelection) {
    desiredModel = normalizeConfigValue(matchingSelection.model);
  } else if (sameEngineAsBot && !hasLiveSessionForThread && boundBot) {
    desiredModel = normalizeConfigValue(boundBot.modelId);
  }

  if (matchingSelection?.hasEffortSelection) {
    desiredEffort = normalizeConfigValue(matchingSelection.effort);
    if (desiredEffort === null) {
      clearEffortIfUnspecified = true;
    }
  } else if (
    !matchingSelection?.hasModelSelection &&
    sameEngineAsBot &&
    !hasLiveSessionForThread &&
    boundBot
  ) {
    desiredEffort = normalizeConfigValue(boundBot.effort);
  }

  if (desiredModel === null && desiredEffort === undefined) {
    return baseOptions as AcpConfigOption[];
  }

  let effectiveModelValue = extractConfigOptionValue(baseOptions, 'model');
  let changed = false;

  let nextOptions: AcpConfigOption[] = baseOptions.map((opt) => {
    if (desiredModel && isModelConfigOption(opt)) {
      const matched = matchChoiceValue(opt, desiredModel);
      if (matched && matched !== opt.currentValue) {
        effectiveModelValue = matched;
        changed = true;
        return { ...opt, currentValue: matched };
      }
      if (matched) {
        effectiveModelValue = matched;
      }
    }
    return opt;
  });

  if (
    desiredModel &&
    effectiveModelValue &&
    effortByModel &&
    Object.prototype.hasOwnProperty.call(effortByModel, effectiveModelValue)
  ) {
    const modelEffort = effortByModel[effectiveModelValue];
    const existingEffort = nextOptions.find((opt) => isEffortConfigOption(opt));
    if (modelEffort && modelEffort.options.length > 0) {
      const effVal =
        desiredEffort && matchChoiceValue(modelEffort, desiredEffort)
          ? matchChoiceValue(modelEffort, desiredEffort)!
          : modelEffort.currentValue;
      const alreadyMatches =
        existingEffort != null &&
        existingEffort.id === modelEffort.id &&
        existingEffort.currentValue === effVal &&
        existingEffort.options.length === modelEffort.options.length &&
        existingEffort.options.every((c, idx) => c.value === modelEffort.options[idx]?.value);
      if (!alreadyMatches) {
        const withoutEffort = nextOptions.filter((opt) => !isEffortConfigOption(opt));
        nextOptions = [...withoutEffort, { ...modelEffort, currentValue: effVal }];
        changed = true;
      }
    } else if (existingEffort) {
      nextOptions = nextOptions.filter((opt) => !isEffortConfigOption(opt));
      changed = true;
    }
  } else if (desiredEffort !== undefined) {
    if (clearEffortIfUnspecified && desiredEffort === null) {
      // Model has no effort override selected; preserve base effort option if model supports it
    } else if (desiredEffort) {
      nextOptions = nextOptions.map((opt) => {
        if (!isEffortConfigOption(opt)) return opt;
        const matched = matchChoiceValue(opt, desiredEffort!);
        if (matched && matched !== opt.currentValue) {
          changed = true;
          return { ...opt, currentValue: matched };
        }
        return opt;
      });
    }
  }

  return changed ? nextOptions : (baseOptions as AcpConfigOption[]);
}

/**
 * Single source of truth for top header Bot badge (`bot-chat-header-pill`) and empty
 * Bot welcome card (`bot-chat-welcome`), staying 100% aligned with the bottom Composer
 * selector (`leadEngine`) and dispatched/live stream avatars.
 */
export function resolveBotChatHeaderDisplay(params: {
  activeChatBot: Pick<SharedBotRecord, 'engine' | 'modelId'> | null;
  leadEngine: EngineId;
  effectiveConfigOptions?: readonly AcpConfigOption[];
  selection?: ThreadComposerSelection | null;
}): BotChatHeaderDisplay {
  const { activeChatBot, leadEngine, effectiveConfigOptions, selection } = params;
  const engine = leadEngine;
  const matchingSelection = selection && selection.engine === engine ? selection : null;
  const fromOptions = extractConfigOptionValue(effectiveConfigOptions, 'model');
  const fromSelection = matchingSelection?.hasModelSelection
    ? normalizeConfigValue(matchingSelection.model)
    : null;
  const fromBotDefault =
    activeChatBot && activeChatBot.engine === engine
      ? normalizeConfigValue(activeChatBot.modelId)
      : null;

  return {
    engine,
    model: fromSelection ?? fromOptions ?? fromBotDefault,
  };
}
