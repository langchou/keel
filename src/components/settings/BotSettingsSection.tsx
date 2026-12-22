import React, { useCallback, useEffect, useMemo, useState } from 'react';
import {
  ArrowUpRight,
  Bell,
  BotMessageSquare,
  ChevronDown,
  Clock,
  Coffee,
  Compass,
  RotateCw,
} from 'lucide-react';
import {
  buildUpsertRequestFromBot,
  formatBotSettingsSubtitle,
  parseBotOrcaConfig,
} from '../../data/botTemplates';
import { ipc } from '../../lib/ipc';
import type { SharedBotRecord, UpsertSharedBotRequest } from '../../types/ipc';
import { EngineLogo } from '../VendorLogo';
import {
  matchesSearchQuery,
  useExtSettings,
  type BotMemoryPolicy,
} from './extSettings';

export interface BotSettingsSectionProps {
  bots?: SharedBotRecord[];
  searchQuery?: string;
  desktopNotificationsEnabled?: boolean;
  onToggleDesktopNotifications?: (enabled: boolean) => void | Promise<void>;
  keepAwakeWhileRunning?: boolean;
  onToggleKeepAwake?: (enabled: boolean) => void | Promise<void>;
  onUpsertBot?: (req: UpsertSharedBotRequest) => Promise<SharedBotRecord>;
  onOpenBots?: () => void;
  onSelectBot?: (botId: string) => void;
  onOpenNotificationsSettings?: () => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

function botStatusLabel(status: string): { label: string; tone: 'ok' | 'warn' | '' } {
  const s = status.toLowerCase();
  if (s === 'running') return { label: '运行中', tone: 'ok' };
  if (s === 'online' || s === 'active') return { label: '在线', tone: 'ok' };
  if (s === 'paused') return { label: '已暂停', tone: 'warn' };
  if (s === 'offline') return { label: '离线', tone: '' };
  return { label: '待命', tone: '' };
}

export function BotSettingsSection({
  bots: externalBots,
  searchQuery = '',
  desktopNotificationsEnabled,
  onToggleDesktopNotifications,
  keepAwakeWhileRunning,
  onToggleKeepAwake,
  onUpsertBot,
  onOpenBots,
  onSelectBot,
  onOpenNotificationsSettings,
  onNotify,
}: BotSettingsSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [fetchedBots, setFetchedBots] = useState<SharedBotRecord[]>([]);
  const [standaloneOverrideBots, setStandaloneOverrideBots] = useState<SharedBotRecord[] | null>(
    null,
  );
  const [loadingBots, setLoadingBots] = useState(false);
  const [savingSupervisor, setSavingSupervisor] = useState(false);

  const loadBots = useCallback(async () => {
    setLoadingBots(true);
    try {
      const list = await ipc.listSharedBots();
      if (Array.isArray(list)) setFetchedBots(list);
    } catch {
      // ignore in restricted env
    } finally {
      setLoadingBots(false);
    }
  }, []);

  useEffect(() => {
    setStandaloneOverrideBots(null);
  }, [externalBots]);

  useEffect(() => {
    if (externalBots !== undefined) return;
    void loadBots();
  }, [externalBots, loadBots]);

  const customBots = useMemo(
    () => standaloneOverrideBots ?? externalBots ?? fetchedBots,
    [standaloneOverrideBots, externalBots, fetchedBots],
  );

  const currentSupervisorBot = useMemo(
    () => customBots.find((b) => Boolean(b.isSupervisor)) ?? null,
    [customBots],
  );

  const handleSelectSupervisor = async (nextBotId: string) => {
    if (savingSupervisor) return;
    const prevSupervisor = currentSupervisorBot;
    if ((prevSupervisor?.id ?? '') === nextBotId) return;
    setSavingSupervisor(true);
    try {
      const persist = async (target: SharedBotRecord, isSupervisor: boolean) => {
        const req = buildUpsertRequestFromBot(target, parseBotOrcaConfig(target), {
          isSupervisor,
        });
        if (onUpsertBot) {
          await onUpsertBot(req);
        } else {
          const saved = await ipc.upsertSharedBot(req);
          if (externalBots !== undefined) {
            setStandaloneOverrideBots((prev) => {
              const base = prev ?? externalBots;
              const normalized = saved.isSupervisor
                ? base.map((b) =>
                    b.id === saved.id || !b.isSupervisor ? b : { ...b, isSupervisor: false },
                  )
                : base;
              return normalized.map((b) => (b.id === saved.id ? saved : b));
            });
          } else {
            await loadBots();
          }
        }
      };
      if (!nextBotId) {
        if (prevSupervisor) {
          await persist(prevSupervisor, false);
          onNotify?.(`已取消「${prevSupervisor.name}」的默认主管标记`, 'emerald');
        }
      } else {
        const target = customBots.find((b) => b.id === nextBotId);
        if (target) {
          await persist(target, true);
          onNotify?.(`已将「${target.name} (${target.handle})」设为默认主管 Bot`, 'emerald');
        }
      }
    } catch (err) {
      onNotify?.(
        `更新默认主管 Bot 失败：${err instanceof Error ? err.message : String(err)}`,
        'amber',
      );
    } finally {
      setSavingSupervisor(false);
    }
  };

  const onlineCount = useMemo(
    () =>
      customBots.filter((b) => {
        const s = b.status.toLowerCase();
        return s === 'online' || s === 'running' || s === 'active';
      }).length,
    [customBots],
  );

  const scheduledCount = useMemo(
    () => customBots.filter((b) => Boolean(b.scheduleCron?.trim())).length,
    [customBots],
  );

  const notificationsOn = desktopNotificationsEnabled ?? ext.desktopNotificationsEnabled;
  const keepAwakeOn = keepAwakeWhileRunning ?? ext.keepAwakeWhileRunning;

  const handleToggleNotifications = () => {
    const next = !notificationsOn;
    updateExt({ desktopNotificationsEnabled: next });
    void onToggleDesktopNotifications?.(next);
    onNotify?.(
      next ? '已开启后台任务与 Bot 系统通知' : '已关闭后台系统通知',
      'emerald',
    );
  };

  const handleToggleKeepAwake = () => {
    const next = !keepAwakeOn;
    updateExt({ keepAwakeWhileRunning: next });
    if (onToggleKeepAwake) {
      void onToggleKeepAwake(next);
    } else {
      void ipc.desktopSetKeepAwake(next).catch(() => {});
    }
    onNotify?.(
      next ? '已开启运行时防系统休眠 (Keep Awake)' : '已关闭运行时防系统休眠',
      'emerald',
    );
  };

  const memoryMatch = matchesSearchQuery(
    searchQuery,
    'bot 私有记忆 memory.md 持久化 隔离 策略',
  );
  const runtimeMatch = matchesSearchQuery(
    searchQuery,
    'bot 后台 定时 休眠 keep awake 通知 审批 提醒',
  );
  const customBotItems = useMemo(
    () =>
      customBots.map((bot) => ({
        bot,
        status: botStatusLabel(bot.status),
        subtitle: formatBotSettingsSubtitle(bot),
      })),
    [customBots],
  );

  const listSearchTerms = useMemo(
    () =>
      customBotItems.map(
        ({ bot, subtitle }) => `${bot.name} ${bot.handle} ${subtitle.title}`,
      ),
    [customBotItems],
  );

  const listMatch = searchQuery.trim()
    ? matchesSearchQuery(
        searchQuery,
        'bot 列表 常驻 定时 巡检 共享 bot 默认主管 主管 supervisor',
        ...listSearchTerms,
      )
    : false;

  return (
    <div className="ks-stack">
      {/* 1. Bot Private Memory Policy */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">Bot 私有记忆与隔离</h3>
            <p className="ks-section-sub">
              统一控制常驻 Bot 的独立记忆文件（MEMORY.md）读写策略，避免不同职责的 Bot 上下文串流
            </p>
          </div>
        </div>

        <div className={`ks-card ${memoryMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">Bot 私有记忆 (MEMORY.md) 策略</span>
              <span className="ks-row-desc">
                每个常驻 Bot 维护独立隔离目录，决定其在巡检或对话结束后是否自动追加新经验。
              </span>
            </div>
            <div className="ks-select-wrap">
              <select
                className="ks-native-select"
                aria-label="Bot 私有记忆策略"
                value={ext.botPrivateMemoryPolicy}
                onChange={(e) => {
                  const val = e.target.value as BotMemoryPolicy;
                  updateExt({ botPrivateMemoryPolicy: val });
                  onNotify?.('已更新 Bot 私有记忆策略', 'emerald');
                }}
              >
                <option value="auto">按 Bot 隔离自动读写（推荐）</option>
                <option value="read_only">仅只读加载 MEMORY.md</option>
                <option value="isolated">完全禁用 Bot 持久化记忆</option>
              </select>
              <span className="ks-native-select-chev" aria-hidden="true">
                <ChevronDown size={13} strokeWidth={1.6} />
              </span>
            </div>
          </div>
        </div>
      </section>

      {/* 2. Background & Scheduled Bot Execution Guard */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">后台与定时 Bot 运行保障</h3>
            <p className="ks-section-sub">
              控制定时 Bot 与后台共享 Bot 执行时的电源防休眠与系统审批提醒（与「通知与电源」同步）
            </p>
          </div>
          {onOpenNotificationsSettings && (
            <button
              type="button"
              className="ks-action-link"
              onClick={onOpenNotificationsSettings}
            >
              <span>全部通知设置</span>
              <ArrowUpRight size={12} strokeWidth={1.6} />
            </button>
          )}
        </div>

        <div className={`ks-card ${runtimeMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <Coffee size={15} strokeWidth={1.6} />
              </span>
              <div className="ks-row-copy">
                <div className="ks-row-title-line">
                  <span className="ks-row-label">定时 Bot 运行时防休眠 (Keep Awake)</span>
                  {keepAwakeOn && <span className="ks-count-pill ok">运行期生效</span>}
                </div>
                <span className="ks-row-desc">
                  当定时 Bot 或后台智能体执行任务期间自动阻止系统进入睡眠，任务结束后立即释放电源锁。
                </span>
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={keepAwakeOn}
              aria-label="定时 Bot 运行时防休眠"
              className={`ks-switch ${keepAwakeOn ? 'on' : ''}`}
              onClick={handleToggleKeepAwake}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <Bell size={15} strokeWidth={1.6} />
              </span>
              <div className="ks-row-copy">
                <div className="ks-row-title-line">
                  <span className="ks-row-label">Bot 完成与审批系统通知</span>
                  {notificationsOn && <span className="ks-count-pill ok">已开启</span>}
                </div>
                <span className="ks-row-desc">
                  共享 Bot 在后台产出汇报、发生异常或等待高危操作确认时，推送系统通知并点亮 Dock 角标。
                </span>
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={notificationsOn}
              aria-label="Bot 完成与审批系统通知"
              className={`ks-switch ${notificationsOn ? 'on' : ''}`}
              onClick={handleToggleNotifications}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>
        </div>
      </section>

      {/* 3. Configured Bots Overview */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">已配置的自定义 Bot</h3>
              <span className="ks-count-pill">{customBots.length} 个</span>
              {onlineCount > 0 && <span className="ks-count-pill ok">{onlineCount} 在线</span>}
              {scheduledCount > 0 && (
                <span className="ks-count-pill">
                  <Clock size={10} strokeWidth={1.6} />
                  <span>{scheduledCount} 定时</span>
                </span>
              )}
            </div>
            <p className="ks-section-sub">
              单个 Bot 的引擎、模型、人设（SOUL）、定时规则与专属权限请在 Bot 工作台内独立调整
            </p>
          </div>
          <div style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
            {externalBots === undefined && (
              <button
                type="button"
                className="ks-action-link"
                disabled={loadingBots}
                onClick={() => void loadBots()}
              >
                <RotateCw
                  size={13}
                  strokeWidth={1.6}
                  className={loadingBots ? 'run-icon' : undefined}
                />
                <span>刷新</span>
              </button>
            )}
            {onOpenBots && (
              <button type="button" className="btn secondary sm" onClick={onOpenBots}>
                <BotMessageSquare size={13} strokeWidth={1.6} />
                <span>管理全部 Bots</span>
                <ArrowUpRight size={12} strokeWidth={1.6} />
              </button>
            )}
          </div>
        </div>

        <div className={`ks-card ${listMatch ? 'search-match' : ''}`}>
          {customBots.length === 0 ? (
            <div className="ks-row">
              <div className="ks-row-copy">
                <span className="ks-row-label">暂无专职 Bot</span>
                <span className="ks-row-desc">
                  尚未创建专职 Bot。建议先创建一个默认主管 Bot（如 @chief）统一统筹跨仓库开发与多端任务。
                </span>
              </div>
              {onOpenBots && (
                <button type="button" className="btn secondary xs" onClick={onOpenBots}>
                  <span>前往创建</span>
                </button>
              )}
            </div>
          ) : (
            <>
              <div className="ks-row">
                <div className="ks-row-copy">
                  <div className="ks-row-title-line">
                    <span className="ks-row-label">默认主管 Bot</span>
                    {currentSupervisorBot ? (
                      <span className="ks-count-pill ok mono">{currentSupervisorBot.handle}</span>
                    ) : (
                      <span className="ks-count-pill">未指定</span>
                    )}
                  </div>
                  <span className="ks-row-desc">
                    统一统筹跨仓库 Worktree 派发、专职 Bot 路由与全局任务盘点；同一时间最多 1 个默认主管。
                  </span>
                </div>
                <div className="ks-select-wrap">
                  <select
                    className="ks-native-select"
                    aria-label="默认主管 Bot"
                    value={currentSupervisorBot?.id ?? ''}
                    disabled={savingSupervisor}
                    onChange={(e) => void handleSelectSupervisor(e.target.value)}
                  >
                    <option value="">未指定</option>
                    {customBots.map((bot) => (
                      <option key={bot.id} value={bot.id}>
                        {bot.name} ({bot.handle})
                      </option>
                    ))}
                  </select>
                  <span className="ks-native-select-chev" aria-hidden="true">
                    <ChevronDown size={13} strokeWidth={1.6} />
                  </span>
                </div>
              </div>

              {customBotItems.map(({ bot, status: st, subtitle }) => (
                <div className="ks-row" key={bot.id}>
                  <div className="ks-engine-head-left">
                    <span className="ks-engine-tile">
                      <EngineLogo engine={bot.engine} size={15} />
                    </span>
                    <div className="ks-row-copy">
                      <div className="ks-row-title-line">
                        <span className="ks-row-label">{bot.name}</span>
                        {bot.isSupervisor && (
                          <span className="ks-count-pill ok" title="当前默认主管 Bot">
                            <Compass size={10} strokeWidth={1.7} />
                            <span>主管</span>
                          </span>
                        )}
                        <span className="ks-count-pill mono">{bot.handle}</span>
                        <span className={`ks-count-pill ${st.tone}`}>{st.label}</span>
                        {bot.scheduleCron && (
                          <span className="ks-count-pill mono">
                            <Clock size={10} strokeWidth={1.6} />
                            <span>{bot.scheduleCron}</span>
                          </span>
                        )}
                      </div>
                      <span className="ks-row-desc ks-row-desc-clamp" title={subtitle.title}>
                        {subtitle.text}
                      </span>
                    </div>
                  </div>
                  {(onSelectBot || onOpenBots) && (
                    <button
                      type="button"
                      className="btn ghost xs ks-row-action"
                      onClick={() => {
                        if (onSelectBot) onSelectBot(bot.id);
                        else onOpenBots?.();
                      }}
                    >
                      <span>配置</span>
                      <ArrowUpRight size={12} strokeWidth={1.6} />
                    </button>
                  )}
                </div>
              ))}
            </>
          )}
        </div>
      </section>
    </div>
  );
}
