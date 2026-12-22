import React, { useMemo } from 'react';
import {
  ArrowUpRight,
  Blocks,
  BotMessageSquare,
  ExternalLink,
  FolderOpen,
  FolderPlus,
  Laptop,
  LoaderCircle,
  Lock,
  LogOut,
  MessageSquare,
  Plus,
  RotateCw,
  Server,
  ShieldCheck,
  Sliders,
  Smartphone,
  User,
  Waypoints,
} from 'kubai-icons-react/line';
import { m } from 'motion/react';
import { GLOBAL_SPACE_ID } from '../data/seed';
import { openExternalUrl } from '../lib/ipc';
import { NEW_MSG_ENTER } from '../lib/motion';
import type {
  AccountStateSnapshot,
  EngineId,
  MeshStatusSnapshot,
  ProjectRun,
  RepoWorkspace,
  SharedBotRecord,
  ThreadFlagsRecord,
} from '../types/ipc';
import { KeelDinoAvatar } from './KeelDinoAvatar';
import { KeelMascotSvg } from './KeelMascotPet';
import { EngineLogo, VendorLogo } from './VendorLogo';
import { isNativeMascotBot } from '../lib/mascotIpc';

export interface HomeViewProps {
  account: AccountStateSnapshot | null;
  accountBusy?: boolean;
  projects: ProjectRun[];
  repos: RepoWorkspace[];
  bots: SharedBotRecord[];
  runningBotIds?: ReadonlySet<string>;
  meshStatus: MeshStatusSnapshot | null;
  threadFlags?: Record<string, ThreadFlagsRecord>;
  onStartNewChat: (repoOverride?: string) => void;
  onSwitchProject: (targetId: string, targetRepo?: string) => void;
  onOpenRepoModal: () => void;
  onOpenMesh: () => void;
  onOpenBots: () => void;
  onOpenBotChat?: (bot: SharedBotRecord) => void;
  onOpenExtensions: () => void;
  onOpenSettings: () => void;
  onOpenAccountSettings: () => void;
  onOpenAccountModal: () => void;
  onStartGoogleLogin: () => Promise<void> | void;
  onCancelGoogleLogin: () => Promise<void> | void;
  onSyncMeshDevices: () => Promise<void> | void;
  onLogout: () => Promise<void> | void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

function getTimeGreeting(): string {
  const hour = new Date().getHours();
  if (hour < 6) return '夜深了';
  if (hour < 12) return '上午好';
  if (hour < 14) return '中午好';
  if (hour < 18) return '下午好';
  return '晚上好';
}

function getInitial(name?: string | null, email?: string | null): string {
  const source = name?.trim() || email?.trim() || 'K';
  return source.charAt(0).toUpperCase();
}

function resolveThreadEngine(p: ProjectRun): EngineId | null {
  if (p.acpEngine) return p.acpEngine;
  if (p.delegatedEngine) return p.delegatedEngine;
  for (let i = p.stream.length - 1; i >= 0; i -= 1) {
    const item = p.stream[i];
    if (item.type === 'assistant' && item.engine) {
      return item.engine;
    }
  }
  return null;
}

function formatQuietTime(raw?: string | null): string | null {
  const clean = raw?.trim();
  if (!clean) return null;
  if (/^\d{4}-\d{2}-\d{2}/.test(clean)) {
    const ts = Date.parse(clean);
    if (!Number.isNaN(ts)) {
      const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
      if (diffSec < 60) return '刚刚';
      const diffMin = Math.floor(diffSec / 60);
      if (diffMin < 60) return `${diffMin} 分钟前`;
      const diffHour = Math.floor(diffMin / 60);
      if (diffHour < 24) return `${diffHour} 小时前`;
      const diffDay = Math.floor(diffHour / 24);
      if (diffDay < 30) return `${diffDay} 天前`;
      const d = new Date(ts);
      return `${d.getMonth() + 1}/${d.getDate()}`;
    }
  }
  return clean;
}

function resolveThreadTime(p: ProjectRun): string | null {
  for (let i = p.stream.length - 1; i >= 0; i -= 1) {
    const item = p.stream[i];
    if ('time' in item && item.time) {
      const formatted = formatQuietTime(item.time);
      if (formatted) return formatted;
    }
  }
  return null;
}

function isPrimaryThread(p: ProjectRun): boolean {
  return (
    p.threadSource !== 'subagent' &&
    !p.id.includes('::swarm::') &&
    !p.id.startsWith('side:')
  );
}

function deviceIcon(role?: string | null, os?: string | null) {
  const osLower = (os ?? '').toLowerCase();
  const roleLower = (role ?? '').toLowerCase();
  if (osLower.includes('ios') || osLower.includes('iphone') || roleLower === 'mobile') {
    return <Smartphone size={14} strokeWidth={1.6} trigger="none" />;
  }
  if (roleLower === 'super_node' || roleLower === 'server' || osLower.includes('linux')) {
    return <Server size={14} strokeWidth={1.6} trigger="none" />;
  }
  return <Laptop size={14} strokeWidth={1.6} trigger="none" />;
}

function botStatusLabel(status: string): { text: string; tone: 'ok' | 'warn' | 'muted' } {
  const s = status.toLowerCase();
  if (s === 'running') return { text: '运行中', tone: 'ok' };
  if (s === 'online' || s === 'active') return { text: '在线', tone: 'ok' };
  if (s === 'paused') return { text: '已暂停', tone: 'warn' };
  return { text: '待命', tone: 'muted' };
}

export function HomeView({
  account,
  accountBusy = false,
  projects,
  repos,
  bots,
  runningBotIds,
  meshStatus,
  threadFlags = {},
  onStartNewChat,
  onSwitchProject,
  onOpenRepoModal,
  onOpenMesh,
  onOpenBots,
  onOpenBotChat,
  onOpenExtensions,
  onOpenSettings,
  onOpenAccountSettings,
  onOpenAccountModal,
  onStartGoogleLogin,
  onCancelGoogleLogin,
  onSyncMeshDevices,
  onLogout,
  onNotify,
}: HomeViewProps) {
  const user = account?.authenticated ? account.user ?? null : null;
  const googleLinked = Boolean(
    account?.linkedProviders?.some((p) => p.provider.toLowerCase() === 'google'),
  );
  const portalUrl = account?.serverUrl?.trim() || 'http://127.0.0.1:8791';

  const repoNameById = useMemo(() => {
    const map = new Map<string, string>();
    for (const r of repos) map.set(r.id, r.name);
    return map;
  }, [repos]);

  const recentThreads = useMemo(() => {
    const visible = projects.filter(
      (p) =>
        isPrimaryThread(p) &&
        !threadFlags[p.id]?.archived &&
        (p.stream.length > 0 || p.id !== 'draft-welcome'),
    );
    return visible.slice(0, 6);
  }, [projects, threadFlags]);

  const threadCountByRepo = useMemo(() => {
    const counts = new Map<string, number>();
    for (const p of projects) {
      if (!isPrimaryThread(p) || threadFlags[p.id]?.archived) continue;
      counts.set(p.repo, (counts.get(p.repo) ?? 0) + 1);
    }
    return counts;
  }, [projects, threadFlags]);

  const topBots = useMemo(() => bots.slice(0, 4), [bots]);
  const accountDevices = account?.meshDevices ?? [];
  const vaultMeta = account?.recoveryVaultMeta ?? null;

  const greetingText = user
    ? `${getTimeGreeting()}，${user.displayName || user.email.split('@')[0]}`
    : '欢迎使用 Keel';

  const statusLine = useMemo(() => {
    const parts: string[] = [];
    parts.push(`${repos.length} 个项目工作区`);
    if (meshStatus?.initialized) {
      parts.push(`Personal Mesh ${meshStatus.onlineCount}/${meshStatus.totalCount} 台在线`);
    } else {
      parts.push('本地优先模式');
    }
    if (bots.length > 0) {
      parts.push(`${bots.length} 个共享 Bot`);
    }
    return parts.join(' · ');
  }, [repos.length, meshStatus, bots.length]);

  const handleOpenPortal = () => {
    void openExternalUrl(portalUrl).catch((err) => {
      onNotify?.(`打开官网主页失败：${String(err)}`, 'amber');
    });
  };

  const handleReopenOAuthUrl = () => {
    const target = account?.oauthAuthUrl;
    if (!target) return;
    void openExternalUrl(target).catch((err) => {
      onNotify?.(`打开授权链接失败：${String(err)}`, 'amber');
    });
  };

  return (
    <section className="hv-shell" aria-label="Keel 主页">
      <m.div
        className="hv-inner"
        initial={{ opacity: 0, y: 6 }}
        animate={{ opacity: 1, y: 0, transition: NEW_MSG_ENTER }}
      >
        {/* 1. Greeting & Primary Actions Header */}
        <header className="hv-hero">
          <div className="hv-hero-copy">
            <h1 className="hv-greeting">{greetingText}</h1>
            <p className="hv-subline">{statusLine}</p>
          </div>
          <div className="hv-actions">
            <button
              type="button"
              className="hv-action-btn primary"
              onClick={() => onStartNewChat(GLOBAL_SPACE_ID)}
            >
              <Plus size={14} strokeWidth={1.8} trigger="none" />
              <span>新对话</span>
            </button>
            <button type="button" className="hv-action-btn" onClick={onOpenRepoModal}>
              <FolderOpen size={14} strokeWidth={1.6} trigger="none" />
              <span>打开项目</span>
            </button>
            <button type="button" className="hv-action-btn" onClick={onOpenMesh}>
              <Waypoints size={14} strokeWidth={1.6} trigger="none" />
              <span>设备网格</span>
            </button>
            <button
              type="button"
              className="hv-action-btn"
              onClick={handleOpenPortal}
              title={`打开 ${portalUrl}`}
            >
              <ExternalLink size={14} strokeWidth={1.6} trigger="none" />
              <span>官网主页</span>
            </button>
          </div>
        </header>

        {/* 2. Account & Google OAuth Card */}
        <section className="hv-account-card" aria-label="账号与云端联动">
          {account?.oauthPending ? (
            <>
              <div className="hv-account-left">
                <span className="hv-account-icon-box" aria-hidden="true">
                  <LoaderCircle className="run-icon" size={18} strokeWidth={1.7} trigger="none" />
                </span>
                <div className="hv-account-meta">
                  <div className="hv-account-title-row">
                    <span className="hv-account-title">请在浏览器中完成 Google 授权…</span>
                    <span className="ha-pill accent">等待回调</span>
                  </div>
                  <span className="hv-account-desc">
                    完成授权后桌面端会自动接收登录态并同步设备，无需手动复制凭据。
                  </span>
                </div>
              </div>
              <div className="hv-account-right">
                {account.oauthAuthUrl && (
                  <button
                    type="button"
                    className="btn secondary sm"
                    onClick={handleReopenOAuthUrl}
                  >
                    <ExternalLink size={13} strokeWidth={1.6} trigger="none" />
                    <span>重新打开浏览器链接</span>
                  </button>
                )}
                <button
                  type="button"
                  className="btn ghost sm"
                  disabled={accountBusy}
                  onClick={() => void onCancelGoogleLogin()}
                >
                  <span>取消</span>
                </button>
              </div>
            </>
          ) : user ? (
            <>
              <div className="hv-account-left">
                <span className="ha-avatar md" aria-hidden="true">
                  {user.avatarUrl ? (
                    <img src={user.avatarUrl} alt={user.displayName} />
                  ) : (
                    getInitial(user.displayName, user.email)
                  )}
                </span>
                <div className="hv-account-meta">
                  <div className="hv-account-title-row">
                    <span className="hv-account-title">{user.displayName || user.email}</span>
                    {googleLinked && (
                      <span className="ha-pill ok">
                        <VendorLogo vendor="google" size={11} />
                        <span>Google 已关联</span>
                      </span>
                    )}
                    {account?.offlineCached && (
                      <span className="ha-pill warn">离线缓存</span>
                    )}
                  </div>
                  <span className="hv-account-desc">{user.email}</span>
                </div>
              </div>
              <div className="hv-account-right">
                <button
                  type="button"
                  className="btn secondary sm"
                  disabled={accountBusy}
                  onClick={() => void onSyncMeshDevices()}
                >
                  <RotateCw
                    size={13}
                    strokeWidth={1.6}
                    className={accountBusy ? 'run-icon' : undefined}
                    trigger="none"
                  />
                  <span>同步设备</span>
                </button>
                <button
                  type="button"
                  className="btn secondary sm"
                  onClick={onOpenAccountSettings}
                >
                  <ShieldCheck size={13} strokeWidth={1.6} trigger="none" />
                  <span>账号与安全</span>
                </button>
                <button
                  type="button"
                  className="btn ghost sm"
                  disabled={accountBusy}
                  onClick={() => void onLogout()}
                >
                  <LogOut size={13} strokeWidth={1.6} trigger="none" />
                  <span>退出登录</span>
                </button>
              </div>
            </>
          ) : (
            <>
              <div className="hv-account-left">
                <span className="hv-account-icon-box" aria-hidden="true">
                  <User size={18} strokeWidth={1.6} trigger="none" />
                </span>
                <div className="hv-account-meta">
                  <div className="hv-account-title-row">
                    <span className="hv-account-title">本地模式运行中</span>
                    <span className="ha-pill">Local-First</span>
                  </div>
                  <span className="hv-account-desc">
                    本地模式运行中 · 登录可跨设备同步账号与 Personal Mesh
                  </span>
                </div>
              </div>
              <div className="hv-account-right">
                <button
                  type="button"
                  className="ha-google-btn"
                  disabled={accountBusy}
                  onClick={() => void onStartGoogleLogin()}
                >
                  <VendorLogo vendor="google" size={16} />
                  <span>使用 Google 登录</span>
                </button>
                <button
                  type="button"
                  className="btn ghost sm"
                  onClick={onOpenAccountModal}
                >
                  <span>其他登录方式</span>
                </button>
              </div>
            </>
          )}
        </section>

        {/* 3. 2-Column Airy Bento Grid */}
        <div className="hv-grid">
          {/* Card 1: Recent Threads */}
          <section className="hv-card" aria-label="最近对话">
            <div className="hv-card-head">
              <div className="hv-card-title-wrap">
                <span className="hv-card-icon" aria-hidden="true">
                  <MessageSquare size={15} strokeWidth={1.6} trigger="none" />
                </span>
                <h2 className="hv-card-title">最近对话</h2>
              </div>
              <button
                type="button"
                className="hv-card-link"
                onClick={() => onStartNewChat(GLOBAL_SPACE_ID)}
              >
                <Plus size={12} strokeWidth={1.8} trigger="none" />
                <span>新建</span>
              </button>
            </div>

            {recentThreads.length === 0 ? (
              <div className="hv-empty">
                <span>还没有历史对话，随时开启一条新线程与智能体协作。</span>
                <button
                  type="button"
                  className="btn secondary xs"
                  onClick={() => onStartNewChat(GLOBAL_SPACE_ID)}
                >
                  <Plus size={12} strokeWidth={1.8} trigger="none" />
                  <span>开始第一条对话</span>
                </button>
              </div>
            ) : (
              <div className="hv-list">
                {recentThreads.map((t) => {
                  const eng = resolveThreadEngine(t);
                  const repoLabel =
                    t.repo === GLOBAL_SPACE_ID
                      ? '自由空间'
                      : repoNameById.get(t.repo) ?? '项目';
                  const quietTime = resolveThreadTime(t);
                  return (
                    <button
                      key={t.id}
                      type="button"
                      className="hv-row"
                      onClick={() => onSwitchProject(t.id, t.repo)}
                    >
                      <span className="hv-card-icon" aria-hidden="true">
                        {eng ? (
                          <EngineLogo engine={eng} size={15} />
                        ) : (
                          <MessageSquare size={14} strokeWidth={1.6} trigger="none" />
                        )}
                      </span>
                      <span className="hv-row-main">
                        <span className="hv-row-title">{t.slug || '未命名对话'}</span>
                      </span>
                      <span className="hv-row-tag">{repoLabel}</span>
                      {quietTime && <span className="hv-row-time">{quietTime}</span>}
                    </button>
                  );
                })}
              </div>
            )}
          </section>

          {/* Card 2: Project Workspaces */}
          <section className="hv-card" aria-label="项目工作区">
            <div className="hv-card-head">
              <div className="hv-card-title-wrap">
                <span className="hv-card-icon" aria-hidden="true">
                  <FolderOpen size={15} strokeWidth={1.6} trigger="none" />
                </span>
                <h2 className="hv-card-title">项目工作区</h2>
                {repos.length > 0 && <span className="ha-pill">{repos.length}</span>}
              </div>
              <button type="button" className="hv-card-link" onClick={onOpenRepoModal}>
                <FolderPlus size={13} strokeWidth={1.6} trigger="none" />
                <span>添加项目</span>
              </button>
            </div>

            {repos.length === 0 ? (
              <div className="hv-empty">
                <span>添加本地代码仓库后，可按项目隔离对话、查看 Diff 与运行终端。</span>
                <button
                  type="button"
                  className="btn secondary xs"
                  onClick={onOpenRepoModal}
                >
                  <FolderPlus size={12} strokeWidth={1.6} trigger="none" />
                  <span>添加本地项目</span>
                </button>
              </div>
            ) : (
              <div className="hv-list">
                {repos.slice(0, 6).map((repo) => {
                  const count = threadCountByRepo.get(repo.id) ?? 0;
                  const firstThread = projects.find(
                    (p) =>
                      p.repo === repo.id &&
                      isPrimaryThread(p) &&
                      !threadFlags[p.id]?.archived,
                  );
                  return (
                    <div key={repo.id} className="hv-row-static">
                      <button
                        type="button"
                        className="hv-row"
                        style={{ padding: 0, minHeight: 28, flex: 1 }}
                        onClick={() => {
                          if (firstThread) onSwitchProject(firstThread.id, repo.id);
                          else onStartNewChat(repo.id);
                        }}
                      >
                        <span className="hv-repo-badge" aria-hidden="true">
                          {(repo.short || repo.name.charAt(0) || 'P').slice(0, 1)}
                        </span>
                        <span className="hv-row-main">
                          <span className="hv-row-title">{repo.name}</span>
                          <span className="hv-row-sub">
                            {count} 个对话
                            {repo.defaultBranch ? ` · ${repo.defaultBranch}` : ''}
                            {repo.firewall ? ' · 记忆已隔离' : ''}
                          </span>
                        </span>
                      </button>
                      <button
                        type="button"
                        className="hv-row-cta"
                        onClick={() => onStartNewChat(repo.id)}
                      >
                        <Plus size={11} strokeWidth={2} trigger="none" />
                        <span>新对话</span>
                      </button>
                    </div>
                  );
                })}
              </div>
            )}
          </section>

          {/* Card 3: Personal Mesh & Account Devices */}
          <section className="hv-card" aria-label="Personal Mesh 与账号设备">
            <div className="hv-card-head">
              <div className="hv-card-title-wrap">
                <span className="hv-card-icon" aria-hidden="true">
                  <Waypoints size={15} strokeWidth={1.6} trigger="none" />
                </span>
                <h2 className="hv-card-title">Personal Mesh 与账号设备</h2>
              </div>
              <button type="button" className="hv-card-link" onClick={onOpenMesh}>
                <span>打开网格</span>
                <ArrowUpRight size={12} strokeWidth={1.7} trigger="none" />
              </button>
            </div>

            <div className="hv-mesh-summary">
              <div className="hv-stat-tile">
                <span className="hv-stat-label">本地设备网格</span>
                <span className="hv-stat-value">
                  {meshStatus?.initialized
                    ? `${meshStatus.onlineCount} / ${meshStatus.totalCount} 台在线`
                    : '尚未初始化'}
                </span>
              </div>
              <div className="hv-stat-tile">
                <span className="hv-stat-label">账号关联设备</span>
                <span className="hv-stat-value">
                  {user ? `${accountDevices.length} 台设备` : '未登录'}
                </span>
              </div>
            </div>

            {accountDevices.length > 0 && (
              <div className="hv-list">
                {accountDevices.slice(0, 3).map((dev) => (
                  <div key={dev.nodeId} className="hv-row-static">
                    <span className="hv-card-icon" aria-hidden="true">
                      {deviceIcon(dev.role, dev.os)}
                    </span>
                    <span className="hv-row-main">
                      <span className="hv-row-title">{dev.deviceName}</span>
                      <span className="hv-row-sub">
                        {[dev.os, dev.arch, dev.role].filter(Boolean).join(' · ')}
                      </span>
                    </span>
                    {formatQuietTime(dev.lastSeenAt) && (
                      <span className="hv-row-time">{formatQuietTime(dev.lastSeenAt)}</span>
                    )}
                  </div>
                ))}
              </div>
            )}

            <div className="hv-vault-bar">
              <div className="hv-vault-copy">
                <Lock size={14} strokeWidth={1.6} trigger="none" />
                <span>
                  {vaultMeta
                    ? `恢复保险库已备份 · ${vaultMeta.meshFingerprint}`
                    : '零知识恢复保险库尚未备份'}
                </span>
              </div>
              <button
                type="button"
                className="hv-row-cta"
                onClick={user ? onOpenAccountSettings : onOpenAccountModal}
              >
                <span>{vaultMeta ? '管理备份' : user ? '立即备份' : '登录后备份'}</span>
              </button>
            </div>
          </section>

          {/* Card 4: Shared Bots & Quick Entrances */}
          <section className="hv-card" aria-label="共享 Bot 与常用入口">
            <div className="hv-card-head">
              <div className="hv-card-title-wrap">
                <span className="hv-card-icon" aria-hidden="true">
                  <BotMessageSquare size={15} strokeWidth={1.6} trigger="none" />
                </span>
                <h2 className="hv-card-title">共享 Bot 与常用入口</h2>
              </div>
              <button type="button" className="hv-card-link" onClick={onOpenBots}>
                <span>全部 Bot</span>
                <ArrowUpRight size={12} strokeWidth={1.7} trigger="none" />
              </button>
            </div>

            {topBots.length === 0 ? (
              <div className="hv-empty">
                <span>暂无共享 Bot，可创建常驻巡检或随行协作助手。</span>
              </div>
            ) : (
              <div className="hv-list">
                {topBots.map((bot) => {
                  const isWorking =
                    Boolean(runningBotIds?.has(bot.id)) ||
                    bot.status.toLowerCase() === 'running';
                  const st = isWorking
                    ? { text: '工作中', tone: 'run' as const }
                    : botStatusLabel(bot.status);
                  return (
                    <button
                      key={bot.id}
                      type="button"
                      className={`hv-row ${isWorking ? 'is-running' : ''}`}
                      onClick={() => {
                        if (onOpenBotChat) onOpenBotChat(bot);
                        else onOpenBots();
                      }}
                    >
                      <span className="hv-card-icon" aria-hidden="true">
                        {isNativeMascotBot(bot) ? (
                          <KeelMascotSvg size={18} />
                        ) : (
                          <KeelDinoAvatar
                            seed={bot.id || bot.name}
                            size={18}
                            state={isWorking ? 'working' : 'idle'}
                          />
                        )}
                      </span>
                      <span className="hv-row-main">
                        <span className="hv-row-title">{bot.name}</span>
                        <span className="hv-row-sub">
                          {bot.handle} · {bot.hostNodeName || '本机'}
                        </span>
                      </span>
                      <span
                        className={`ha-pill ${
                          st.tone === 'run'
                            ? 'accent'
                            : st.tone === 'ok'
                              ? 'ok'
                              : st.tone === 'warn'
                                ? 'warn'
                                : ''
                        }`}
                      >
                        {isWorking && (
                          <LoaderCircle size={10} strokeWidth={2} className="run-icon" trigger="none" />
                        )}
                        <span>{st.text}</span>
                      </span>
                    </button>
                  );
                })}
              </div>
            )}

            <div className="hv-shortcuts">
              <button type="button" className="hv-shortcut-tile" onClick={onOpenBots}>
                <BotMessageSquare size={14} strokeWidth={1.6} trigger="none" />
                <span>共享 Bot</span>
              </button>
              <button type="button" className="hv-shortcut-tile" onClick={onOpenExtensions}>
                <Blocks size={14} strokeWidth={1.6} trigger="none" />
                <span>扩展接入</span>
              </button>
              <button type="button" className="hv-shortcut-tile" onClick={onOpenSettings}>
                <Sliders size={14} strokeWidth={1.6} trigger="none" />
                <span>偏好设置</span>
              </button>
            </div>
          </section>
        </div>
      </m.div>
    </section>
  );
}
