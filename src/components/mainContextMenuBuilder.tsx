import React from 'react';
import {
  ArrowLeft,
  ArrowRight,
  ClipboardPaste,
  Code,
  Command,
  Copy,
  Download,
  Eraser,
  ExternalLink,
  Eye,
  FileCode,
  FileDiff,
  FolderOpen,
  Forward,
  GitFork,
  Image as ImageIcon,
  Inspect,
  MessageSquare,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRightClose,
  PanelRightOpen,
  Paperclip,
  Pencil,
  Quote,
  RotateCcw,
  RotateCw,
  Scissors,
  Search,
  Sliders,
  Sparkles,
  SquarePen,
  Terminal,
  Wrench,
} from 'lucide-react';
import { sanitizeAssistantDisplayText } from '../lib/assistantSanitize';
import type { StageTab, StreamItem, TurnCheckpointRecord } from '../types/ipc';
import type { MainView } from './Sidebar';
import {
  replaceEditableSelection,
  selectAllInEditable,
  type ContextMenuEntry,
  type MainContextMenuSnapshot,
} from './MainContextMenu';

export interface MainContextMenuBuilderContext {
  snapshot: MainContextMenuSnapshot;
  mainView: MainView;
  modKey: '⌘' | 'Ctrl';
  isDesktop: boolean;
  sideCollapsed: boolean;
  stageOpen: boolean;
  isCurrentThreadBusy: boolean;
  stream: readonly StreamItem[];
  activeRepoPath: string | null;
  defaultEditor: string;
  canGoBack: boolean;
  canGoForward: boolean;
  checkpointsByTurnId: ReadonlyMap<string, TurnCheckpointRecord>;
  copyText: (text: string, toastMsg?: string) => Promise<void>;
  readClipboardText: () => Promise<string>;
  onQuoteToComposer: (text: string, codeLang?: string) => void;
  onFillComposer: (text: string) => void;
  onClearComposer: () => void;
  onPickLocalFiles: () => void;
  onPickLocalImages: () => void;
  onSendStarterPrompt: (prompt: string, title: string) => void;
  onRefreshStarters: () => void;
  onOpenExternalUrl: (url: string) => void;
  onOpenLocalFile: (path: string) => void;
  onOpenPathInEditor: (path: string) => void;
  onRetryTurn: (turnId: string) => void;
  onEditResendTurn: (turnId: string, text: string) => void;
  onForkTurn: (turnId: string) => void;
  onRestoreCheckpoint: (checkpointId: string) => void;
  onPasteToTerminal: (sessionKey: string) => Promise<void>;
  onClearTerminal: (sessionKey: string) => void;
  onStartNewChat: () => void;
  onBackToChat: () => void;
  onOpenCmdPalette: () => void;
  onOpenGlobalSearch: () => void;
  onExportActiveThread: () => void;
  onCompactContext: () => void;
  onOpenDelegate: () => void;
  onOpenHandoff: () => void;
  onNavigateHistory: (dir: 'back' | 'forward') => void;
  onToggleSidebar: () => void;
  onToggleRightStage: () => void;
  onOpenRightTab: (tab: StageTab) => void;
  onOpenShortcuts: () => void;
  onOpenSettings: () => void;
  onReloadWindow: () => void;
  onToggleDevtools: () => void;
}

function fmtShortcut(modKey: '⌘' | 'Ctrl', key: string, shift = false, alt = false): string {
  if (modKey === '⌘') {
    return `⌘${alt ? '⌥' : ''}${shift ? '⇧' : ''}${key}`;
  }
  return `Ctrl+${alt ? 'Alt+' : ''}${shift ? 'Shift+' : ''}${key}`;
}

export function buildMainContextMenuEntries(
  ctx: MainContextMenuBuilderContext,
): ContextMenuEntry[] {
  const { snapshot, modKey, isDesktop } = ctx;
  const entries: ContextMenuEntry[] = [];
  const iconProps = { size: 13.5, strokeWidth: 1.65, trigger: 'none' as const };

  const sc = {
    cut: fmtShortcut(modKey, 'X'),
    copy: fmtShortcut(modKey, 'C'),
    paste: fmtShortcut(modKey, 'V'),
    selectAll: fmtShortcut(modKey, 'A'),
    newChat: fmtShortcut(modKey, 'N'),
    cmd: fmtShortcut(modKey, 'K'),
    search: fmtShortcut(modKey, 'F', true),
    sidebar: fmtShortcut(modKey, 'B'),
    diff: fmtShortcut(modKey, 'D', true),
    files: fmtShortcut(modKey, 'E', true),
    pty: fmtShortcut(modKey, 'J'),
    back: fmtShortcut(modKey, '['),
    forward: fmtShortcut(modKey, ']'),
    shortcuts: fmtShortcut(modKey, '/'),
    settings: fmtShortcut(modKey, ','),
    devtools: modKey === '⌘' ? '⌘⌥I' : 'Ctrl+Shift+I',
  };

  // 1. Live Interactive Terminal (xterm.js)
  if (snapshot.terminal) {
    const { sessionKey, selectedText } = snapshot.terminal;
    entries.push(
      {
        kind: 'action',
        id: 'term-copy',
        label: '复制选中内容',
        icon: <Copy {...iconProps} />,
        shortcut: sc.copy,
        disabled: !selectedText,
        onSelect: () => ctx.copyText(selectedText, '已复制终端选中内容'),
      },
      {
        kind: 'action',
        id: 'term-paste',
        label: '粘贴到终端',
        icon: <ClipboardPaste {...iconProps} />,
        shortcut: sc.paste,
        onSelect: () => ctx.onPasteToTerminal(sessionKey),
      },
      { kind: 'separator', id: 'term-sep-1' },
      {
        kind: 'action',
        id: 'term-clear',
        label: '清空终端',
        icon: <Eraser {...iconProps} />,
        onSelect: () => ctx.onClearTerminal(sessionKey),
      },
    );
    if (isDesktop) {
      entries.push(
        { kind: 'separator', id: 'term-sep-dev' },
        {
          kind: 'action',
          id: 'term-devtools',
          label: '开发者工具',
          icon: <Inspect {...iconProps} />,
          shortcut: sc.devtools,
          onSelect: ctx.onToggleDevtools,
        },
      );
    }
    return entries;
  }

  // 2. Editable Input / Textarea / Composer
  if (snapshot.editable) {
    const ed = snapshot.editable;
    const hasSelection = ed.selectedText.length > 0;
    entries.push(
      {
        kind: 'action',
        id: 'edit-cut',
        label: '剪切',
        icon: <Scissors {...iconProps} />,
        shortcut: sc.cut,
        disabled: ed.isReadOnly || !hasSelection,
        onSelect: async () => {
          if (!hasSelection || ed.isReadOnly) return;
          await ctx.copyText(ed.selectedText);
          replaceEditableSelection(ed, '');
        },
      },
      {
        kind: 'action',
        id: 'edit-copy',
        label: '复制',
        icon: <Copy {...iconProps} />,
        shortcut: sc.copy,
        disabled: !hasSelection,
        onSelect: () => ctx.copyText(ed.selectedText),
      },
      {
        kind: 'action',
        id: 'edit-paste',
        label: '粘贴',
        icon: <ClipboardPaste {...iconProps} />,
        shortcut: sc.paste,
        disabled: ed.isReadOnly,
        onSelect: async () => {
          if (ed.isReadOnly) return;
          const clip = await ctx.readClipboardText();
          if (clip) {
            replaceEditableSelection(ed, clip);
          }
        },
      },
      { kind: 'separator', id: 'edit-sep-1' },
      {
        kind: 'action',
        id: 'edit-select-all',
        label: '全选',
        icon: <Code {...iconProps} />,
        shortcut: sc.selectAll,
        disabled: !ed.hasValue,
        onSelect: () => selectAllInEditable(ed),
      },
    );

    if (ed.isComposer) {
      entries.push(
        { kind: 'separator', id: 'composer-sep-1' },
        {
          kind: 'action',
          id: 'composer-attach-file',
          label: '附加文件…',
          icon: <Paperclip {...iconProps} />,
          onSelect: ctx.onPickLocalFiles,
        },
        {
          kind: 'action',
          id: 'composer-attach-image',
          label: '附加图片…',
          icon: <ImageIcon {...iconProps} />,
          onSelect: ctx.onPickLocalImages,
        },
      );
      if (ed.hasValue) {
        entries.push(
          { kind: 'separator', id: 'composer-sep-clear' },
          {
            kind: 'action',
            id: 'composer-clear',
            label: '清空输入框',
            icon: <Eraser {...iconProps} />,
            danger: true,
            onSelect: ctx.onClearComposer,
          },
        );
      }
    }

    if (isDesktop) {
      entries.push(
        { kind: 'separator', id: 'edit-sep-dev' },
        {
          kind: 'action',
          id: 'edit-devtools',
          label: '开发者工具',
          icon: <Inspect {...iconProps} />,
          shortcut: sc.devtools,
          onSelect: ctx.onToggleDevtools,
        },
      );
    }

    return entries;
  }

  // 3. Rich Targeted Content (Selection / Links / Files / Code Blocks / Starters / Chat Turns)
  const hasSelection = snapshot.selectedText.trim().length > 0;
  const matchedTurn = snapshot.turn
    ? ctx.stream.find((item) => item.id === snapshot.turn?.turnId) ?? null
    : null;
  const isRichTarget = Boolean(
    hasSelection ||
      snapshot.linkUrl ||
      snapshot.filePath ||
      snapshot.codeBlock ||
      snapshot.starter ||
      matchedTurn,
  );

  if (isRichTarget) {
    if (hasSelection) {
      entries.push(
        {
          kind: 'action',
          id: 'sel-copy',
          label: '复制',
          icon: <Copy {...iconProps} />,
          shortcut: sc.copy,
          onSelect: () => ctx.copyText(snapshot.selectedText, '已复制选中文本'),
        },
        {
          kind: 'action',
          id: 'sel-quote',
          label: '引用到输入框',
          icon: <Quote {...iconProps} />,
          onSelect: () => ctx.onQuoteToComposer(snapshot.selectedText),
        },
      );
    }

    if (snapshot.linkUrl) {
      const url = snapshot.linkUrl;
      entries.push(
        { kind: 'separator', id: 'link-sep' },
        {
          kind: 'action',
          id: 'link-open-external',
          label: '在系统浏览器中打开',
          icon: <ExternalLink {...iconProps} />,
          onSelect: () => ctx.onOpenExternalUrl(url),
        },
        {
          kind: 'action',
          id: 'link-copy',
          label: '复制链接地址',
          icon: <Copy {...iconProps} />,
          onSelect: () => ctx.copyText(url, '已复制链接地址'),
        },
      );
    }

    if (snapshot.filePath) {
      const fp = snapshot.filePath;
      entries.push(
        { kind: 'separator', id: 'file-sep' },
        {
          kind: 'action',
          id: 'file-preview',
          label: '在右侧栏预览文件',
          icon: <Eye {...iconProps} />,
          onSelect: () => ctx.onOpenLocalFile(fp),
        },
      );
      if (isDesktop) {
        entries.push({
          kind: 'action',
          id: 'file-open-editor',
          label: `在 ${ctx.defaultEditor || '编辑器'} 中打开`,
          icon: <ExternalLink {...iconProps} />,
          onSelect: () => ctx.onOpenPathInEditor(fp),
        });
      }
      entries.push({
        kind: 'action',
        id: 'file-copy-path',
        label: '复制文件路径',
        icon: <Copy {...iconProps} />,
        onSelect: () => ctx.copyText(fp, '已复制文件路径'),
      });
    }

    if (snapshot.codeBlock) {
      const { lang, code } = snapshot.codeBlock;
      entries.push(
        { kind: 'separator', id: 'code-sep' },
        {
          kind: 'action',
          id: 'code-copy',
          label: lang ? `复制 ${lang} 代码` : '复制代码块',
          icon: <Copy {...iconProps} />,
          onSelect: () => ctx.copyText(code, '已复制代码块'),
        },
        {
          kind: 'action',
          id: 'code-quote',
          label: '引用代码到输入框',
          icon: <Code {...iconProps} />,
          onSelect: () => ctx.onQuoteToComposer(code, lang || 'text'),
        },
      );
    }

    if (snapshot.starter) {
      const { prompt, title } = snapshot.starter;
      const effectiveText = prompt || title;
      entries.push(
        { kind: 'separator', id: 'starter-sep' },
        {
          kind: 'action',
          id: 'starter-send',
          label: '直接发送此建议',
          icon: <Sparkles {...iconProps} />,
          disabled: !effectiveText,
          onSelect: () => ctx.onSendStarterPrompt(effectiveText, title),
        },
        {
          kind: 'action',
          id: 'starter-fill',
          label: '填入输入框编辑',
          icon: <Pencil {...iconProps} />,
          disabled: !effectiveText,
          onSelect: () => ctx.onFillComposer(effectiveText),
        },
        {
          kind: 'action',
          id: 'starter-copy',
          label: '复制建议内容',
          icon: <Copy {...iconProps} />,
          disabled: !effectiveText,
          onSelect: () => ctx.copyText(effectiveText, '已复制建议内容'),
        },
      );
      if (snapshot.hasStarterRefresh) {
        entries.push({
          kind: 'action',
          id: 'starter-refresh',
          label: '换一批建议',
          icon: <RotateCw {...iconProps} />,
          onSelect: ctx.onRefreshStarters,
        });
      }
    }

    if (matchedTurn && snapshot.turn) {
      const rawTurnText =
        'text' in matchedTurn && typeof matchedTurn.text === 'string' ? matchedTurn.text : '';
      const turnText =
        matchedTurn.type === 'assistant'
          ? sanitizeAssistantDisplayText(rawTurnText)
          : rawTurnText;
      const hasTurnText = turnText.trim().length > 0;
      entries.push({ kind: 'separator', id: 'turn-sep' });

      if (snapshot.turn.role === 'assistant') {
        if (hasTurnText) {
          entries.push({
            kind: 'action',
            id: 'turn-copy-assistant',
            label: '复制整条回复',
            icon: <Copy {...iconProps} />,
            onSelect: () => ctx.copyText(turnText, '已复制回复内容'),
          });
          if (!hasSelection) {
            entries.push({
              kind: 'action',
              id: 'turn-quote-assistant',
              label: '引用回复到输入框',
              icon: <Quote {...iconProps} />,
              onSelect: () => ctx.onQuoteToComposer(turnText),
            });
          }
        }
        entries.push(
          {
            kind: 'action',
            id: 'turn-retry',
            label: '重新生成回复',
            icon: <RotateCcw {...iconProps} />,
            disabled: ctx.isCurrentThreadBusy,
            onSelect: () => ctx.onRetryTurn(matchedTurn.id),
          },
          {
            kind: 'action',
            id: 'turn-fork-assistant',
            label: '从此轮分叉新对话',
            icon: <GitFork {...iconProps} />,
            disabled: ctx.isCurrentThreadBusy,
            onSelect: () => ctx.onForkTurn(matchedTurn.id),
          },
        );
      } else if (snapshot.turn.role === 'user') {
        const ckpt = ctx.checkpointsByTurnId.get(matchedTurn.id);
        if (turnText) {
          entries.push(
            {
              kind: 'action',
              id: 'turn-copy-user',
              label: '复制消息内容',
              icon: <Copy {...iconProps} />,
              onSelect: () => ctx.copyText(turnText, '已复制消息内容'),
            },
            {
              kind: 'action',
              id: 'turn-edit-resend',
              label: '编辑并重新发送',
              icon: <Pencil {...iconProps} />,
              disabled: ctx.isCurrentThreadBusy,
              onSelect: () => ctx.onEditResendTurn(matchedTurn.id, turnText),
            },
          );
        }
        entries.push({
          kind: 'action',
          id: 'turn-fork-user',
          label: '从此轮分叉新对话',
          icon: <GitFork {...iconProps} />,
          disabled: ctx.isCurrentThreadBusy,
          onSelect: () => ctx.onForkTurn(matchedTurn.id),
        });
        if (ckpt) {
          entries.push({
            kind: 'action',
            id: 'turn-restore-ckpt',
            label: '回退代码到此轮前',
            icon: <RotateCcw {...iconProps} />,
            disabled: ctx.isCurrentThreadBusy,
            onSelect: () => ctx.onRestoreCheckpoint(ckpt.checkpointId),
          });
        }
      }
    }

    if (isDesktop) {
      entries.push(
        { kind: 'separator', id: 'rich-sep-dev' },
        {
          kind: 'action',
          id: 'rich-devtools',
          label: '开发者工具',
          icon: <Inspect {...iconProps} />,
          shortcut: sc.devtools,
          onSelect: ctx.onToggleDevtools,
        },
      );
    }

    return entries;
  }

  // 4. General Main Interface Canvas (Chat View vs Non-Chat Views)
  if (ctx.mainView === 'chat') {
    const hasMessages = ctx.stream.length > 0;
    entries.push(
      {
        kind: 'action',
        id: 'canvas-new-chat',
        label: '新建对话',
        icon: <SquarePen {...iconProps} />,
        shortcut: sc.newChat,
        onSelect: ctx.onStartNewChat,
      },
      {
        kind: 'action',
        id: 'canvas-cmd',
        label: '命令面板…',
        icon: <Command {...iconProps} />,
        shortcut: sc.cmd,
        onSelect: ctx.onOpenCmdPalette,
      },
      {
        kind: 'action',
        id: 'canvas-search',
        label: '全局搜索消息…',
        icon: <Search {...iconProps} />,
        shortcut: sc.search,
        onSelect: ctx.onOpenGlobalSearch,
      },
    );

    if (!hasMessages && snapshot.hasStarterRefresh) {
      entries.push({
        kind: 'action',
        id: 'canvas-refresh-starters',
        label: '换一批建议',
        icon: <RotateCw {...iconProps} />,
        onSelect: ctx.onRefreshStarters,
      });
    }

    if (hasMessages) {
      entries.push(
        { kind: 'separator', id: 'canvas-sep-thread' },
        {
          kind: 'action',
          id: 'canvas-delegate',
          label: '委派子任务…',
          icon: <GitFork {...iconProps} />,
          onSelect: ctx.onOpenDelegate,
        },
        {
          kind: 'action',
          id: 'canvas-handoff',
          label: '交接到新线程…',
          icon: <Forward {...iconProps} />,
          onSelect: ctx.onOpenHandoff,
        },
        {
          kind: 'action',
          id: 'canvas-compact',
          label: '压缩上下文 (/compact)',
          icon: <Sparkles {...iconProps} />,
          disabled: ctx.isCurrentThreadBusy,
          onSelect: ctx.onCompactContext,
        },
        {
          kind: 'action',
          id: 'canvas-export',
          label: '导出当前对话 (Markdown)',
          icon: <Download {...iconProps} />,
          onSelect: ctx.onExportActiveThread,
        },
      );
    }

    if (ctx.canGoBack || ctx.canGoForward) {
      entries.push(
        { kind: 'separator', id: 'canvas-sep-history' },
        {
          kind: 'action',
          id: 'canvas-back',
          label: '返回上一会话',
          icon: <ArrowLeft {...iconProps} />,
          shortcut: sc.back,
          disabled: !ctx.canGoBack,
          onSelect: () => ctx.onNavigateHistory('back'),
        },
        {
          kind: 'action',
          id: 'canvas-forward',
          label: '前进下一会话',
          icon: <ArrowRight {...iconProps} />,
          shortcut: sc.forward,
          disabled: !ctx.canGoForward,
          onSelect: () => ctx.onNavigateHistory('forward'),
        },
      );
    }

    entries.push(
      { kind: 'separator', id: 'canvas-sep-panels' },
      {
        kind: 'action',
        id: 'canvas-toggle-side',
        label: ctx.sideCollapsed ? '展开侧栏' : '收拢侧栏',
        icon: ctx.sideCollapsed ? (
          <PanelLeftOpen {...iconProps} />
        ) : (
          <PanelLeftClose {...iconProps} />
        ),
        shortcut: sc.sidebar,
        onSelect: ctx.onToggleSidebar,
      },
      {
        kind: 'action',
        id: 'canvas-toggle-stage',
        label: ctx.stageOpen ? '收拢右栏' : '展开右栏',
        icon: ctx.stageOpen ? (
          <PanelRightClose {...iconProps} />
        ) : (
          <PanelRightOpen {...iconProps} />
        ),
        onSelect: ctx.onToggleRightStage,
      },
      {
        kind: 'action',
        id: 'canvas-open-diff',
        label: '代码变更 (Diff)',
        icon: <FileDiff {...iconProps} />,
        shortcut: sc.diff,
        onSelect: () => ctx.onOpenRightTab('review'),
      },
      {
        kind: 'action',
        id: 'canvas-open-files',
        label: '文件浏览器',
        icon: <FileCode {...iconProps} />,
        shortcut: sc.files,
        onSelect: () => ctx.onOpenRightTab('file'),
      },
      {
        kind: 'action',
        id: 'canvas-open-pty',
        label: '开发者终端',
        icon: <Terminal {...iconProps} />,
        shortcut: sc.pty,
        onSelect: () => ctx.onOpenRightTab('pty'),
      },
    );

    if (ctx.activeRepoPath && isDesktop) {
      const repoPath = ctx.activeRepoPath;
      entries.push({
        kind: 'action',
        id: 'canvas-open-editor',
        label: `在 ${ctx.defaultEditor || '编辑器'} 中打开项目`,
        icon: <FolderOpen {...iconProps} />,
        onSelect: () => ctx.onOpenPathInEditor(repoPath),
      });
    }
  } else {
    entries.push(
      {
        kind: 'action',
        id: 'view-back-chat',
        label: '返回对话',
        icon: <MessageSquare {...iconProps} />,
        onSelect: ctx.onBackToChat,
      },
      {
        kind: 'action',
        id: 'view-new-chat',
        label: '新建对话',
        icon: <SquarePen {...iconProps} />,
        shortcut: sc.newChat,
        onSelect: ctx.onStartNewChat,
      },
      {
        kind: 'action',
        id: 'view-cmd',
        label: '命令面板…',
        icon: <Command {...iconProps} />,
        shortcut: sc.cmd,
        onSelect: ctx.onOpenCmdPalette,
      },
      {
        kind: 'action',
        id: 'view-search',
        label: '全局搜索消息…',
        icon: <Search {...iconProps} />,
        shortcut: sc.search,
        onSelect: ctx.onOpenGlobalSearch,
      },
    );

    if (ctx.mainView !== 'settings') {
      entries.push(
        { kind: 'separator', id: 'view-sep-side' },
        {
          kind: 'action',
          id: 'view-toggle-side',
          label: ctx.sideCollapsed ? '展开侧栏' : '收拢侧栏',
          icon: ctx.sideCollapsed ? (
            <PanelLeftOpen {...iconProps} />
          ) : (
            <PanelLeftClose {...iconProps} />
          ),
          shortcut: sc.sidebar,
          onSelect: ctx.onToggleSidebar,
        },
      );
    }
  }

  // System & Diagnostics Footer (keeps Reload & DevTools cleanly accessible without WKWebView fallback)
  entries.push(
    { kind: 'separator', id: 'sys-sep-1' },
    {
      kind: 'action',
      id: 'sys-shortcuts',
      label: '快捷键速查',
      icon: <Wrench {...iconProps} />,
      shortcut: sc.shortcuts,
      onSelect: ctx.onOpenShortcuts,
    },
  );
  if (ctx.mainView !== 'settings') {
    entries.push({
      kind: 'action',
      id: 'sys-settings',
      label: '应用设置…',
      icon: <Sliders {...iconProps} />,
      shortcut: sc.settings,
      onSelect: ctx.onOpenSettings,
    });
  }
  entries.push(
    { kind: 'separator', id: 'sys-sep-2' },
    {
      kind: 'action',
      id: 'sys-reload',
      label: '重新加载界面',
      icon: <RotateCw {...iconProps} />,
      onSelect: ctx.onReloadWindow,
    },
  );
  if (isDesktop) {
    entries.push({
      kind: 'action',
      id: 'sys-devtools',
      label: '开发者工具',
      icon: <Inspect {...iconProps} />,
      shortcut: sc.devtools,
      onSelect: ctx.onToggleDevtools,
    });
  }

  return entries;
}
