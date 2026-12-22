import React, { useEffect, useState } from 'react';
import {
  Check,
  ChevronDown,
  Copy,
  FileCode,
  Folder,
  Terminal,
} from 'kubai-icons-react/line';
import type { AppSettings, RuntimeDiagnostics } from '../../types/ipc';
import {
  matchesSearchQuery,
  useExtSettings,
  type TerminalShellPref,
} from './extSettings';
import { SettingsDisclosure } from './SettingsDisclosure';

export interface GeneralSectionProps {
  settings: AppSettings;
  diagnostics: RuntimeDiagnostics | null;
  searchQuery?: string;
  onUpdateSettings?: (next: AppSettings, toast?: string) => void | Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

export function GeneralSection({
  settings,
  diagnostics,
  searchQuery = '',
  onUpdateSettings,
  onNotify,
}: GeneralSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [workspaceDraft, setWorkspaceDraft] = useState(() => ext.defaultWorkspaceDir);

  useEffect(() => {
    setWorkspaceDraft(ext.defaultWorkspaceDir);
  }, [ext.defaultWorkspaceDir]);

  const configPath = diagnostics?.configPath || settings.configPath || '~/.keel/config.toml';
  const dataDir = diagnostics?.dataDir || settings.dataDir || '~/.keel';

  const copyPath = (value: string, label: string) => {
    navigator.clipboard?.writeText(value).catch(() => {});
    onNotify?.(`已复制${label}`, 'emerald');
  };

  const handleSaveWorkspaceDir = (e: React.FormEvent) => {
    e.preventDefault();
    const cleaned = workspaceDraft.trim() || '~/code';
    setWorkspaceDraft(cleaned);
    updateExt({ defaultWorkspaceDir: cleaned });
    onNotify?.(`默认工作区目录已设为 ${cleaned}`, 'emerald');
  };

  const inputMatch = matchesSearchQuery(
    searchQuery,
    'ime 中文 输入法 enter 防误触 输入 交互 排队 队列 忙碌 steer 注入 追问',
  );
  const envMatch = matchesSearchQuery(
    searchQuery,
    '工作区 目录 workspace 终端 shell zsh bash fish pwsh',
  );
  const pathMatch = matchesSearchQuery(
    searchQuery,
    'config.toml data dir 配置文件 数据目录 路径 本地存储',
  );

  return (
    <div className="ks-stack">
      {/* 1. Input Experience */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">输入与交互</h3>
            <p className="ks-section-sub">针对中文与东亚输入法的键盘交互保护</p>
          </div>
        </div>

        <div className={`ks-card ${inputMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <span className="ks-row-label">CJK 中文输入法 Enter 防误触保护</span>
                <span className="ks-count-pill ok">默认开启</span>
              </div>
              <span className="ks-row-desc">
                拼音 / 五笔 / 日文 IME 选词期间按 Enter 仅确认候选字，绝不误发未完成的对话或表单。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.cjkImeEnterGuard}
              aria-label="CJK 输入法 Enter 防误触保护"
              className={`ks-switch ${ext.cjkImeEnterGuard ? 'on' : ''}`}
              onClick={() => updateExt({ cjkImeEnterGuard: !ext.cjkImeEnterGuard })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <span className="ks-row-label">忙碌时默认排队</span>
                <span className="ks-count-pill ok">默认开启</span>
              </div>
              <span className="ks-row-desc">
                智能体回复期间按 Enter 将追问加入待发队列；对支持中途注入的引擎（如 AGY），关闭此项可默认直接注入，或随时按 Cmd/Ctrl+Enter 临时反转。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={settings.queueFollowUpsWhileBusy !== false}
              aria-label="忙碌时默认排队"
              className={`ks-switch ${settings.queueFollowUpsWhileBusy !== false ? 'on' : ''}`}
              onClick={() => {
                const nextVal = settings.queueFollowUpsWhileBusy === false;
                void onUpdateSettings?.(
                  { ...settings, queueFollowUpsWhileBusy: nextVal },
                  nextVal ? '忙碌时已设为默认排队' : '忙碌时已设为支持引擎默认中途注入',
                );
              }}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>
        </div>
      </section>

      {/* 2. Default Workspace & Built-in Terminal Shell */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">工作区与内置终端</h3>
            <p className="ks-section-sub">新建项目默认目录与右栏 PTY 终端启动 Shell</p>
          </div>
        </div>

        <div className={`ks-card ${envMatch ? 'search-match' : ''}`}>
          <form className="ks-row column" onSubmit={handleSaveWorkspaceDir}>
            <div className="ks-row-copy">
              <span className="ks-row-label">默认工作区根目录</span>
              <span className="ks-row-desc">
                初始化新本地项目或克隆仓库时的默认父目录。
              </span>
            </div>
            <div className="ks-inline-form">
              <input
                type="text"
                className="ks-input mono"
                value={workspaceDraft}
                onChange={(e) => setWorkspaceDraft(e.target.value)}
                placeholder="~/code"
                aria-label="默认工作区根目录"
              />
              <button type="submit" className="btn secondary sm">
                <Check size={13} strokeWidth={1.7} trigger="none" />
                <span>保存目录</span>
              </button>
            </div>
          </form>

          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <Terminal size={15} strokeWidth={1.6} trigger="none" />
              </span>
              <div className="ks-row-copy">
                <span className="ks-row-label">内置终端默认 Shell</span>
                <span className="ks-row-desc">右栏交互式 PTY 终端启动时优先执行的 Shell</span>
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
                  onNotify?.('已更新默认终端 Shell 偏好', 'emerald');
                }}
              >
                <option value="system">跟随系统 ($SHELL)</option>
                <option value="/bin/zsh">/bin/zsh</option>
                <option value="/bin/bash">/bin/bash</option>
                <option value="fish">fish</option>
                <option value="pwsh">PowerShell (pwsh)</option>
              </select>
              <span className="ks-native-select-chev" aria-hidden="true">
                <ChevronDown size={13} strokeWidth={1.6} trigger="none" />
              </span>
            </div>
          </div>
        </div>
      </section>

      {/* 3. Local Config & Data Directory (collapsed disclosure) */}
      <SettingsDisclosure
        title="本地配置与数据目录"
        subtitle="查看或复制 config.toml 与 KEEL_DATA_DIR 路径"
        forceOpen={pathMatch}
        highlighted={pathMatch}
      >
        <div className="ks-card">
          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <FileCode size={15} strokeWidth={1.6} trigger="none" />
              </span>
              <div className="ks-row-copy">
                <span className="ks-row-label">配置文件</span>
                <span className="ks-engine-cmd" title={configPath}>
                  {configPath}
                </span>
              </div>
            </div>
            <button
              type="button"
              className="btn ghost xs"
              onClick={() => copyPath(configPath, '配置文件路径')}
            >
              <Copy size={12} strokeWidth={1.6} trigger="none" />
              <span>复制</span>
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <Folder size={15} strokeWidth={1.6} trigger="none" />
              </span>
              <div className="ks-row-copy">
                <span className="ks-row-label">数据目录 (KEEL_DATA_DIR)</span>
                <span className="ks-engine-cmd" title={dataDir}>
                  {dataDir}
                </span>
              </div>
            </div>
            <button
              type="button"
              className="btn ghost xs"
              onClick={() => copyPath(dataDir, '数据目录路径')}
            >
              <Copy size={12} strokeWidth={1.6} trigger="none" />
              <span>复制</span>
            </button>
          </div>
        </div>
      </SettingsDisclosure>
    </div>
  );
}
