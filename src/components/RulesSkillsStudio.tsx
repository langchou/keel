import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  BookOpen,
  Check,
  Copy,
  FilePlus,
  FileText,
  FolderOpen,
  Globe,
  Plus,
  RotateCw,
  Save,
  Search,
  Sparkles,
  Trash,
  Webhook,
  X,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../lib/ime';
import { SlidingIndicator } from './motion/SlidingIndicator';
import '../styles/terminal-rules-orca.css';

export type StudioSectionTab = 'rules' | 'skills' | 'hooks';
export type RuleScope = 'workspace' | 'global';
export type LifecycleHookEvent = 'PreToolUse' | 'PostToolUse' | 'OnTurnComplete';

export interface RuleFileEntry {
  id?: string;
  name: string;
  path: string;
  relativePath?: string;
  scope: RuleScope;
  kind?: 'agents' | 'claude' | 'gemini' | 'rule' | string;
  exists?: boolean;
  sizeBytes?: number;
  updatedAt?: string;
  summary?: string;
}

export interface SkillEntry {
  id?: string;
  name: string;
  path: string;
  relativePath?: string;
  scope: RuleScope;
  source?: string;
  description?: string;
  triggers?: string[];
  sizeBytes?: number;
  updatedAt?: string;
}

export interface RulesAndSkillsCatalog {
  rules: RuleFileEntry[];
  skills: SkillEntry[];
}

export interface LifecycleHookRecord {
  id: string;
  event: LifecycleHookEvent;
  name?: string;
  matcher?: string;
  command: string;
  enabled: boolean;
  repoId?: string | null;
  note?: string;
  updatedAt?: string;
}

export type LifecycleHookInput = Omit<LifecycleHookRecord, 'id' | 'updatedAt'> & {
  id?: string;
};

export interface RulesSkillsStudioProps {
  repoId?: string | null;
  repoName?: string | null;
  repoPath?: string | null;
  initialTab?: StudioSectionTab;
  onListRulesAndSkills?: (repoPath?: string | null) => Promise<RulesAndSkillsCatalog>;
  onReadFile?: (path: string) => Promise<string>;
  onSaveFile?: (path: string, content: string, repoPath?: string | null) => Promise<void>;
  onListHooks?: (repoId?: string | null) => Promise<LifecycleHookRecord[]>;
  onUpsertHook?: (hook: LifecycleHookInput) => Promise<LifecycleHookRecord>;
  onDeleteHook?: (id: string) => Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
  onClose?: () => void;
}

interface RulePreset {
  id: string;
  label: string;
  fileName: string;
  relativePath: string;
  scope: RuleScope;
  template: string;
}

const RULE_PRESETS: ReadonlyArray<RulePreset> = [
  {
    id: 'agents',
    label: 'AGENTS.md',
    fileName: 'AGENTS.md',
    relativePath: 'AGENTS.md',
    scope: 'workspace',
    template: `# AGENTS.md\n\n## 项目约定\n- 严格保持类型安全，提交前运行类型检查与单元测试。\n- 修改 UI 时遵循既有设计 Token，不引入硬编码颜色。\n\n## 验证命令\n- \`pnpm typecheck\`\n- \`cargo test\`\n`,
  },
  {
    id: 'claude',
    label: 'CLAUDE.md',
    fileName: 'CLAUDE.md',
    relativePath: 'CLAUDE.md',
    scope: 'workspace',
    template: `# CLAUDE.md\n\n## 工作区指引\n- 优先复核相关模块上下文，避免跨范围重构。\n- 遇到不确定的破坏性操作先向用户确认。\n`,
  },
  {
    id: 'gemini',
    label: 'GEMINI.md',
    fileName: 'GEMINI.md',
    relativePath: 'GEMINI.md',
    scope: 'workspace',
    template: `# GEMINI.md\n\n## 指令与上下文\n- 使用中文回复，代码标识与技术术语保留英文原名。\n- 变更完成后报告实际执行的验证结果。\n`,
  },
  {
    id: 'agents-rule',
    label: '.agents/rules/*.md',
    fileName: 'conventions.md',
    relativePath: '.agents/rules/conventions.md',
    scope: 'workspace',
    template: `---\ndescription: 代码风格与安全规范\n---\n\n# 仓库规则\n\n- 禁止在仓库中硬编码 API Key 或私有凭据。\n- 新增接口需同时补充边界条件单测。\n`,
  },
];

interface HookPreset {
  label: string;
  event: LifecycleHookEvent;
  name: string;
  matcher: string;
  command: string;
  note: string;
}

const HOOK_PRESETS: ReadonlyArray<HookPreset> = [
  {
    label: 'PostToolUse · 类型检查',
    event: 'PostToolUse',
    name: '写入后自动检查 TypeScript',
    matcher: 'write_file|edit_file',
    command: 'pnpm tsc --noEmit',
    note: '文件写入或编辑后自动验证类型安全',
  },
  {
    label: 'PreToolUse · 敏感命令校验',
    event: 'PreToolUse',
    name: 'Shell 执行前安全检查',
    matcher: 'run_command|bash',
    command: 'echo "[Keel Hook] checking tool call"',
    note: '在执行外部命令前记录并执行自定义校验',
  },
  {
    label: 'OnTurnComplete · 完成提示音',
    event: 'OnTurnComplete',
    name: '轮次完成提示',
    matcher: '*',
    command: 'afplay /System/Library/Sounds/Glass.aiff',
    note: '长任务轮次完成后在本地触发轻量音频提示',
  },
];

const HOOK_EVENT_META: Record<
  LifecycleHookEvent,
  { label: string; badgeClass: string; desc: string }
> = {
  PreToolUse: {
    label: 'PreToolUse',
    badgeClass: 'event-pre',
    desc: '在 Agent 调用工具之前触发，可用于审计、参数校验或前置拦截。',
  },
  PostToolUse: {
    label: 'PostToolUse',
    badgeClass: 'event-post',
    desc: '在工具执行完成后触发，适合自动格式化、类型检查或局部单测。',
  },
  OnTurnComplete: {
    label: 'OnTurnComplete',
    badgeClass: 'event-turn',
    desc: '在一轮完整对话结束后触发，适合桌面提醒、日志归档或外部 Webhook。',
  },
};

const LOCAL_HOOKS_KEY = 'keel:rules-studio:hooks:v1';

function loadLocalHooks(): LifecycleHookRecord[] {
  if (typeof window === 'undefined') return [];
  try {
    const raw = window.localStorage.getItem(LOCAL_HOOKS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? (parsed as LifecycleHookRecord[]) : [];
  } catch {
    return [];
  }
}

function saveLocalHooks(hooks: LifecycleHookRecord[]): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(LOCAL_HOOKS_KEY, JSON.stringify(hooks));
  } catch {
    // ignore storage errors
  }
}

function joinPath(base: string | null | undefined, rel: string): string {
  const cleanRel = rel.replace(/^\/+/, '');
  if (!base) return cleanRel;
  return `${base.replace(/\/+$/, '')}/${cleanRel}`;
}

function parseSkillFrontmatter(content: string): { name?: string; description?: string } {
  const match = content.match(/^---\s*\n([\s\S]*?)\n---/);
  if (!match) return {};
  const body = match[1];
  const name = body.match(/^name:\s*(.+)$/m)?.[1]?.trim().replace(/^["']|["']$/g, '');
  const description = body.match(/^description:\s*(.+)$/m)?.[1]?.trim().replace(/^["']|["']$/g, '');
  return { name, description };
}

export function RulesSkillsStudio({
  repoId,
  repoName,
  repoPath,
  initialTab = 'rules',
  onListRulesAndSkills,
  onReadFile,
  onSaveFile,
  onListHooks,
  onUpsertHook,
  onDeleteHook,
  onNotify,
  onClose,
}: RulesSkillsStudioProps) {
  const searchIme = useImeGuard();
  const formIme = useImeGuard();

  const [activeTab, setActiveTab] = useState<StudioSectionTab>(initialTab);
  const [searchQuery, setSearchQuery] = useState('');
  const [loading, setLoading] = useState(false);

  // Catalog state (Rules + Skills)
  const [rules, setRules] = useState<RuleFileEntry[]>([]);
  const [skills, setSkills] = useState<SkillEntry[]>([]);
  const [hooks, setHooks] = useState<LifecycleHookRecord[]>([]);

  // Local fallback file content map when running standalone without backend onReadFile/onSaveFile
  const localContentRef = useRef<Map<string, string>>(new Map());

  // Selected document state (shared clean Markdown editor for Rules & Skills)
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [savedContent, setSavedContent] = useState('');
  const [draftContent, setDraftContent] = useState('');
  const [loadingFile, setLoadingFile] = useState(false);
  const [savingFile, setSavingFile] = useState(false);
  const [justSavedAt, setJustSavedAt] = useState<number | null>(null);
  const [pendingSelectPath, setPendingSelectPath] = useState<string | null>(null);

  // Create Rule form state
  const [creatingRule, setCreatingRule] = useState(false);
  const [rulePresetId, setRulePresetId] = useState<string>('agents');
  const [ruleScopeDraft, setRuleScopeDraft] = useState<RuleScope>(repoPath ? 'workspace' : 'global');
  const [ruleRelPathDraft, setRuleRelPathDraft] = useState('AGENTS.md');
  const [ruleBodyDraft, setRuleBodyDraft] = useState(RULE_PRESETS[0].template);

  // Hooks state
  const [hookEventFilter, setHookEventFilter] = useState<'all' | LifecycleHookEvent>('all');
  const [selectedHookId, setSelectedHookId] = useState<string | null>(null);
  const [creatingHook, setCreatingHook] = useState(false);
  const [confirmDeleteHookId, setConfirmDeleteHookId] = useState<string | null>(null);
  const [savingHook, setSavingHook] = useState(false);

  // Hook form draft
  const [hookEventDraft, setHookEventDraft] = useState<LifecycleHookEvent>('PostToolUse');
  const [hookNameDraft, setHookNameDraft] = useState('');
  const [hookMatcherDraft, setHookMatcherDraft] = useState('*');
  const [hookCommandDraft, setHookCommandDraft] = useState('');
  const [hookScopeDraft, setHookScopeDraft] = useState<RuleScope>(repoId ? 'workspace' : 'global');
  const [hookNoteDraft, setHookNoteDraft] = useState('');
  const [hookEnabledDraft, setHookEnabledDraft] = useState(true);

  const isFileDirty = selectedPath !== null && draftContent !== savedContent;

  // Load file helper
  const loadDocument = useCallback(
    async (path: string) => {
      setSelectedPath(path);
      setCreatingRule(false);
      setPendingSelectPath(null);
      setJustSavedAt(null);

      if (!onReadFile) {
        const local = localContentRef.current.get(path) ?? '';
        setSavedContent(local);
        setDraftContent(local);
        return;
      }

      setLoadingFile(true);
      try {
        const text = await onReadFile(path);
        setSavedContent(text);
        setDraftContent(text);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        onNotify?.(`读取文件失败：${msg}`, 'amber');
        setSavedContent('');
        setDraftContent('');
      } finally {
        setLoadingFile(false);
      }
    },
    [onNotify, onReadFile],
  );

  // Load Rules, Skills & Hooks
  const refreshAll = useCallback(async () => {
    setLoading(true);
    try {
      if (onListRulesAndSkills) {
        const catalog = await onListRulesAndSkills(repoPath);
        const nextRules = Array.isArray(catalog?.rules) ? catalog.rules : [];
        const nextSkills = Array.isArray(catalog?.skills) ? catalog.skills : [];
        setRules(nextRules);
        setSkills(nextSkills);
      }
      if (onListHooks) {
        const loadedHooks = await onListHooks(repoId);
        setHooks(Array.isArray(loadedHooks) ? loadedHooks : []);
      } else {
        setHooks(loadLocalHooks());
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      onNotify?.(`加载规则与技能目录失败：${msg}`, 'amber');
    } finally {
      setLoading(false);
    }
  }, [onListHooks, onListRulesAndSkills, onNotify, repoId, repoPath]);

  useEffect(() => {
    void refreshAll();
  }, [refreshAll]);

  // Auto-select first item when switching to rules/skills if nothing is selected
  useEffect(() => {
    if (activeTab === 'rules' && !creatingRule) {
      const currentInRules = selectedPath && rules.some((r) => r.path === selectedPath);
      if (!currentInRules && rules.length > 0 && !isFileDirty) {
        void loadDocument(rules[0].path);
      }
    } else if (activeTab === 'skills') {
      const currentInSkills = selectedPath && skills.some((s) => s.path === selectedPath);
      if (!currentInSkills && skills.length > 0 && !isFileDirty) {
        void loadDocument(skills[0].path);
      }
    }
  }, [activeTab, creatingRule, isFileDirty, loadDocument, rules, selectedPath, skills]);

  const requestSelectDocument = useCallback(
    (path: string) => {
      if (path === selectedPath && !creatingRule) return;
      if (isFileDirty) {
        setPendingSelectPath(path);
        return;
      }
      void loadDocument(path);
    },
    [creatingRule, isFileDirty, loadDocument, selectedPath],
  );

  // Save current document
  const handleSaveDocument = useCallback(async (): Promise<boolean> => {
    if (!selectedPath || savingFile) return false;
    setSavingFile(true);
    try {
      if (onSaveFile) {
        await onSaveFile(selectedPath, draftContent, repoPath);
      } else {
        localContentRef.current.set(selectedPath, draftContent);
      }
      setSavedContent(draftContent);
      setJustSavedAt(Date.now());
      onNotify?.('已保存文件变更', 'emerald');
      return true;
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      onNotify?.(`保存失败：${msg}`, 'amber');
      return false;
    } finally {
      setSavingFile(false);
    }
  }, [draftContent, onNotify, onSaveFile, repoPath, savingFile, selectedPath]);

  // Create new rule flow
  const openCreateRuleForm = useCallback(
    (preset?: RulePreset) => {
      const chosen = preset ?? RULE_PRESETS[0];
      setActiveTab('rules');
      setCreatingRule(true);
      setPendingSelectPath(null);
      setRulePresetId(chosen.id);
      setRuleScopeDraft(repoPath ? chosen.scope : 'global');
      setRuleRelPathDraft(chosen.relativePath);
      setRuleBodyDraft(chosen.template);
    },
    [repoPath],
  );

  const handleSubmitNewRule = async (e: React.FormEvent) => {
    e.preventDefault();
    const cleanRel = ruleRelPathDraft.trim();
    if (!cleanRel) return;

    const fullPath =
      ruleScopeDraft === 'global'
        ? cleanRel.startsWith('~/')
          ? cleanRel
          : `~/.agents/rules/${cleanRel.replace(/^\.agents\/rules\//, '')}`
        : joinPath(repoPath, cleanRel);

    setSavingFile(true);
    try {
      if (onSaveFile) {
        await onSaveFile(fullPath, ruleBodyDraft, repoPath);
      } else {
        localContentRef.current.set(fullPath, ruleBodyDraft);
      }

      const fileName = cleanRel.split('/').pop() || cleanRel;
      const newEntry: RuleFileEntry = {
        id: fullPath,
        name: fileName,
        path: fullPath,
        relativePath: ruleScopeDraft === 'global' ? fullPath : cleanRel,
        scope: ruleScopeDraft,
        exists: true,
        updatedAt: new Date().toISOString(),
      };

      setRules((prev) => {
        const filtered = prev.filter((r) => r.path !== fullPath);
        return [newEntry, ...filtered];
      });
      setCreatingRule(false);
      setSelectedPath(fullPath);
      setSavedContent(ruleBodyDraft);
      setDraftContent(ruleBodyDraft);
      setJustSavedAt(Date.now());
      onNotify?.(`已创建规则文件「${fileName}」`, 'emerald');

      if (onListRulesAndSkills) {
        void refreshAll();
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      onNotify?.(`创建规则失败：${msg}`, 'amber');
    } finally {
      setSavingFile(false);
    }
  };

  // Hook form selection & CRUD
  const populateHookForm = useCallback(
    (hook: LifecycleHookRecord | null) => {
      setConfirmDeleteHookId(null);
      if (!hook) {
        setSelectedHookId(null);
        setCreatingHook(true);
        setHookEventDraft('PostToolUse');
        setHookNameDraft('');
        setHookMatcherDraft('*');
        setHookCommandDraft('');
        setHookScopeDraft(repoId ? 'workspace' : 'global');
        setHookNoteDraft('');
        setHookEnabledDraft(true);
        return;
      }
      setSelectedHookId(hook.id);
      setCreatingHook(false);
      setHookEventDraft(hook.event);
      setHookNameDraft(hook.name ?? '');
      setHookMatcherDraft(hook.matcher ?? '*');
      setHookCommandDraft(hook.command);
      setHookScopeDraft(hook.repoId ? 'workspace' : 'global');
      setHookNoteDraft(hook.note ?? '');
      setHookEnabledDraft(hook.enabled);
    },
    [repoId],
  );

  const handleSaveHook = useCallback(async () => {
    const command = hookCommandDraft.trim();
    if (!command || savingHook) return;

    const payload: LifecycleHookInput = {
      id: creatingHook ? undefined : selectedHookId ?? undefined,
      event: hookEventDraft,
      name: hookNameDraft.trim() || undefined,
      matcher: hookMatcherDraft.trim() || '*',
      command,
      enabled: hookEnabledDraft,
      repoId: hookScopeDraft === 'workspace' ? repoId ?? null : null,
      note: hookNoteDraft.trim() || undefined,
    };

    setSavingHook(true);
    try {
      let saved: LifecycleHookRecord;
      if (onUpsertHook) {
        saved = await onUpsertHook(payload);
      } else {
        saved = {
          ...payload,
          id: payload.id ?? `hook-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
          updatedAt: new Date().toISOString(),
        };
      }
      setHooks((prev) => {
        const exists = prev.some((h) => h.id === saved.id);
        const next = exists ? prev.map((h) => (h.id === saved.id ? saved : h)) : [saved, ...prev];
        if (!onUpsertHook) saveLocalHooks(next);
        return next;
      });
      setSelectedHookId(saved.id);
      setCreatingHook(false);
      onNotify?.(
        creatingHook ? `已创建 ${saved.event} Hook` : `已更新 ${saved.event} Hook`,
        'emerald',
      );
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      onNotify?.(`保存 Hook 失败：${msg}`, 'amber');
    } finally {
      setSavingHook(false);
    }
  }, [
    creatingHook,
    hookCommandDraft,
    hookEnabledDraft,
    hookEventDraft,
    hookMatcherDraft,
    hookNameDraft,
    hookNoteDraft,
    hookScopeDraft,
    onNotify,
    onUpsertHook,
    repoId,
    savingHook,
    selectedHookId,
  ]);

  const handleToggleHookEnabled = useCallback(
    async (hook: LifecycleHookRecord, e: React.MouseEvent) => {
      e.stopPropagation();
      const nextEnabled = !hook.enabled;
      const updated: LifecycleHookRecord = { ...hook, enabled: nextEnabled };
      setHooks((prev) => {
        const next = prev.map((h) => (h.id === hook.id ? updated : h));
        if (!onUpsertHook) saveLocalHooks(next);
        return next;
      });
      if (selectedHookId === hook.id) {
        setHookEnabledDraft(nextEnabled);
      }
      if (onUpsertHook) {
        try {
          await onUpsertHook({
            id: hook.id,
            event: hook.event,
            name: hook.name,
            matcher: hook.matcher,
            command: hook.command,
            enabled: nextEnabled,
            repoId: hook.repoId ?? null,
            note: hook.note,
          });
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          onNotify?.(`更新 Hook 状态失败：${msg}`, 'amber');
          // revert on failure
          setHooks((prev) => prev.map((h) => (h.id === hook.id ? hook : h)));
        }
      }
    },
    [onNotify, onUpsertHook, selectedHookId],
  );

  const handleDeleteHook = useCallback(
    async (id: string) => {
      try {
        if (onDeleteHook) {
          await onDeleteHook(id);
        }
        setHooks((prev) => {
          const next = prev.filter((h) => h.id !== id);
          if (!onDeleteHook) saveLocalHooks(next);
          return next;
        });
        if (selectedHookId === id) {
          setSelectedHookId(null);
          setCreatingHook(false);
        }
        setConfirmDeleteHookId(null);
        onNotify?.('已删除生命周期 Hook', 'emerald');
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        onNotify?.(`删除 Hook 失败：${msg}`, 'amber');
      }
    },
    [onDeleteHook, onNotify, selectedHookId],
  );

  // Scoped ⌘S / Ctrl+S save shortcut
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 's') {
        if (activeTab === 'hooks' && (creatingHook || selectedHookId)) {
          e.preventDefault();
          void handleSaveHook();
        } else if ((activeTab === 'rules' || activeTab === 'skills') && selectedPath && isFileDirty) {
          e.preventDefault();
          void handleSaveDocument();
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    activeTab,
    creatingHook,
    handleSaveDocument,
    handleSaveHook,
    isFileDirty,
    selectedHookId,
    selectedPath,
  ]);

  // Filtered lists
  const q = searchQuery.trim().toLowerCase();

  const filteredRules = useMemo(() => {
    if (!q) return rules;
    return rules.filter((r) =>
      `${r.name} ${r.relativePath ?? ''} ${r.path} ${r.summary ?? ''}`.toLowerCase().includes(q),
    );
  }, [q, rules]);

  const workspaceRules = useMemo(
    () => filteredRules.filter((r) => r.scope === 'workspace'),
    [filteredRules],
  );
  const globalRules = useMemo(
    () => filteredRules.filter((r) => r.scope === 'global'),
    [filteredRules],
  );

  const filteredSkills = useMemo(() => {
    if (!q) return skills;
    return skills.filter((s) =>
      `${s.name} ${s.description ?? ''} ${s.source ?? ''} ${s.path}`.toLowerCase().includes(q),
    );
  }, [q, skills]);

  const filteredHooks = useMemo(() => {
    return hooks.filter((h) => {
      if (hookEventFilter !== 'all' && h.event !== hookEventFilter) return false;
      if (!q) return true;
      return `${h.event} ${h.name ?? ''} ${h.command} ${h.matcher ?? ''} ${h.note ?? ''}`
        .toLowerCase()
        .includes(q);
    });
  }, [hookEventFilter, hooks, q]);

  const activeRule = useMemo(
    () => (selectedPath ? rules.find((r) => r.path === selectedPath) ?? null : null),
    [rules, selectedPath],
  );
  const activeSkill = useMemo(
    () => (selectedPath ? skills.find((s) => s.path === selectedPath) ?? null : null),
    [selectedPath, skills],
  );
  const activeDocMeta = activeTab === 'skills' ? activeSkill : activeRule;
  const parsedSkillMeta = useMemo(
    () => (activeTab === 'skills' && draftContent ? parseSkillFrontmatter(draftContent) : {}),
    [activeTab, draftContent],
  );

  const lineCount = useMemo(() => (draftContent ? draftContent.split('\n').length : 0), [draftContent]);

  const copyBadgePath = (path: string) => {
    navigator.clipboard?.writeText(path).catch(() => {});
    onNotify?.('已复制文件路径', 'emerald');
  };

  const renderMarkdownEditor = () => {
    if (!selectedPath || !activeDocMeta) {
      return (
        <div className="rsh-empty">
          {activeTab === 'skills' ? (
            <>
              <Sparkles size={24} strokeWidth={1.5} color="var(--ink-muted)" trigger="none" />
              <div className="rsh-empty-title">
                {skills.length === 0 ? '尚未发现已安装的 Skill 技能包' : '选择左侧技能以查看或编辑 SKILL.md'}
              </div>
              <div className="rsh-empty-desc">
                Keel 会自动扫描 <code className="mono">~/.gemini/config/skills/</code>、
                <code className="mono">~/.agents/skills/</code> 与当前仓库的{' '}
                <code className="mono">.agents/skills/</code> 目录下的 <code className="mono">SKILL.md</code>。
              </div>
            </>
          ) : (
            <>
              <BookOpen size={24} strokeWidth={1.5} color="var(--ink-muted)" trigger="none" />
              <div className="rsh-empty-title">
                {rules.length === 0 ? '当前工作区暂无指令规则文件' : '选择左侧规则文件开始编辑'}
              </div>
              <div className="rsh-empty-desc">
                集中管理 <code className="mono">AGENTS.md</code>、<code className="mono">CLAUDE.md</code>、
                <code className="mono">GEMINI.md</code> 与 <code className="mono">.agents/rules/*.md</code>，
                让所有 AI 引擎遵循统一的工程约束。
              </div>
              <div className="rsh-preset-chips">
                {RULE_PRESETS.map((preset) => (
                  <button
                    key={preset.id}
                    type="button"
                    className="rsh-preset-chip"
                    onClick={() => openCreateRuleForm(preset)}
                  >
                    <Plus size={11} strokeWidth={1.8} trigger="none" />
                    <span className="mono">{preset.label}</span>
                  </button>
                ))}
              </div>
            </>
          )}
        </div>
      );
    }

    const displayPath = activeDocMeta.relativePath || activeDocMeta.path;

    return (
      <>
        <div className="rsh-editor-head">
          <div className="rsh-editor-ident">
            <div className="rsh-editor-title-row">
              <FileText size={14} strokeWidth={1.7} color="var(--ink-secondary)" trigger="none" />
              <span className="rsh-editor-filename">{activeDocMeta.name}</span>
              <span className={`rsh-scope-tag ${activeDocMeta.scope}`}>
                {activeDocMeta.scope === 'workspace' ? '当前仓库' : '全局'}
              </span>
              {isFileDirty ? (
                <span className="rsh-dirty-pill">
                  <span className="rsh-dirty-dot" />
                  <span>未保存</span>
                </span>
              ) : justSavedAt ? (
                <span className="rsh-saved-pill">
                  <Check size={11} strokeWidth={2} trigger="none" />
                  <span>已保存</span>
                </span>
              ) : null}
            </div>

            <button
              type="button"
              className="rsh-path-badge"
              onClick={() => copyBadgePath(activeDocMeta.path)}
              title={`点击复制完整路径：${activeDocMeta.path}`}
            >
              <span>{displayPath}</span>
              <Copy size={10} strokeWidth={1.7} trigger="none" />
            </button>
          </div>

          <div className="rsh-editor-actions">
            {isFileDirty && (
              <button
                type="button"
                className="btn ghost sm"
                onClick={() => {
                  setDraftContent(savedContent);
                  setPendingSelectPath(null);
                }}
              >
                还原
              </button>
            )}
            <button
              type="button"
              className="btn primary sm"
              disabled={!isFileDirty || savingFile}
              onClick={() => void handleSaveDocument()}
              title="保存更改 (⌘S)"
            >
              <Save size={12} strokeWidth={1.7} trigger="none" />
              <span>{savingFile ? '保存中…' : '保存 (⌘S)'}</span>
            </button>
          </div>
        </div>

        {activeTab === 'skills' && activeSkill && (
          <div className="rsh-skill-meta-bar">
            <div>
              <strong>{parsedSkillMeta.name || activeSkill.name}</strong>
              {(parsedSkillMeta.description || activeSkill.description) && (
                <span> — {parsedSkillMeta.description || activeSkill.description}</span>
              )}
            </div>
            {activeSkill.source && <span className="rsh-scope-tag mono">{activeSkill.source}</span>}
          </div>
        )}

        {pendingSelectPath && (
          <div className="rsh-guard-banner" role="alert">
            <span>当前文件存在未保存的修改，是否先保存再切换？</span>
            <div className="rsh-editor-actions">
              <button
                type="button"
                className="btn primary xs"
                onClick={async () => {
                  const target = pendingSelectPath;
                  const ok = await handleSaveDocument();
                  if (ok && target) void loadDocument(target);
                }}
              >
                保存并切换
              </button>
              <button
                type="button"
                className="btn secondary xs"
                onClick={() => {
                  const target = pendingSelectPath;
                  setPendingSelectPath(null);
                  if (target) void loadDocument(target);
                }}
              >
                放弃更改
              </button>
              <button
                type="button"
                className="btn ghost xs"
                onClick={() => setPendingSelectPath(null)}
              >
                取消
              </button>
            </div>
          </div>
        )}

        <div className="rsh-textarea-wrap">
          <textarea
            className="rsh-textarea"
            value={loadingFile ? '加载文件内容…' : draftContent}
            disabled={loadingFile}
            onChange={(e) => {
              setDraftContent(e.target.value);
              setJustSavedAt(null);
            }}
            onKeyDown={(e) => {
              if (e.key === 'Tab') {
                e.preventDefault();
                const el = e.currentTarget;
                const start = el.selectionStart;
                const end = el.selectionEnd;
                const next = `${draftContent.slice(0, start)}  ${draftContent.slice(end)}`;
                setDraftContent(next);
                requestAnimationFrame(() => {
                  el.selectionStart = el.selectionEnd = start + 2;
                });
              }
            }}
            placeholder="在此编写 Markdown 指令或技能说明…"
            spellCheck={false}
            aria-label={`编辑 ${activeDocMeta.name}`}
          />
        </div>

        <div className="rsh-editor-foot">
          <span>
            {lineCount} 行 · {draftContent.length} 字符 · UTF-8 Markdown
          </span>
          <span>快捷键：⌘S / Ctrl+S 保存</span>
        </div>
      </>
    );
  };

  return (
    <div className="rsh-shell" aria-label="规则、技能与生命周期钩子工作室">
      {/* Studio Header + Segmented Switcher */}
      <header className="rsh-header">
        <div className="rsh-header-left">
          <h2 className="rsh-title">规则 · 技能 · Hooks</h2>
          <span className="rsh-repo-badge" title={repoPath || '全局作用域'}>
            {repoPath ? (
              <FolderOpen size={11} strokeWidth={1.7} trigger="none" />
            ) : (
              <Globe size={11} strokeWidth={1.7} trigger="none" />
            )}
            <span>{repoName || (repoPath ? repoPath.split('/').pop() : '全局空间')}</span>
          </span>
        </div>

        <div className="rsh-segmented" role="tablist" aria-label="工作室分类切换">
          {(
            [
              { id: 'rules', label: '指令规则 Rules', icon: BookOpen, count: rules.length },
              { id: 'skills', label: '技能 Skills', icon: Sparkles, count: skills.length },
              {
                id: 'hooks',
                label: '生命周期 Hooks',
                icon: Webhook,
                count: hooks.filter((h) => h.enabled).length,
              },
            ] as const
          ).map((seg) => {
            const Icon = seg.icon;
            const isActive = activeTab === seg.id;
            return (
              <button
                key={seg.id}
                type="button"
                role="tab"
                aria-selected={isActive}
                className={`rsh-seg-btn ${isActive ? 'active' : ''}`}
                onClick={() => {
                  setActiveTab(seg.id);
                  setCreatingRule(false);
                  setPendingSelectPath(null);
                }}
              >
                {isActive && <SlidingIndicator layoutId="rsh-studio-seg" className="rsh-seg-pill" />}
                <Icon size={12} strokeWidth={1.7} trigger="none" />
                <span>{seg.label}</span>
                <span className="rsh-seg-count">{seg.count}</span>
              </button>
            );
          })}
        </div>

        <div className="rsh-header-right">
          <button
            type="button"
            className="btn ghost sm"
            onClick={() => void refreshAll()}
            disabled={loading}
            title="重新扫描本地规则、技能与 Hooks"
          >
            <RotateCw
              size={12}
              strokeWidth={1.7}
              className={loading ? 'prm-spin' : undefined}
              trigger="none"
            />
            <span>刷新</span>
          </button>

          {activeTab === 'rules' && (
            <button
              type="button"
              className="btn primary sm"
              onClick={() => openCreateRuleForm()}
            >
              <Plus size={12} strokeWidth={1.9} trigger="none" />
              <span>新建规则</span>
            </button>
          )}

          {activeTab === 'hooks' && (
            <button
              type="button"
              className="btn primary sm"
              onClick={() => populateHookForm(null)}
            >
              <Plus size={12} strokeWidth={1.9} trigger="none" />
              <span>新建 Hook</span>
            </button>
          )}

          {onClose && (
            <button
              type="button"
              className="icon-btn sm"
              onClick={onClose}
              aria-label="关闭规则工作室"
              title="关闭"
            >
              <X size={14} strokeWidth={1.7} trigger="none" />
            </button>
          )}
        </div>
      </header>

      {/* Main Split Workspace */}
      <div className="rsh-body">
        {/* Left Compact List Pane */}
        <aside className="rsh-list-pane" aria-label="条目列表">
          <div className="rsh-list-tools">
            <div className="rsh-search-box">
              <Search size={12} strokeWidth={1.7} color="var(--ink-muted)" trigger="none" />
              <input
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
                placeholder={
                  activeTab === 'rules'
                    ? '筛选 Rules 文件…'
                    : activeTab === 'skills'
                      ? '筛选 Skills 技能…'
                      : '筛选生命周期 Hooks…'
                }
                {...searchIme.compositionProps}
                aria-label="搜索列表"
              />
              {searchQuery && (
                <button
                  type="button"
                  className="mt-tab-action"
                  onClick={() => setSearchQuery('')}
                  aria-label="清空搜索"
                >
                  <X size={11} strokeWidth={1.8} trigger="none" />
                </button>
              )}
            </div>

            {activeTab === 'hooks' && (
              <div className="rsh-filter-pills" role="group" aria-label="按触发阶段筛选">
                {(['all', 'PreToolUse', 'PostToolUse', 'OnTurnComplete'] as const).map((stage) => (
                  <button
                    key={stage}
                    type="button"
                    className={`rsh-filter-pill ${hookEventFilter === stage ? 'active' : ''}`}
                    onClick={() => setHookEventFilter(stage)}
                  >
                    {stage === 'all' ? '全部' : stage}
                  </button>
                ))}
              </div>
            )}
          </div>

          <div className="rsh-list-scroll">
            {/* TAB 1 LIST: RULES */}
            {activeTab === 'rules' && (
              <>
                {workspaceRules.length > 0 && (
                  <div className="rsh-group">
                    <div className="rsh-group-label">
                      <span>当前仓库</span>
                      <span>{workspaceRules.length}</span>
                    </div>
                    {workspaceRules.map((rule) => {
                      const activeItem = !creatingRule && selectedPath === rule.path;
                      return (
                        <button
                          key={rule.path}
                          type="button"
                          className={`rsh-item ${activeItem ? 'active' : ''}`}
                          onClick={() => requestSelectDocument(rule.path)}
                        >
                          <div className="rsh-item-top">
                            <span className="rsh-item-title-wrap">
                              <FileText size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                              <span className="rsh-item-name">{rule.name}</span>
                            </span>
                            {activeItem && isFileDirty && <span className="rsh-dirty-dot" title="未保存" />}
                            <span className="rsh-scope-tag workspace">仓库</span>
                          </div>
                          <span className="rsh-item-sub">{rule.relativePath || rule.path}</span>
                        </button>
                      );
                    })}
                  </div>
                )}

                {globalRules.length > 0 && (
                  <div className="rsh-group">
                    <div className="rsh-group-label">
                      <span>全局规则</span>
                      <span>{globalRules.length}</span>
                    </div>
                    {globalRules.map((rule) => {
                      const activeItem = !creatingRule && selectedPath === rule.path;
                      return (
                        <button
                          key={rule.path}
                          type="button"
                          className={`rsh-item ${activeItem ? 'active' : ''}`}
                          onClick={() => requestSelectDocument(rule.path)}
                        >
                          <div className="rsh-item-top">
                            <span className="rsh-item-title-wrap">
                              <Globe size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                              <span className="rsh-item-name">{rule.name}</span>
                            </span>
                            {activeItem && isFileDirty && <span className="rsh-dirty-dot" title="未保存" />}
                            <span className="rsh-scope-tag">全局</span>
                          </div>
                          <span className="rsh-item-sub">{rule.relativePath || rule.path}</span>
                        </button>
                      );
                    })}
                  </div>
                )}

                {filteredRules.length === 0 && (
                  <div className="rsh-empty">
                    <div className="rsh-empty-desc">
                      {q ? '没有匹配的规则文件' : '尚未发现规则文件，点击右上角「+ 新建规则」快速创建。'}
                    </div>
                  </div>
                )}
              </>
            )}

            {/* TAB 2 LIST: SKILLS */}
            {activeTab === 'skills' && (
              <>
                {filteredSkills.length > 0 ? (
                  <div className="rsh-group">
                    <div className="rsh-group-label">
                      <span>已发现 SKILL.md</span>
                      <span>{filteredSkills.length}</span>
                    </div>
                    {filteredSkills.map((skill) => {
                      const activeItem = selectedPath === skill.path;
                      return (
                        <button
                          key={skill.path}
                          type="button"
                          className={`rsh-item ${activeItem ? 'active' : ''}`}
                          onClick={() => requestSelectDocument(skill.path)}
                        >
                          <div className="rsh-item-top">
                            <span className="rsh-item-title-wrap">
                              <Sparkles size={13} strokeWidth={1.6} color="var(--accent-ink)" trigger="none" />
                              <span className="rsh-item-name">{skill.name}</span>
                            </span>
                            {activeItem && isFileDirty && <span className="rsh-dirty-dot" title="未保存" />}
                            <span className={`rsh-scope-tag ${skill.scope}`}>
                              {skill.scope === 'workspace' ? '仓库' : '全局'}
                            </span>
                          </div>
                          {skill.description && <span className="rsh-item-desc">{skill.description}</span>}
                          <span className="rsh-item-sub">{skill.source || skill.relativePath || skill.path}</span>
                        </button>
                      );
                    })}
                  </div>
                ) : (
                  <div className="rsh-empty">
                    <div className="rsh-empty-desc">
                      {q ? '没有匹配的 Skill' : '暂未检测到本地 SKILL.md 目录。'}
                    </div>
                  </div>
                )}
              </>
            )}

            {/* TAB 3 LIST: LIFECYCLE HOOKS */}
            {activeTab === 'hooks' && (
              <>
                {filteredHooks.length > 0 ? (
                  <div className="rsh-group">
                    <div className="rsh-group-label">
                      <span>已配置钩子</span>
                      <span>{filteredHooks.length}</span>
                    </div>
                    {filteredHooks.map((hook) => {
                      const activeItem = !creatingHook && selectedHookId === hook.id;
                      const meta = HOOK_EVENT_META[hook.event];
                      return (
                        <div
                          key={hook.id}
                          role="button"
                          tabIndex={0}
                          className={`rsh-item ${activeItem ? 'active' : ''}`}
                          onClick={() => populateHookForm(hook)}
                          onKeyDown={(e) => {
                            if (e.key === 'Enter' || e.key === ' ') {
                              e.preventDefault();
                              populateHookForm(hook);
                            }
                          }}
                        >
                          <div className="rsh-item-top">
                            <span className={`rsh-scope-tag ${meta.badgeClass}`}>{meta.label}</span>
                            <button
                              type="button"
                              role="switch"
                              aria-checked={hook.enabled}
                              aria-label={`启用 Hook ${hook.name || hook.command}`}
                              className={`ks-switch ${hook.enabled ? 'on' : ''}`}
                              onClick={(e) => void handleToggleHookEnabled(hook, e)}
                            >
                              <span className="ks-switch-thumb" />
                            </button>
                          </div>
                          <span className="rsh-item-name">{hook.name || hook.command}</span>
                          <span className="rsh-item-sub">{hook.command}</span>
                        </div>
                      );
                    })}
                  </div>
                ) : (
                  <div className="rsh-empty">
                    <div className="rsh-empty-desc">
                      {q || hookEventFilter !== 'all'
                        ? '没有匹配的生命周期 Hook'
                        : '尚未配置生命周期 Hook，可点击「+ 新建 Hook」自动化检查与提醒。'}
                    </div>
                  </div>
                )}
              </>
            )}
          </div>
        </aside>

        {/* Right Clean Editor / Create Form Pane */}
        <section className="rsh-editor-pane" aria-label="编辑与配置区域">
          {/* Create New Rule Form */}
          {activeTab === 'rules' && creatingRule && (
            <div className="rsh-form-scroll">
              <form className="rsh-form-card" onSubmit={handleSubmitNewRule}>
                <div>
                  <h3 className="rsh-form-title">新建指令规则文件</h3>
                  <p className="rsh-form-sub">
                    选择标准约定文件或自定义 <code className="mono">.agents/rules/*.md</code> 路径，创建后可立即在线编辑。
                  </p>
                </div>

                <div className="rsh-field">
                  <span className="rsh-label">常用模板</span>
                  <div className="rsh-preset-chips">
                    {RULE_PRESETS.map((preset) => (
                      <button
                        key={preset.id}
                        type="button"
                        className={`rsh-preset-chip ${rulePresetId === preset.id ? 'active' : ''}`}
                        onClick={() => {
                          setRulePresetId(preset.id);
                          setRuleRelPathDraft(preset.relativePath);
                          setRuleBodyDraft(preset.template);
                        }}
                      >
                        <FilePlus size={11} strokeWidth={1.7} trigger="none" />
                        <span className="mono">{preset.label}</span>
                      </button>
                    ))}
                  </div>
                </div>

                <div className="rsh-field-grid">
                  <div className="rsh-field">
                    <span className="rsh-label">作用范围</span>
                    <div className="ks-segmented" role="radiogroup" aria-label="规则作用范围">
                      <button
                        type="button"
                        role="radio"
                        aria-checked={ruleScopeDraft === 'workspace'}
                        className={`ks-seg-btn ${ruleScopeDraft === 'workspace' ? 'active' : ''}`}
                        onClick={() => setRuleScopeDraft('workspace')}
                      >
                        当前仓库
                      </button>
                      <button
                        type="button"
                        role="radio"
                        aria-checked={ruleScopeDraft === 'global'}
                        className={`ks-seg-btn ${ruleScopeDraft === 'global' ? 'active' : ''}`}
                        onClick={() => setRuleScopeDraft('global')}
                      >
                        全局规则
                      </button>
                    </div>
                  </div>

                  <label className="rsh-field">
                    <span className="rsh-label">相对路径</span>
                    <input
                      required
                      className="rsh-input mono"
                      value={ruleRelPathDraft}
                      onChange={(e) => setRuleRelPathDraft(e.target.value)}
                      placeholder="AGENTS.md 或 .agents/rules/rust.md"
                      {...formIme.compositionProps}
                    />
                  </label>
                </div>

                <label className="rsh-field">
                  <span className="rsh-label">初始内容 (Markdown)</span>
                  <textarea
                    className="rsh-textarea"
                    style={{
                      minHeight: 190,
                      border: '1px solid var(--line-mid)',
                      borderRadius: 'var(--r-ctl)',
                    }}
                    value={ruleBodyDraft}
                    onChange={(e) => setRuleBodyDraft(e.target.value)}
                    spellCheck={false}
                  />
                </label>

                <div className="rsh-form-foot">
                  <span className="rsh-item-sub">
                    目标路径：{ruleScopeDraft === 'global' ? `~/.agents/rules/${ruleRelPathDraft}` : joinPath(repoPath, ruleRelPathDraft)}
                  </span>
                  <div className="rsh-form-foot-actions">
                    <button
                      type="button"
                      className="btn ghost sm"
                      onClick={() => setCreatingRule(false)}
                    >
                      取消
                    </button>
                    <button type="submit" className="btn primary sm" disabled={savingFile}>
                      <Check size={13} strokeWidth={1.8} trigger="none" />
                      <span>{savingFile ? '创建中…' : '创建并保存'}</span>
                    </button>
                  </div>
                </div>
              </form>
            </div>
          )}

          {/* Rules / Skills Clean Markdown Editor */}
          {((activeTab === 'rules' && !creatingRule) || activeTab === 'skills') &&
            renderMarkdownEditor()}

          {/* Hooks Detail Editor / + 新建 Hook Form */}
          {activeTab === 'hooks' && (
            <div className="rsh-form-scroll">
              {!creatingHook && !selectedHookId ? (
                <div className="rsh-empty">
                  <Webhook size={24} strokeWidth={1.5} color="var(--ink-muted)" trigger="none" />
                  <div className="rsh-empty-title">生命周期自动化 Hooks</div>
                  <div className="rsh-empty-desc">
                    在 <code className="mono">PreToolUse</code>、<code className="mono">PostToolUse</code> 或{' '}
                    <code className="mono">OnTurnComplete</code> 阶段自动运行本地脚本，实现类型检查、安全审计与任务提醒。
                  </div>
                  <div className="rsh-preset-chips">
                    {HOOK_PRESETS.map((preset) => (
                      <button
                        key={preset.label}
                        type="button"
                        className="rsh-preset-chip"
                        onClick={() => {
                          setCreatingHook(true);
                          setSelectedHookId(null);
                          setHookEventDraft(preset.event);
                          setHookNameDraft(preset.name);
                          setHookMatcherDraft(preset.matcher);
                          setHookCommandDraft(preset.command);
                          setHookNoteDraft(preset.note);
                          setHookEnabledDraft(true);
                        }}
                      >
                        <Plus size={11} strokeWidth={1.8} trigger="none" />
                        <span>{preset.label}</span>
                      </button>
                    ))}
                  </div>
                </div>
              ) : (
                <form
                  className="rsh-form-card"
                  onSubmit={(e) => {
                    e.preventDefault();
                    void handleSaveHook();
                  }}
                >
                  <div className="rsh-item-top">
                    <div>
                      <h3 className="rsh-form-title">
                        {creatingHook ? '新建生命周期 Hook' : '编辑生命周期 Hook'}
                      </h3>
                      <p className="rsh-form-sub">{HOOK_EVENT_META[hookEventDraft].desc}</p>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={hookEnabledDraft}
                      aria-label="启用当前 Hook"
                      className={`ks-switch ${hookEnabledDraft ? 'on' : ''}`}
                      onClick={() => setHookEnabledDraft((v) => !v)}
                    >
                      <span className="ks-switch-thumb" />
                    </button>
                  </div>

                  {creatingHook && (
                    <div className="rsh-field">
                      <span className="rsh-label">快捷预设</span>
                      <div className="rsh-preset-chips">
                        {HOOK_PRESETS.map((preset) => (
                          <button
                            key={preset.label}
                            type="button"
                            className="rsh-preset-chip"
                            onClick={() => {
                              setHookEventDraft(preset.event);
                              setHookNameDraft(preset.name);
                              setHookMatcherDraft(preset.matcher);
                              setHookCommandDraft(preset.command);
                              setHookNoteDraft(preset.note);
                            }}
                          >
                            <span>{preset.label}</span>
                          </button>
                        ))}
                      </div>
                    </div>
                  )}

                  <div className="rsh-field-grid">
                    <label className="rsh-field">
                      <span className="rsh-label">触发阶段 (Event)</span>
                      <select
                        className="rsh-select"
                        value={hookEventDraft}
                        onChange={(e) => setHookEventDraft(e.target.value as LifecycleHookEvent)}
                      >
                        <option value="PreToolUse">PreToolUse（工具调用前）</option>
                        <option value="PostToolUse">PostToolUse（工具调用后）</option>
                        <option value="OnTurnComplete">OnTurnComplete（轮次完成后）</option>
                      </select>
                    </label>

                    <div className="rsh-field">
                      <span className="rsh-label">作用范围</span>
                      <div className="ks-segmented" role="radiogroup" aria-label="Hook 作用范围">
                        <button
                          type="button"
                          role="radio"
                          aria-checked={hookScopeDraft === 'global'}
                          className={`ks-seg-btn ${hookScopeDraft === 'global' ? 'active' : ''}`}
                          onClick={() => setHookScopeDraft('global')}
                        >
                          全局生效
                        </button>
                        <button
                          type="button"
                          role="radio"
                          aria-checked={hookScopeDraft === 'workspace'}
                          className={`ks-seg-btn ${hookScopeDraft === 'workspace' ? 'active' : ''}`}
                          onClick={() => setHookScopeDraft('workspace')}
                          disabled={!repoId}
                        >
                          仅当前仓库
                        </button>
                      </div>
                    </div>
                  </div>

                  <div className="rsh-field-grid">
                    <label className="rsh-field">
                      <span className="rsh-label">名称（可选）</span>
                      <input
                        className="rsh-input"
                        value={hookNameDraft}
                        onChange={(e) => setHookNameDraft(e.target.value)}
                        placeholder="例如：代码变更后运行类型检查"
                        {...formIme.compositionProps}
                      />
                    </label>

                    <label className="rsh-field">
                      <span className="rsh-label">工具匹配器 (Matcher)</span>
                      <input
                        className="rsh-input mono"
                        value={hookMatcherDraft}
                        onChange={(e) => setHookMatcherDraft(e.target.value)}
                        placeholder="* 或 write_file|bash"
                        {...formIme.compositionProps}
                      />
                    </label>
                  </div>

                  <label className="rsh-field">
                    <span className="rsh-label">执行命令 (Shell Command)</span>
                    <input
                      required
                      className="rsh-input mono"
                      value={hookCommandDraft}
                      onChange={(e) => setHookCommandDraft(e.target.value)}
                      placeholder="例如：pnpm tsc --noEmit"
                      {...formIme.compositionProps}
                    />
                  </label>

                  <label className="rsh-field">
                    <span className="rsh-label">备注（可选）</span>
                    <input
                      className="rsh-input"
                      value={hookNoteDraft}
                      onChange={(e) => setHookNoteDraft(e.target.value)}
                      placeholder="说明此 Hook 的用途或预期耗时"
                      {...formIme.compositionProps}
                    />
                  </label>

                  <div className="rsh-form-foot">
                    <div>
                      {!creatingHook && selectedHookId && (
                        confirmDeleteHookId === selectedHookId ? (
                          <div className="rsh-form-foot-actions">
                            <button
                              type="button"
                              className="btn danger-solid sm"
                              onClick={() => void handleDeleteHook(selectedHookId)}
                            >
                              确认删除
                            </button>
                            <button
                              type="button"
                              className="btn ghost sm"
                              onClick={() => setConfirmDeleteHookId(null)}
                            >
                              取消
                            </button>
                          </div>
                        ) : (
                          <button
                            type="button"
                            className="btn ghost sm"
                            onClick={() => setConfirmDeleteHookId(selectedHookId)}
                          >
                            <Trash size={12} strokeWidth={1.7} trigger="none" />
                            <span>删除 Hook</span>
                          </button>
                        )
                      )}
                    </div>

                    <div className="rsh-form-foot-actions">
                      {creatingHook && (
                        <button
                          type="button"
                          className="btn ghost sm"
                          onClick={() => setCreatingHook(false)}
                        >
                          取消
                        </button>
                      )}
                      <button
                        type="submit"
                        className="btn primary sm"
                        disabled={!hookCommandDraft.trim() || savingHook}
                      >
                        <Save size={12} strokeWidth={1.7} trigger="none" />
                        <span>{savingHook ? '保存中…' : '保存 Hook (⌘S)'}</span>
                      </button>
                    </div>
                  </div>
                </form>
              )}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
