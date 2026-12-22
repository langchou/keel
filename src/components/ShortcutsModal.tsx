import { useEffect, useMemo, useRef, useState } from 'react';
import {
  Compass,
  FileCode,
  Keyboard,
  MessageSquare,
  Search,
  ShieldAlert,
  X,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../lib/ime';
import { detectModKey } from '../lib/window';
import { DialogShell } from './motion/Overlays';

export type ShortcutCategoryId = 'nav' | 'chat' | 'files' | 'mesh';

export interface ShortcutEntry {
  id: string;
  label: string;
  desc?: string;
  keys: string[];
  keywords: string;
  danger?: boolean;
}

export interface ShortcutCategory {
  id: ShortcutCategoryId;
  title: string;
  items: ShortcutEntry[];
}

export interface ShortcutsModalProps {
  open: boolean;
  onClose: () => void;
  modKey?: '⌘' | 'Ctrl';
}

function makeCombo(modKey: '⌘' | 'Ctrl', opts: { shift?: boolean; key: string }): string[] {
  const isMac = modKey === '⌘';
  const parts: string[] = [isMac ? '⌘' : 'Ctrl'];
  if (opts.shift) {
    parts.push(isMac ? '⇧' : 'Shift');
  }
  if (opts.key === 'Enter') {
    parts.push(isMac ? '↵' : 'Enter');
  } else {
    parts.push(opts.key);
  }
  return parts;
}

export function buildShortcutCategories(modKey: '⌘' | 'Ctrl'): ShortcutCategory[] {
  return [
    {
      id: 'nav',
      title: '导航与面板',
      items: [
        {
          id: 'cmd-palette',
          label: '命令面板',
          desc: '模糊搜索命令、线程、主题与引擎',
          keys: makeCombo(modKey, { key: 'K' }),
          keywords: 'command palette 命令 面板 搜索 k',
        },
        {
          id: 'toggle-sidebar',
          label: '展开 / 收拢侧栏',
          keys: makeCombo(modKey, { key: 'B' }),
          keywords: 'sidebar 侧栏 导航 b',
        },
        {
          id: 'toggle-terminal',
          label: '切换开发者终端',
          keys: makeCombo(modKey, { key: 'J' }),
          keywords: 'terminal pty shell 终端 j',
        },
        {
          id: 'open-diff',
          label: '代码变更评审 (Diff)',
          keys: makeCombo(modKey, { shift: true, key: 'D' }),
          keywords: 'diff review git 变更 评审 d',
        },
        {
          id: 'open-files',
          label: '工作区文件浏览器',
          keys: makeCombo(modKey, { shift: true, key: 'E' }),
          keywords: 'files explorer tree 文件 目录 e',
        },
        {
          id: 'workspace-code-search',
          label: '工作区代码全文搜索',
          desc: 'ripgrep / 内置检索并跳转精确行号',
          keys: makeCombo(modKey, { shift: true, key: 'G' }),
          keywords: 'code search ripgrep grep 代码 搜索 全文 g',
        },
        {
          id: 'global-search',
          label: '全局消息检索',
          desc: '跨线程 FTS5 全文查找',
          keys: makeCombo(modKey, { shift: true, key: 'F' }),
          keywords: 'search fts5 find 全局 搜索 检索 f',
        },
        {
          id: 'open-settings',
          label: '打开应用设置',
          keys: makeCombo(modKey, { key: ',' }),
          keywords: 'settings preferences 设置 偏好 ,',
        },
        {
          id: 'open-shortcuts',
          label: '快捷键速查表',
          keys: makeCombo(modKey, { key: '/' }),
          keywords: 'shortcuts help keys 快捷键 帮助 /',
        },
      ],
    },
    {
      id: 'chat',
      title: '对话与会话',
      items: [
        {
          id: 'new-global-chat',
          label: '新建自由空间对话',
          keys: makeCombo(modKey, { key: 'N' }),
          keywords: 'new chat thread 新建 对话 n',
        },
        {
          id: 'new-repo-chat',
          label: '在当前项目新建对话',
          keys: makeCombo(modKey, { shift: true, key: 'N' }),
          keywords: 'new repo project thread 项目 新建 对话 n',
        },
        {
          id: 'prev-thread',
          label: '上一条对话线程',
          keys: makeCombo(modKey, { key: '[' }),
          keywords: 'previous thread 上一条 切换 [',
        },
        {
          id: 'next-thread',
          label: '下一条对话线程',
          keys: makeCombo(modKey, { key: ']' }),
          keywords: 'next thread 下一条 切换 ]',
        },
        {
          id: 'send-or-steer',
          label: '立即发送 / 打断插入',
          desc: '运行时立刻打断并插入当前指令',
          keys: makeCombo(modKey, { key: 'Enter' }),
          keywords: 'send steer interrupt 发送 打断 enter',
        },
        {
          id: 'stop-turn',
          label: '停止当前智能体执行',
          keys: makeCombo(modKey, { key: '.' }),
          keywords: 'stop cancel abort 停止 中止 .',
        },
      ],
    },
    {
      id: 'files',
      title: '文件与终端',
      items: [
        {
          id: 'find-in-panel',
          label: '文件 / 终端内查找',
          desc: '在当前预览文件或 PTY 输出内检索',
          keys: makeCombo(modKey, { key: 'F' }),
          keywords: 'find search file terminal 查找 文件 终端 f',
        },
        {
          id: 'save-file',
          label: '保存当前编辑文件',
          desc: '保存文件编辑器或 Rules/Skills 改动',
          keys: makeCombo(modKey, { key: 'S' }),
          keywords: 'save write file rule 保存 编辑 s',
        },
      ],
    },
    {
      id: 'mesh',
      title: '网格与安全',
      items: [
        {
          id: 'emergency-kill',
          label: '远控紧急熔断',
          desc: '立即撤销全部远控授权、断开视口并释放按键',
          keys: makeCombo(modKey, { shift: true, key: 'Esc' }),
          keywords: 'emergency kill mesh remote desktop guard 远控 紧急 熔断 断开 安全 esc',
          danger: true,
        },
      ],
    },
  ];
}

function CategoryIcon({ id }: { id: ShortcutCategoryId }) {
  switch (id) {
    case 'nav':
      return <Compass size={13} strokeWidth={1.65} color="var(--ink-secondary)" trigger="none" />;
    case 'chat':
      return <MessageSquare size={13} strokeWidth={1.65} color="var(--ink-secondary)" trigger="none" />;
    case 'files':
      return <FileCode size={13} strokeWidth={1.65} color="var(--ink-secondary)" trigger="none" />;
    case 'mesh':
      return <ShieldAlert size={13} strokeWidth={1.65} color="var(--danger-ink)" trigger="none" />;
  }
}

/* ── Scoped Orca-Caliber Styles (@layer components) ── */
const SHORTCUTS_MODAL_CSS = `
@layer components {
  .sc-modal {
    display: flex;
    flex-direction: column;
    max-height: min(80vh, 660px);
  }

  .sc-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 12px 14px 12px 16px;
    border-bottom: 1px solid var(--line-soft);
    background: var(--surface-elevated);
  }

  .sc-head-left {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .sc-head-title {
    font-size: var(--t-ui);
    font-weight: 600;
    color: var(--ink-primary);
  }

  .sc-platform-pill {
    height: 20px;
    padding: 0 7px;
    border-radius: var(--r-pill);
    background: var(--surface-recessed);
    box-shadow: inset 0 0 0 1px var(--line-soft);
    font-family: var(--font-mono);
    font-size: 10.5px;
    color: var(--ink-muted);
    display: inline-flex;
    align-items: center;
  }

  .sc-filter-bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 14px;
    border-bottom: 1px solid var(--line-soft);
    background: var(--surface-panel);
  }

  .sc-filter-input {
    flex: 1;
    min-width: 0;
    border: none;
    outline: none;
    background: transparent;
    font-size: var(--t-small);
    color: var(--ink-primary);
  }

  .sc-filter-input::placeholder {
    color: var(--ink-muted);
  }

  .sc-body {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 14px 16px 16px;
    background: var(--surface-elevated);
  }

  .sc-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 12px;
    align-items: start;
  }

  @media (max-width: 600px) {
    .sc-grid {
      grid-template-columns: 1fr;
    }
  }

  .sc-group {
    border-radius: var(--r-panel);
    background: var(--surface-panel);
    box-shadow: inset 0 0 0 1px var(--line-soft);
    overflow: hidden;
  }

  .sc-group.danger-group {
    box-shadow: inset 0 0 0 1px var(--danger-border);
  }

  .sc-group-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    padding: 8px 11px;
    border-bottom: 1px solid var(--line-soft);
    background: var(--surface-recessed);
  }

  .sc-group-title {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--t-small);
    font-weight: 600;
    color: var(--ink-primary);
  }

  .sc-group-count {
    font-family: var(--font-mono);
    font-size: 10.5px;
    color: var(--ink-muted);
    font-variant-numeric: tabular-nums;
  }

  .sc-rows {
    display: flex;
    flex-direction: column;
  }

  .sc-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 11px;
  }

  .sc-row + .sc-row {
    border-top: 1px solid var(--line-soft);
  }

  .sc-row.danger {
    background: var(--danger-bg);
  }

  .sc-row-copy {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .sc-row-label {
    font-size: var(--t-small);
    font-weight: 500;
    color: var(--ink-primary);
    line-height: 1.35;
  }

  .sc-row.danger .sc-row-label {
    color: var(--danger-ink);
  }

  .sc-row-desc {
    font-size: var(--t-meta);
    color: var(--ink-muted);
    line-height: 1.35;
  }

  .sc-keys {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    flex-shrink: 0;
  }

  .sc-keycap {
    min-width: 22px;
    height: 22px;
    padding: 0 6px;
    border-radius: 5px;
    background: var(--surface-elevated);
    box-shadow: inset 0 -1px 0 var(--line-mid), 0 0 0 1px var(--line-soft);
    font-family: var(--font-mono);
    font-size: 11px;
    font-weight: 500;
    color: var(--ink-primary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    font-variant-numeric: tabular-nums;
    user-select: none;
  }

  .sc-row.danger .sc-keycap {
    background: var(--surface-panel);
    box-shadow: inset 0 -1px 0 var(--danger-border), 0 0 0 1px var(--danger-border);
    color: var(--danger-ink);
  }

  .sc-empty {
    padding: 32px 16px;
    text-align: center;
    font-size: var(--t-small);
    color: var(--ink-muted);
  }

  .sc-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 16px;
    border-top: 1px solid var(--line-soft);
    background: var(--surface-panel);
    font-size: var(--t-meta);
    color: var(--ink-muted);
  }

  .sc-foot-hint {
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }

  .sc-mini-cap {
    min-width: 18px;
    height: 18px;
    padding: 0 5px;
    border-radius: 4px;
    background: var(--surface-elevated);
    box-shadow: inset 0 -1px 0 var(--line-mid), 0 0 0 1px var(--line-soft);
    font-family: var(--font-mono);
    font-size: 10px;
    color: var(--ink-secondary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
}
`;

export function ShortcutsModal({
  open,
  onClose,
  modKey,
}: ShortcutsModalProps) {
  const resolvedModKey = modKey ?? detectModKey();
  const isMac = resolvedModKey === '⌘';
  const [filter, setFilter] = useState('');
  const ime = useImeGuard();
  const filterRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!open) {
      setFilter('');
      return;
    }
    const raf = requestAnimationFrame(() => {
      filterRef.current?.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(raf);
  }, [open]);

  const categories = useMemo(
    () => buildShortcutCategories(resolvedModKey),
    [resolvedModKey],
  );

  const filteredCategories = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return categories;
    const tokens = q.split(/\s+/).filter(Boolean);
    return categories
      .map((cat) => ({
        ...cat,
        items: cat.items.filter((item) => {
          const hay = `${cat.title} ${item.label} ${item.desc ?? ''} ${item.keys.join(' ')} ${item.keywords}`.toLowerCase();
          return tokens.every((t) => hay.includes(t));
        }),
      }))
      .filter((cat) => cat.items.length > 0);
  }, [categories, filter]);

  const toggleShortcutLabel = isMac ? '⌘/' : 'Ctrl+/';

  return (
    <DialogShell
      open={open}
      onClose={onClose}
      width={660}
      ariaLabel="快捷键速查"
      className="sc-modal"
    >
      <style>{SHORTCUTS_MODAL_CSS}</style>

      <div className="sc-head">
        <div className="sc-head-left">
          <Keyboard size={16} strokeWidth={1.65} color="var(--ink-secondary)" trigger="none" />
          <span className="sc-head-title">快捷键速查</span>
          <span className="sc-platform-pill">
            {isMac ? 'macOS · ⌘' : 'Windows / Linux · Ctrl'}
          </span>
        </div>
        <button
          type="button"
          className="icon-btn action-icon"
          onClick={onClose}
          aria-label="关闭快捷键速查"
        >
          <X size={16} strokeWidth={1.6} />
        </button>
      </div>

      <div className="sc-filter-bar">
        <Search size={13} strokeWidth={1.65} color="var(--ink-muted)" trigger="none" />
        <input
          ref={filterRef}
          className="sc-filter-input"
          value={filter}
          {...ime.compositionProps}
          onKeyDown={(e) => {
            ime.handleImeKeyDown(e);
          }}
          onChange={(e) => setFilter(e.target.value)}
          placeholder="筛选快捷键或功能（如 Diff、终端、熔断）…"
          aria-label="筛选快捷键"
        />
        {filter && (
          <button
            type="button"
            className="icon-btn action-icon"
            style={{ width: 20, height: 20 }}
            onClick={() => setFilter('')}
            aria-label="清空筛选"
          >
            <X size={12} strokeWidth={1.8} trigger="none" />
          </button>
        )}
      </div>

      <div className="sc-body">
        {filteredCategories.length === 0 ? (
          <div className="sc-empty">未找到匹配「{filter.trim()}」的快捷键</div>
        ) : (
          <div className="sc-grid">
            {filteredCategories.map((cat) => (
              <section
                key={cat.id}
                className={`sc-group ${cat.id === 'mesh' ? 'danger-group' : ''}`}
                aria-label={cat.title}
              >
                <div className="sc-group-head">
                  <span className="sc-group-title">
                    <CategoryIcon id={cat.id} />
                    <span>{cat.title}</span>
                  </span>
                  <span className="sc-group-count">{cat.items.length}</span>
                </div>
                <div className="sc-rows">
                  {cat.items.map((item) => (
                    <div
                      key={item.id}
                      className={`sc-row ${item.danger ? 'danger' : ''}`}
                    >
                      <div className="sc-row-copy">
                        <span className="sc-row-label">{item.label}</span>
                        {item.desc && <span className="sc-row-desc">{item.desc}</span>}
                      </div>
                      <span className="sc-keys" aria-label={item.keys.join(' + ')}>
                        {item.keys.map((k, i) => (
                          <kbd key={`${item.id}-k-${i}`} className="sc-keycap">
                            {k}
                          </kbd>
                        ))}
                      </span>
                    </div>
                  ))}
                </div>
              </section>
            ))}
          </div>
        )}
      </div>

      <div className="sc-foot">
        <span className="sc-foot-hint">
          <span>在任意界面按</span>
          <span className="sc-mini-cap">{toggleShortcutLabel}</span>
          <span>随时呼出速查表</span>
        </span>
        <span className="sc-foot-hint">
          <span className="sc-mini-cap">Esc</span>
          <span>关闭</span>
        </span>
      </div>
    </DialogShell>
  );
}
