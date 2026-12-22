import React, { useEffect, useState } from 'react';
import {
  Bell,
  Check,
  CircleAlert,
  CircleCheck,
  Coffee,
  LoaderCircle,
  Send,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../../lib/ime';
import { ipc } from '../../lib/ipc';
import type { AppSettings, PushWebhookTestResult } from '../../types/ipc';
import { matchesSearchQuery, useExtSettings } from './extSettings';

export interface NotificationsSectionProps {
  settings: AppSettings;
  searchQuery?: string;
  onUpdateSettings: (next: AppSettings, toastMsg?: string) => Promise<void>;
  desktopNotificationsEnabled?: boolean;
  onToggleDesktopNotifications?: (enabled: boolean) => void | Promise<void>;
  keepAwakeWhileRunning?: boolean;
  onToggleKeepAwake?: (enabled: boolean) => void | Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

export function NotificationsSection({
  settings,
  searchQuery = '',
  onUpdateSettings,
  desktopNotificationsEnabled,
  onToggleDesktopNotifications,
  keepAwakeWhileRunning,
  onToggleKeepAwake,
  onNotify,
}: NotificationsSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [pushUrlDraft, setPushUrlDraft] = useState(() => settings.pushWebhookUrl ?? '');
  const [savingPush, setSavingPush] = useState(false);
  const [testingPush, setTestingPush] = useState(false);
  const [pushTestResult, setPushTestResult] = useState<PushWebhookTestResult | null>(null);
  const pushIme = useImeGuard();

  useEffect(() => {
    setPushUrlDraft(settings.pushWebhookUrl ?? '');
  }, [settings.pushWebhookUrl]);

  const notificationsOn =
    desktopNotificationsEnabled ?? ext.desktopNotificationsEnabled;
  const keepAwakeOn =
    keepAwakeWhileRunning ?? ext.keepAwakeWhileRunning;

  const handleToggleNotifications = () => {
    const next = !notificationsOn;
    updateExt({ desktopNotificationsEnabled: next });
    void onToggleDesktopNotifications?.(next);
    onNotify?.(
      next ? '已开启后台任务完成与审批系统通知' : '已关闭后台系统通知',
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

  const savedPushUrl = (settings.pushWebhookUrl ?? '').trim();
  const normalizedPushDraft = pushUrlDraft.trim();
  const pushDirty = normalizedPushDraft !== savedPushUrl;

  const handleSavePushWebhook = async (e?: React.FormEvent) => {
    e?.preventDefault();
    if (pushIme.isComposingOrRecent()) return;
    if (normalizedPushDraft && !/^https?:\/\/\S+/i.test(normalizedPushDraft)) {
      const msg = '请输入以 http:// 或 https:// 开头的有效 Bark / Webhook 地址';
      setPushTestResult({ ok: false, message: msg });
      onNotify?.(msg, 'amber');
      return;
    }
    setSavingPush(true);
    setPushTestResult(null);
    try {
      await onUpdateSettings(
        { ...settings, pushWebhookUrl: normalizedPushDraft || null },
        normalizedPushDraft ? '已保存手机推送提醒地址' : '已关闭手机推送提醒',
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

  const desktopMatch = matchesSearchQuery(
    searchQuery,
    '通知 notification 提醒 审批 后台 dock 休眠 sleep keep awake caffeinate 电源',
  );
  const mobilePushMatch = matchesSearchQuery(
    searchQuery,
    'bark webhook 手机 推送 盲推 push mobile 提醒 通知',
  );

  return (
    <div className="ks-stack">
      {/* 1. Desktop Notifications & Power Keep Awake */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">桌面通知与电源保持</h3>
            <p className="ks-section-sub">
              管理后台运行长任务与权限审批时的本机系统通知及防休眠策略
            </p>
          </div>
        </div>

        <div className={`ks-card ${desktopMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <Bell size={15} strokeWidth={1.6} trigger="none" />
              </span>
              <div className="ks-row-copy">
                <div className="ks-row-title-line">
                  <span className="ks-row-label">后台任务完成 / 审批通知</span>
                  {notificationsOn && <span className="ks-count-pill ok">已开启</span>}
                </div>
                <span className="ks-row-desc">
                  当应用处于后台且对话完成、异常中断或等待权限审批时，发送原生系统通知并更新 Dock 角标。
                </span>
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={notificationsOn}
              aria-label="后台任务完成/审批通知"
              className={`ks-switch ${notificationsOn ? 'on' : ''}`}
              onClick={handleToggleNotifications}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <Coffee size={15} strokeWidth={1.6} trigger="none" />
              </span>
              <div className="ks-row-copy">
                <div className="ks-row-title-line">
                  <span className="ks-row-label">运行时防止系统休眠 (Keep Awake)</span>
                  {keepAwakeOn && <span className="ks-count-pill">运行期生效</span>}
                </div>
                <span className="ks-row-desc">
                  本地智能体或定时任务执行期间自动保持系统唤醒，所有任务结束后立即释放电源锁。
                </span>
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={keepAwakeOn}
              aria-label="运行时防止系统休眠 (Keep Awake)"
              className={`ks-switch ${keepAwakeOn ? 'on' : ''}`}
              onClick={handleToggleKeepAwake}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>
        </div>
      </section>

      {/* 2. Mobile Push Notification (Bark / Webhook) */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">手机推送提醒（Bark / Webhook）</h3>
              <span className={`ks-count-pill ${savedPushUrl ? 'ok' : ''}`}>
                <Bell size={11} strokeWidth={1.6} trigger="none" />
                <span>{savedPushUrl ? '已配置' : '未配置'}</span>
              </span>
            </div>
            <p className="ks-section-sub">
              需要确认高危权限或长任务完成时向手机发送盲推提醒，仅包含标题与深链，不发送代码内容
            </p>
          </div>
        </div>

        <div className={`ks-card ${mobilePushMatch ? 'search-match' : ''}`}>
          <form className="ks-row column" onSubmit={(e) => void handleSavePushWebhook(e)}>
            <div className="ks-row-copy">
              <span className="ks-row-label">Bark 推送地址或自定义 Webhook URL</span>
              <span className="ks-row-desc">
                支持 Bark URL（如 <code className="mono">https://api.day.app/&lt;key&gt;</code>）或任意兼容 HTTP POST 的推送端点；留空保存即可关闭。
              </span>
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
                placeholder="https://api.day.app/<your-bark-key> 或自定义 Webhook URL"
                aria-label="移动端盲推通知地址"
              />
              <button
                type="submit"
                className="btn primary sm"
                disabled={savingPush || !pushDirty}
              >
                {savingPush ? (
                  <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                ) : (
                  <Check size={13} strokeWidth={1.7} trigger="none" />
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
                  <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                ) : (
                  <Send size={13} strokeWidth={1.6} trigger="none" />
                )}
                <span>{testingPush ? '发送中…' : '发送测试推送'}</span>
              </button>
            </div>

            {pushTestResult && (
              <div className={`remote-push-feedback ${pushTestResult.ok ? 'ok' : 'warn'}`}>
                {pushTestResult.ok ? (
                  <CircleCheck size={13} strokeWidth={1.7} trigger="none" />
                ) : (
                  <CircleAlert size={13} strokeWidth={1.7} trigger="none" />
                )}
                <span>{pushTestResult.message}</span>
              </div>
            )}
          </form>
        </div>
      </section>
    </div>
  );
}
