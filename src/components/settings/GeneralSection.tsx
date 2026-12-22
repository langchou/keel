import React, { useEffect, useState } from 'react';
import {
  Bell,
  Check,
  ChevronDown,
  CircleAlert,
  CircleCheck,
  Coffee,
  Copy,
  FileCode,
  Folder,
  LoaderCircle,
  Moon,
  Send,
  Sun,
  Terminal,
} from 'lucide-react';
import { THEMES } from '../../data/seed';
import { useImeGuard } from '../../lib/ime';
import { ipc } from '../../lib/ipc';
import type {
  AppSettings,
  EditorId,
  PushWebhookTestResult,
  RuntimeDiagnostics,
  ThemeId,
} from '../../types/ipc';
import {
  matchesSearchQuery,
  useExtSettings,
  type TerminalShellPref,
} from './extSettings';
import { ADVANCED_SEARCH_HAYSTACKS } from './settingsRoutes';
import { SettingsDisclosure } from './SettingsDisclosure';

export interface GeneralSectionProps {
  settings: AppSettings;
  diagnostics: RuntimeDiagnostics | null;
  searchQuery?: string;
  forceOpenAdvanced?: boolean;
  onUpdateSettings: (next: AppSettings, toastMsg?: string) => Promise<void>;
  desktopNotificationsEnabled?: boolean;
  onToggleDesktopNotifications?: (enabled: boolean) => void | Promise<void>;
  keepAwakeWhileRunning?: boolean;
  onToggleKeepAwake?: (enabled: boolean) => void | Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

const EDITOR_OPTIONS: ReadonlyArray<{ id: EditorId; label: string }> = [
  { id: 'Zed', label: 'Zed' },
  { id: 'Cursor', label: 'Cursor' },
  { id: 'VS Code', label: 'VS Code' },
];

export function GeneralSection({
  settings,
  diagnostics,
  searchQuery = '',
  forceOpenAdvanced = false,
  onUpdateSettings,
  desktopNotificationsEnabled,
  onToggleDesktopNotifications,
  keepAwakeWhileRunning,
  onToggleKeepAwake,
  onNotify,
}: GeneralSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [pushUrlDraft, setPushUrlDraft] = useState(() => settings.pushWebhookUrl ?? '');
  const [savingPush, setSavingPush] = useState(false);
  const [testingPush, setTestingPush] = useState(false);
  const [pushTestResult, setPushTestResult] = useState<PushWebhookTestResult | null>(null);
  const pushIme = useImeGuard();

  useEffect(() => {
    setPushUrlDraft(settings.pushWebhookUrl ?? '');
  }, [settings.pushWebhookUrl]);

  const activeTheme = THEMES.find((t) => t.id === settings.theme) ?? THEMES[0];
  const isLight = activeTheme.id === 'geist';
  const currentEditor: EditorId =
    settings.defaultEditor === 'Cursor' || settings.defaultEditor === 'VS Code'
      ? settings.defaultEditor
      : 'Zed';

  const notificationsOn = desktopNotificationsEnabled ?? ext.desktopNotificationsEnabled;
  const keepAwakeOn = keepAwakeWhileRunning ?? ext.keepAwakeWhileRunning;

  const configPath = diagnostics?.configPath || settings.configPath || '~/.keel/config.toml';
  const dataDir = diagnostics?.dataDir || settings.dataDir || '~/.keel';

  const savedPushUrl = (settings.pushWebhookUrl ?? '').trim();
  const normalizedPushDraft = pushUrlDraft.trim();
  const pushDirty = normalizedPushDraft !== savedPushUrl;

  const copyPath = (value: string, label: string) => {
    navigator.clipboard?.writeText(value).catch(() => {});
    onNotify?.(`已复制${label}`, 'emerald');
  };

  const handleToggleNotifications = () => {
    const next = !notificationsOn;
    if (onToggleDesktopNotifications) {
      void onToggleDesktopNotifications(next);
    } else {
      updateExt({ desktopNotificationsEnabled: next });
    }
    onNotify?.(next ? '已开启后台系统通知' : '已关闭后台系统通知', 'emerald');
  };

  const handleToggleKeepAwake = () => {
    const next = !keepAwakeOn;
    if (onToggleKeepAwake) {
      void onToggleKeepAwake(next);
    } else {
      updateExt({ keepAwakeWhileRunning: next });
      void ipc.desktopSetKeepAwake(next).catch(() => {});
    }
    onNotify?.(next ? '已开启运行时防休眠' : '已关闭运行时防休眠', 'emerald');
  };

  const handleSavePushWebhook = async (e?: React.FormEvent) => {
    e?.preventDefault();
    if (pushIme.isComposingOrRecent()) return;
    if (normalizedPushDraft && !/^https?:\/\/\S+/i.test(normalizedPushDraft)) {
      const msg = '请输入以 http:// 或 https:// 开头的有效推送地址';
      setPushTestResult({ ok: false, message: msg });
      onNotify?.(msg, 'amber');
      return;
    }
    setSavingPush(true);
    setPushTestResult(null);
    try {
      await onUpdateSettings(
        { ...settings, pushWebhookUrl: normalizedPushDraft || null },
        normalizedPushDraft ? '已保存手机推送地址' : '已关闭手机推送提醒',
      );
    } finally {
      setSavingPush(false);
    }
  };

  const handleTestPushWebhook = async () => {
    const targetUrl = normalizedPushDraft;
    if (!targetUrl) return;
    setTestingPush(true);
    setPushTestResult(null);
    try {
      const res = await ipc.updaterTestPushWebhook(targetUrl);
      setPushTestResult(res);
      onNotify?.(res.message, res.ok ? 'emerald' : 'amber');
    } catch (err) {
      const msg = String(err).replace(/^Error:\s*/, '');
      setPushTestResult({ ok: false, message: msg });
      onNotify?.(`测试推送失败：${msg}`, 'amber');
    } finally {
      setTestingPush(false);
    }
  };

  const workspaceCardMatch = matchesSearchQuery(
    searchQuery,
    '外观 主题 theme geist linear vesper flexoki 浅色 深色 紧凑 密度 density 编辑器 editor zed cursor vscode 终端 shell zsh bash fish pwsh',
  );
  const interactionCardMatch = matchesSearchQuery(
    searchQuery,
    '忙碌 排队 queue steer 注入 追问 通知 notification 提醒 审批 后台 休眠 sleep keep awake 电源',
  );
  const advancedMatch = matchesSearchQuery(searchQuery, ADVANCED_SEARCH_HAYSTACKS.generalAdvanced);

  return (
    <div className="ks-stack">
      {/* Card 1: Appearance & Workspace (4 first-screen controls) */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">外观与工作台</h3>
              <span className="ks-count-pill">
                {isLight ? (
                  <Sun size={11} strokeWidth={1.6} />
                ) : (
                  <Moon size={11} strokeWidth={1.6} />
                )}
                <span>{activeTheme.name}</span>
              </span>
            </div>
          </div>
        </div>

        <div className={`ks-card ${workspaceCardMatch ? 'search-match' : ''}`}>
          {/* 1. Theme selector (compact 4-card row) */}
          <div className="ks-row column">
            <div className="ks-row-copy">
              <span className="ks-row-label">界面主题</span>
              <span className="ks-row-desc">切换浅色与深色桌面配色，立即同步全局面板。</span>
            </div>
            <div className="ks-theme-compact-grid" role="radiogroup" aria-label="界面主题">
              {THEMES.map((t) => {
                const active = settings.theme === t.id;
                return (
                  <button
                    key={t.id}
                    type="button"
                    role="radio"
                    aria-checked={active}
                    className={`ks-theme-compact-card ${active ? 'active' : ''}`}
                    onClick={() =>
                      void onUpdateSettings(
                        { ...settings, theme: t.id as ThemeId },
                        `已切换至 ${t.name}`,
                      )
                    }
                  >
                    <span
                      className="ks-theme-swatch"
                      style={{ background: t.canvasBg, borderColor: t.accentColor }}
                      aria-hidden="true"
                    >
                      <span
                        className="ks-theme-swatch-panel"
                        style={{ background: t.panelBg }}
                      />
                      <span
                        className="ks-theme-swatch-dot"
                        style={{ background: t.accentColor }}
                      />
                    </span>
                    <span className="ks-theme-compact-meta">
                      <span className="ks-theme-compact-name">{t.name}</span>
                      <span className="ks-theme-compact-mode">
                        {t.id === 'geist' ? '浅色' : '深色'}
                      </span>
                    </span>
                    {active && (
                      <span className="ks-theme-compact-check" aria-hidden="true">
                        <Check size={12} strokeWidth={2} />
                      </span>
                    )}
                  </button>
                );
              })}
            </div>
          </div>

          {/* 2. Compact density */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">紧凑界面密度</span>
              <span className="ks-row-desc">收窄侧栏与卡片间距，分屏时同屏显示更多内容。</span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.compactDensity}
              aria-label="紧凑界面密度"
              className={`ks-switch ${ext.compactDensity ? 'on' : ''}`}
              onClick={() => {
                const next = !ext.compactDensity;
                updateExt({ compactDensity: next });
                onNotify?.(next ? '已切换至紧凑密度' : '已恢复标准密度', 'emerald');
              }}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          {/* 3. Default external editor (wired to AppSettings.defaultEditor) */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">默认外部编辑器</span>
              <span className="ks-row-desc">右键「在编辑器中打开」项目时默认调用的应用。</span>
            </div>
            <div className="ks-segmented" role="radiogroup" aria-label="默认外部编辑器">
              {EDITOR_OPTIONS.map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={currentEditor === opt.id}
                  className={`ks-seg-btn ${currentEditor === opt.id ? 'active' : ''}`}
                  onClick={() => {
                    if (currentEditor === opt.id) return;
                    void onUpdateSettings(
                      { ...settings, defaultEditor: opt.id },
                      `默认外部编辑器已设为 ${opt.label}`,
                    );
                  }}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>

          {/* 4. Built-in terminal shell */}
          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <Terminal size={15} strokeWidth={1.6} />
              </span>
              <div className="ks-row-copy">
                <span className="ks-row-label">内置终端 Shell</span>
                <span className="ks-row-desc">右栏交互终端启动时默认使用的 Shell。</span>
              </div>
            </div>
            <div className="ks-select-wrap">
              <select
                className="ks-native-select"
                aria-label="内置终端默认 Shell"
                value={ext.terminalShell}
                onChange={(e) => {
                  const val = e.target.value as TerminalShellPref;
                  updateExt({ terminalShell: val });
                  onNotify?.('已更新默认终端 Shell', 'emerald');
                }}
              >
                <option value="system">跟随系统 ($SHELL)</option>
                <option value="/bin/zsh">/bin/zsh</option>
                <option value="/bin/bash">/bin/bash</option>
                <option value="fish">fish</option>
                <option value="pwsh">PowerShell (pwsh)</option>
              </select>
              <span className="ks-native-select-chev" aria-hidden="true">
                <ChevronDown size={13} strokeWidth={1.6} />
              </span>
            </div>
          </div>
        </div>
      </section>

      {/* Card 2: Chat Input & Background Reminders (3 first-screen controls) */}
      <section className="ks-section" id="ks-anchor-notifications">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">对话输入与后台提醒</h3>
          </div>
        </div>

        <div className={`ks-card ${interactionCardMatch ? 'search-match' : ''}`}>
          {/* 5. Queue follow-ups while busy */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">忙碌时默认排队</span>
              <span className="ks-row-desc">回复期间按 Enter 入队，按修饰键可单次中途注入。</span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={settings.queueFollowUpsWhileBusy !== false}
              aria-label="忙碌时默认排队"
              className={`ks-switch ${settings.queueFollowUpsWhileBusy !== false ? 'on' : ''}`}
              onClick={() => {
                const nextVal = settings.queueFollowUpsWhileBusy === false;
                void onUpdateSettings(
                  { ...settings, queueFollowUpsWhileBusy: nextVal },
                  nextVal ? '忙碌时已设为默认排队' : '忙碌时已设为支持引擎默认注入',
                );
              }}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          {/* 6. Desktop notifications */}
          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <Bell size={15} strokeWidth={1.6} />
              </span>
              <div className="ks-row-copy">
                <span className="ks-row-label">后台任务与审批通知</span>
                <span className="ks-row-desc">应用在后台时，任务完成、异常或待审批即发通知。</span>
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={notificationsOn}
              aria-label="后台任务与审批通知"
              className={`ks-switch ${notificationsOn ? 'on' : ''}`}
              onClick={handleToggleNotifications}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          {/* 7. Keep awake while running */}
          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <Coffee size={15} strokeWidth={1.6} />
              </span>
              <div className="ks-row-copy">
                <span className="ks-row-label">运行时防止系统休眠</span>
                <span className="ks-row-desc">本地任务执行期间保持系统唤醒，结束后自动释放。</span>
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={keepAwakeOn}
              aria-label="运行时防止系统休眠"
              className={`ks-switch ${keepAwakeOn ? 'on' : ''}`}
              onClick={handleToggleKeepAwake}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>
        </div>
      </section>

      {/* Bottom Disclosure: Advanced (Push Webhook & Local Directories) */}
      <SettingsDisclosure
        id="ks-anchor-general-advanced"
        title="高级：手机盲推通知与本地目录"
        subtitle="Bark / Webhook 推送地址与配置文件路径"
        badge={savedPushUrl ? <span className="ks-count-pill ok">已配推送</span> : undefined}
        forceOpen={forceOpenAdvanced || advancedMatch || pushDirty}
        highlighted={advancedMatch}
      >
        <div className="ks-card">
          <form className="ks-row column" onSubmit={(e) => void handleSavePushWebhook(e)}>
            <div className="ks-row-copy">
              <span className="ks-row-label">手机推送 URL（Bark / Webhook）</span>
              <span className="ks-row-desc">仅发送标题与深链盲推，留空保存可关闭。</span>
            </div>
            <div className="ks-inline-form">
              <input
                type="url"
                className="ks-input mono"
                value={pushUrlDraft}
                {...pushIme.compositionProps}
                onKeyDown={pushIme.handleImeKeyDown}
                onChange={(e) => {
                  setPushUrlDraft(e.target.value);
                  setPushTestResult(null);
                }}
                placeholder="https://api.day.app/<key> 或自定义 Webhook URL"
                aria-label="移动端盲推通知地址"
              />
              <button
                type="submit"
                className="btn primary sm"
                disabled={savingPush || !pushDirty}
              >
                {savingPush ? (
                  <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" />
                ) : (
                  <Check size={13} strokeWidth={1.7} />
                )}
                <span>{savingPush ? '保存中…' : '保存'}</span>
              </button>
              <button
                type="button"
                className="btn secondary sm"
                disabled={testingPush || !normalizedPushDraft}
                onClick={() => void handleTestPushWebhook()}
              >
                {testingPush ? (
                  <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" />
                ) : (
                  <Send size={13} strokeWidth={1.6} />
                )}
                <span>{testingPush ? '发送中…' : '测试'}</span>
              </button>
            </div>
            {pushTestResult && (
              <div className={`remote-push-feedback ${pushTestResult.ok ? 'ok' : 'warn'}`}>
                {pushTestResult.ok ? (
                  <CircleCheck size={13} strokeWidth={1.7} />
                ) : (
                  <CircleAlert size={13} strokeWidth={1.7} />
                )}
                <span>{pushTestResult.message}</span>
              </div>
            )}
          </form>

          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <Folder size={15} strokeWidth={1.6} />
              </span>
              <div className="ks-row-copy">
                <span className="ks-row-label">本地数据与配置目录</span>
                <span className="ks-engine-cmd" title={`${dataDir} (${configPath})`}>
                  {dataDir}
                </span>
              </div>
            </div>
            <div className="ks-row-control">
              <button
                type="button"
                className="btn ghost xs"
                onClick={() => copyPath(dataDir, '数据目录路径')}
              >
                <Copy size={12} strokeWidth={1.6} />
                <span>复制目录</span>
              </button>
              <button
                type="button"
                className="btn ghost xs"
                onClick={() => copyPath(configPath, '配置文件路径')}
              >
                <FileCode size={12} strokeWidth={1.6} />
                <span>复制配置</span>
              </button>
            </div>
          </div>
        </div>
      </SettingsDisclosure>
    </div>
  );
}
