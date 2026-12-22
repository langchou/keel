import React, { useCallback, useEffect, useState } from 'react';
import {
  ArrowUpRight,
  Clock,
  LoaderCircle,
  MessageSquare,
  RotateCcw,
  RotateCw,
  Sparkles,
} from 'kubai-icons-react/line';
import {
  mascotGetDashboard,
  mascotRefreshAiInsights,
  mascotSetPetVisible,
  mascotUndoAdaptation,
} from '../../lib/mascotIpc';
import type { MascotDashboard } from '../../types/ipc';
import { KeelMascotSvg } from '../KeelMascotPet';
import { matchesSearchQuery, useExtSettings } from './extSettings';

export interface KeelMascotSectionProps {
  dashboard?: MascotDashboard | null;
  loadingDashboard?: boolean;
  refreshingAi?: boolean;
  searchQuery?: string;
  onRefreshDashboard?: () => void;
  onRefreshAi?: (force?: boolean) => Promise<void>;
  onUndoAdaptation?: (historyId: string) => Promise<void>;
  onOpenMascotChat?: (initialMessage?: string) => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

function formatHistoryTime(iso?: string | null): string {
  if (!iso) return '';
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return iso;
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return '刚刚';
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin} 分钟前`;
  const diffHour = Math.floor(diffMin / 60);
  if (diffHour < 24) return `${diffHour} 小时前`;
  const diffDay = Math.floor(diffHour / 24);
  if (diffDay < 30) return `${diffDay} 天前`;
  return new Date(ts).toLocaleDateString();
}

export function KeelMascotSection({
  dashboard: externalDashboard,
  loadingDashboard: externalLoading = false,
  refreshingAi: externalRefreshingAi = false,
  searchQuery = '',
  onRefreshDashboard,
  onRefreshAi,
  onUndoAdaptation,
  onOpenMascotChat,
  onNotify,
}: KeelMascotSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [localDashboard, setLocalDashboard] = useState<MascotDashboard | null>(null);
  const [localLoading, setLocalLoading] = useState(false);
  const [localRefreshingAi, setLocalRefreshingAi] = useState(false);
  const [undoingId, setUndoingId] = useState<string | null>(null);

  const dashboard = externalDashboard !== undefined ? externalDashboard : localDashboard;
  const loading = externalDashboard !== undefined ? externalLoading : localLoading;
  const refreshingAi = externalDashboard !== undefined ? externalRefreshingAi : localRefreshingAi;

  const loadLocalDashboard = useCallback(async () => {
    setLocalLoading(true);
    try {
      const snap = await mascotGetDashboard();
      setLocalDashboard(snap);
    } catch {
      // ignore in restricted environments
    } finally {
      setLocalLoading(false);
    }
  }, []);

  useEffect(() => {
    if (externalDashboard !== undefined) {
      if (!externalDashboard && onRefreshDashboard) {
        onRefreshDashboard();
      }
      return;
    }
    void loadLocalDashboard();
  }, [externalDashboard, onRefreshDashboard, loadLocalDashboard]);

  const handleTogglePetVisible = () => {
    const next = !ext.showMascotPet;
    updateExt({ showMascotPet: next });
    void mascotSetPetVisible(next).catch(() => {});
    onNotify?.(
      next
        ? '已开启输入框伴随伙伴「Keel」'
        : '已隐藏输入框伴随伙伴「Keel」',
      'emerald',
    );
  };

  const handleRefreshInsights = async () => {
    if (onRefreshAi) {
      await onRefreshAi(true);
      return;
    }
    setLocalRefreshingAi(true);
    try {
      const dash = await mascotRefreshAiInsights(true);
      setLocalDashboard(dash);
      onNotify?.('已刷新 Keel 习惯洞察', 'emerald');
    } catch (err) {
      onNotify?.(`刷新 Keel 洞察失败：${String(err)}`, 'amber');
    } finally {
      setLocalRefreshingAi(false);
    }
  };

  const handleUndo = async (historyId: string) => {
    setUndoingId(historyId);
    try {
      if (onUndoAdaptation) {
        await onUndoAdaptation(historyId);
      } else {
        const res = await mascotUndoAdaptation(historyId);
        setLocalDashboard(res.dashboard);
        onNotify?.('已撤销该项调优并恢复先前配置', 'emerald');
      }
    } catch (err) {
      onNotify?.(`撤销调优失败：${String(err)}`, 'amber');
    } finally {
      setUndoingId(null);
    }
  };

  const petMatch = matchesSearchQuery(
    searchQuery,
    'keel @keel 伙伴 宠物 挂件 mascot pet 伴随 原生',
  );
  const insightMatch = matchesSearchQuery(
    searchQuery,
    'keel 习惯 画像 洞察 insight ade 调优 建议',
  );
  const historyMatch = matchesSearchQuery(
    searchQuery,
    'keel 调优 记录 历史 撤销 undo adaptation',
  );

  const profile = dashboard?.profile ?? null;
  const recentHistory = dashboard?.recentHistory ?? [];
  const activeHistoryCount = recentHistory.filter((item) => !item.undone).length;
  const topRepo = profile?.topRepos?.[0] ?? null;
  const topModel = profile?.topModels?.[0] ?? null;

  return (
    <div className="ks-stack">
      {/* 1. Native Companion Presence */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">Keel 原生伴随伙伴</h3>
              <span className="km-native-badge">@keel</span>
            </div>
            <p className="ks-section-sub">
              管理对话输入框右上角常驻的像素伙伴「Keel」，独立于通用界面设置
            </p>
          </div>
          {onOpenMascotChat && (
            <button
              type="button"
              className="btn secondary sm"
              onClick={() => onOpenMascotChat()}
            >
              <MessageSquare size={13} strokeWidth={1.6} trigger="none" />
              <span>与 Keel 对话</span>
              <ArrowUpRight size={12} strokeWidth={1.6} trigger="none" />
            </button>
          )}
        </div>

        <div className={`ks-card ${petMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile km-native-plate">
                <KeelMascotSvg size={20} />
              </span>
              <div className="ks-row-copy">
                <div className="ks-row-title-line">
                  <span className="ks-row-label">显示输入框宠物挂件「Keel」</span>
                  <span className={`ks-count-pill ${ext.showMascotPet ? 'ok' : ''}`}>
                    {ext.showMascotPet ? '显示中' : '已隐藏'}
                  </span>
                </div>
                <span className="ks-row-desc">
                  在对话输入框右上角常驻像素伙伴「Keel」，提供使用习惯洞察、一键 ADE 调优与快捷建 Bot；隐藏后可随时在此恢复。
                </span>
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.showMascotPet}
              aria-label="显示输入框宠物挂件「Keel」"
              className={`ks-switch ${ext.showMascotPet ? 'on' : ''}`}
              onClick={handleTogglePetVisible}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>
        </div>
      </section>

      {/* 2. Habit Profile & AI Insights */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">习惯画像与 AI 调优洞察</h3>
              {profile && (
                <span className="ks-count-pill mono">
                  {profile.totalTurns} 轮对话 · 近 7 天活跃 {profile.activeDays7d} 天
                </span>
              )}
            </div>
            <p className="ks-section-sub">
              Keel 基于本地会话节奏持续汇总主力仓库、常用模型与权限摩擦点，所有分析仅留在本机
            </p>
          </div>
          <button
            type="button"
            className="btn secondary sm"
            disabled={refreshingAi || loading}
            onClick={() => void handleRefreshInsights()}
          >
            {refreshingAi ? (
              <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
            ) : (
              <Sparkles size={13} strokeWidth={1.6} trigger="none" />
            )}
            <span>{refreshingAi ? '分析中…' : '刷新 AI 洞察'}</span>
          </button>
        </div>

        <div className={`ks-card ${insightMatch ? 'search-match' : ''}`}>
          <div className="ks-kv-grid">
            <div className="ks-kv-cell">
              <span className="ks-kv-label">累计对话 / 轮次</span>
              <span className="ks-kv-val mono">
                {profile ? `${profile.totalThreads} 线程 · ${profile.totalTurns} 轮` : loading ? '加载中…' : '—'}
              </span>
            </div>
            <div className="ks-kv-cell">
              <span className="ks-kv-label">主力工作区</span>
              <span className="ks-kv-val mono" title={topRepo?.name || undefined}>
                {topRepo ? `${topRepo.name} (${Math.round(topRepo.sharePct)}%)` : '暂无数据'}
              </span>
            </div>
            <div className="ks-kv-cell">
              <span className="ks-kv-label">常用引擎与模型</span>
              <span className="ks-kv-val mono" title={topModel ? `${topModel.engine} · ${topModel.model}` : undefined}>
                {topModel ? topModel.model || topModel.engine : profile?.defaultEngine || '—'}
              </span>
            </div>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <span className="ks-row-label">当前洞察摘要</span>
                {dashboard?.aiInsight && (
                  <span className="ks-count-pill">
                    {dashboard.aiInsight.fromCache ? '缓存洞察' : '最新分析'}
                  </span>
                )}
              </div>
              <span className="ks-row-desc">
                {dashboard?.aiInsight?.summary ||
                  profile?.headlineInsight ||
                  '开始对话后，Keel 会自动统计工作流偏好并提供可一键撤销的设置调优建议。'}
              </span>
            </div>
            {onRefreshDashboard && (
              <button
                type="button"
                className="btn ghost xs"
                disabled={loading}
                onClick={onRefreshDashboard}
              >
                <RotateCw
                  size={12}
                  strokeWidth={1.6}
                  className={loading ? 'run-icon' : undefined}
                  trigger="none"
                />
                <span>刷新</span>
              </button>
            )}
          </div>
        </div>
      </section>

      {/* 3. Applied Adaptations & Undo History */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">自动调优记录</h3>
              <span className="ks-count-pill">{activeHistoryCount} 项生效中</span>
            </div>
            <p className="ks-section-sub">
              通过 Keel 气泡应用的所有设置调优均保留快照，可随时一键撤销恢复先前状态
            </p>
          </div>
        </div>

        <div className={`ks-card ${historyMatch ? 'search-match' : ''}`}>
          {recentHistory.length === 0 ? (
            <div className="ks-row">
              <span className="ks-row-desc">
                尚未通过 Keel 应用过调优建议。点击输入框右上角 Keel 挂件即可查看当前建议。
              </span>
            </div>
          ) : (
            recentHistory.slice(0, 8).map((rec) => {
              const busy = undoingId === rec.id;
              return (
                <div className="ks-row" key={rec.id}>
                  <div className="ks-row-copy">
                    <div className="ks-row-title-line">
                      <span className="ks-row-label">{rec.title}</span>
                      <span className={`ks-count-pill ${rec.undone ? '' : 'ok'}`}>
                        {rec.undone ? '已撤销' : '已应用'}
                      </span>
                      {rec.createdAt && (
                        <span className="ks-count-pill">
                          <Clock size={10} strokeWidth={1.6} trigger="none" />
                          <span>{formatHistoryTime(rec.createdAt)}</span>
                        </span>
                      )}
                    </div>
                    <span className="ks-row-desc">{rec.summary}</span>
                  </div>
                  {!rec.undone && (
                    <button
                      type="button"
                      className="btn ghost xs"
                      disabled={busy}
                      onClick={() => void handleUndo(rec.id)}
                    >
                      {busy ? (
                        <LoaderCircle size={12} strokeWidth={1.6} className="run-icon" trigger="none" />
                      ) : (
                        <RotateCcw size={12} strokeWidth={1.6} trigger="none" />
                      )}
                      <span>{busy ? '撤销中…' : '撤销'}</span>
                    </button>
                  )}
                </div>
              );
            })
          )}
        </div>
      </section>
    </div>
  );
}
