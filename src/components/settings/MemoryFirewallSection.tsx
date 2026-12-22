import React, { useCallback, useEffect, useState } from 'react';
import {
  ArrowUpRight,
  Folder,
  RotateCw,
  Shield,
  ShieldCheck,
} from 'kubai-icons-react/line';
import { ipc } from '../../lib/ipc';
import type { RepoWorkspace } from '../../types/ipc';
import { matchesSearchQuery, useExtSettings } from './extSettings';
import { SettingsDisclosure } from './SettingsDisclosure';

export interface MemoryFirewallSectionProps {
  searchQuery?: string;
  defaultExpandTiers?: boolean;
  onOpenBotSettings?: () => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

export function MemoryFirewallSection({
  searchQuery = '',
  defaultExpandTiers = false,
  onOpenBotSettings,
  onNotify,
}: MemoryFirewallSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [repos, setRepos] = useState<RepoWorkspace[]>([]);
  const [loadingRepos, setLoadingRepos] = useState(false);
  const [togglingRepoId, setTogglingRepoId] = useState<string | null>(null);

  const loadRepos = useCallback(async () => {
    setLoadingRepos(true);
    try {
      const list = await ipc.listRepos();
      setRepos(list);
    } catch {
      // ignore
    } finally {
      setLoadingRepos(false);
    }
  }, []);

  useEffect(() => {
    void loadRepos();
  }, [loadRepos]);

  const handleToggleRepoFirewall = async (repo: RepoWorkspace) => {
    const nextFw = !repo.firewall;
    setTogglingRepoId(repo.id);
    try {
      const updated = await ipc.setRepoFirewall(repo.id, nextFw);
      setRepos((prev) => prev.map((r) => (r.id === updated.id ? updated : r)));
      onNotify?.(
        nextFw
          ? `已为「${repo.name}」开启仓库防火墙（禁止跨项目记忆与远端借算）`
          : `已解除「${repo.name}」仓库防火墙`,
        nextFw ? 'emerald' : 'amber',
      );
    } catch (err) {
      onNotify?.(`更新仓库防火墙失败：${String(err)}`, 'amber');
    } finally {
      setTogglingRepoId(null);
    }
  };

  const tiersMatch = matchesSearchQuery(searchQuery, 'l1 l2 l3 记忆 注入 memory injection tier');
  const guardMatch = matchesSearchQuery(searchQuery, '跨项目 隔离 脱敏 密钥 secret redact guard');
  const fwMatch = matchesSearchQuery(searchQuery, '防火墙 firewall 仓库 repo 借算 隔离', ...repos.map((r) => r.name));

  const protectedCount = repos.filter((r) => r.firewall).length;

  const enabledTiersCount = [ext.injectL1, ext.injectL2, ext.injectL3].filter(Boolean).length;

  return (
    <div className="ks-stack">
      {/* 1. Core Memory Safety & Per-Repo Firewall */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">记忆隔离与项目防火墙</h3>
              <span className="ks-count-pill">
                {protectedCount}/{repos.length} 仓库已保护
              </span>
            </div>
            <p className="ks-section-sub">
              防止跨仓库上下文串流、写入前自动脱敏密钥，并为敏感仓库开启防火墙
            </p>
          </div>
          <div className="ks-row-control">
            {onOpenBotSettings && (
              <button type="button" className="ks-action-link" onClick={onOpenBotSettings}>
                <span>Bot 私有记忆</span>
                <ArrowUpRight size={12} strokeWidth={1.6} trigger="none" />
              </button>
            )}
            <button
              type="button"
              className="ks-action-link"
              disabled={loadingRepos}
              onClick={() => void loadRepos()}
            >
              <RotateCw size={13} strokeWidth={1.6} className={loadingRepos ? 'run-icon' : undefined} trigger="none" />
              <span>刷新</span>
            </button>
          </div>
        </div>

        <div className={`ks-card ${guardMatch || fwMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">跨项目记忆隔离护栏</span>
              <span className="ks-row-desc">
                禁止将某一仓库的 L3 细节记忆携带到其他仓库会话，防止项目代码串流。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.crossProjectIsolationGuard}
              aria-label="跨项目记忆隔离护栏"
              className={`ks-switch ${ext.crossProjectIsolationGuard ? 'on' : ''}`}
              onClick={() => updateExt({ crossProjectIsolationGuard: !ext.crossProjectIsolationGuard })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">记忆写入前自动脱敏密钥</span>
              <span className="ks-row-desc">
                持久化任何记忆前自动擦除 API Key、JWT、私钥与内网凭据模式。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.autoRedactSecretsInMemory}
              aria-label="记忆写入前自动脱敏密钥"
              className={`ks-switch ${ext.autoRedactSecretsInMemory ? 'on' : ''}`}
              onClick={() => updateExt({ autoRedactSecretsInMemory: !ext.autoRedactSecretsInMemory })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          {repos.map((repo) => {
            const guarded = Boolean(repo.firewall);
            const busy = togglingRepoId === repo.id;
            return (
              <div className="ks-row" key={repo.id}>
                <div className="ks-engine-head-left">
                  <span className="ks-engine-tile">
                    {guarded ? (
                      <ShieldCheck size={15} strokeWidth={1.7} className="ks-shield-auto" trigger="none" />
                    ) : (
                      <Folder size={15} strokeWidth={1.6} trigger="none" />
                    )}
                  </span>
                  <div className="ks-row-copy">
                    <div className="ks-row-title-line">
                      <span className="ks-row-label">{repo.name}</span>
                      {guarded && (
                        <span className="ks-count-pill ok">
                          <Shield size={10} strokeWidth={1.7} trigger="none" />
                          <span>防火墙已启用</span>
                        </span>
                      )}
                    </div>
                    <span className="ks-engine-cmd" title={repo.path}>
                      {repo.path}
                    </span>
                  </div>
                </div>
                <div className="ks-row-control">
                  <button
                    type="button"
                    role="switch"
                    aria-checked={guarded}
                    aria-label={`为 ${repo.name} 开启防火墙`}
                    disabled={busy}
                    className={`ks-switch ${guarded ? 'on' : ''}`}
                    onClick={() => void handleToggleRepoFirewall(repo)}
                  >
                    <span className="ks-switch-thumb" />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      </section>

      {/* 2. L1 / L2 / L3 Layered Memory Injection (collapsed disclosure) */}
      <SettingsDisclosure
        title="分层记忆注入 (L1 / L2 / L3)"
        subtitle="精细控制新建对话时自动加载的偏好、项目架构与语义排障层级"
        badge={<span className="ks-count-pill mono">{enabledTiersCount}/3 层开启</span>}
        defaultOpen={defaultExpandTiers}
        forceOpen={defaultExpandTiers || tiersMatch}
        highlighted={tiersMatch}
      >
        <div className="ks-card">
          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <span className="ks-count-pill mono">L1</span>
                <span className="ks-row-label">核心个人偏好与编码规范</span>
              </div>
              <span className="ks-row-desc">全局工程约定（语言偏好、提交规范、测试风格），占用极低 Token。</span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.injectL1}
              aria-label="注入 L1 核心偏好记忆"
              className={`ks-switch ${ext.injectL1 ? 'on' : ''}`}
              onClick={() => updateExt({ injectL1: !ext.injectL1 })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <span className="ks-count-pill mono">L2</span>
                <span className="ks-row-label">当前项目架构与模块上下文</span>
              </div>
              <span className="ks-row-desc">仅在匹配当前工作区仓库时注入目录约定、构建脚本与接口契约。</span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.injectL2}
              aria-label="注入 L2 项目架构记忆"
              className={`ks-switch ${ext.injectL2 ? 'on' : ''}`}
              onClick={() => updateExt({ injectL2: !ext.injectL2 })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <span className="ks-count-pill mono">L3</span>
                <span className="ks-row-label">历史排障经验与语义检索记忆</span>
              </div>
              <span className="ks-row-desc">按任务语义召回过往修复记录与避坑经验，受跨项目隔离护栏严格约束。</span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.injectL3}
              aria-label="注入 L3 历史排障记忆"
              className={`ks-switch ${ext.injectL3 ? 'on' : ''}`}
              onClick={() => updateExt({ injectL3: !ext.injectL3 })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>
        </div>
      </SettingsDisclosure>
    </div>
  );
}
