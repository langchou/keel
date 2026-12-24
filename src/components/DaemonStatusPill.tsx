import React, { useEffect, useState, useSyncExternalStore } from 'react';
import { AnimatePresence, m } from 'motion/react';
import { AlertTriangle, RefreshCw, Server, X } from 'lucide-react';
import { deriveDaemonBannerView } from '../lib/daemonUiModel';
import { ipc } from '../lib/ipc';
import { getDaemonRuntime } from '../lib/transport';
import { DialogShell } from './motion/Overlays';

export interface DaemonStatusPillProps {
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

const PILL_TRANSITION = { duration: 0.16, ease: [0.2, 0.8, 0.2, 1] as const };

/**
 * Calm, non-intrusive top-bar status capsule for `keeld` reconnection & `DrainMode` upgrades.
 *
 * - Renders nothing (`null`) while connected and not draining (zero visual noise).
 * - Displays a 1px bordered static capsule while reconnecting (zero infinite CSS animations).
 * - Displays a DrainMode upgrade notice with a two-step confirmed `[立即切换]` trigger.
 */
export const DaemonStatusPill = React.memo(function DaemonStatusPill({
  onNotify,
}: DaemonStatusPillProps) {
  const runtime = getDaemonRuntime();
  const snapshot = useSyncExternalStore(
    runtime.subscribeSnapshot,
    runtime.getSnapshot,
    runtime.getSnapshot,
  );
  const view = deriveDaemonBannerView(snapshot);

  const [confirmOpen, setConfirmOpen] = useState(false);
  const [switching, setSwitching] = useState(false);
  const [switchError, setSwitchError] = useState<string | null>(null);

  // Auto-dismiss confirmation modal once drain swap completes
  useEffect(() => {
    if (!view.canForceSwitch && confirmOpen) {
      setConfirmOpen(false);
      setSwitchError(null);
      setSwitching(false);
    }
  }, [view.canForceSwitch, confirmOpen]);

  const stopInteractiveDrag = (e: React.SyntheticEvent) => {
    e.stopPropagation();
  };

  const handleConfirmForceSwitch = async () => {
    if (switching) return;
    setSwitching(true);
    setSwitchError(null);
    try {
      await ipc.hostDaemonDrainRestart(true);
      setConfirmOpen(false);
      onNotify?.('已触发后台内核立即切换，正在重连追帧…', 'emerald');
    } catch (err) {
      const msg = String(err).replace(/^Error:\s*/, '') || '切换后台内核失败';
      setSwitchError(msg);
      onNotify?.(`切换后台内核失败：${msg}`, 'amber');
    } finally {
      setSwitching(false);
    }
  };

  return (
    <>
      <AnimatePresence initial={false}>
        {view.visible && (
          <m.div
            key={view.kind}
            className={`daemon-status-pill ${view.kind}`}
            role="status"
            aria-live="polite"
            title={view.tooltip}
            initial={{ opacity: 0, y: -2 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -2 }}
            transition={PILL_TRANSITION}
            onMouseDown={stopInteractiveDrag}
            onPointerDown={stopInteractiveDrag}
          >
            <span className="daemon-status-dot" aria-hidden="true" />
            {view.kind === 'draining' ? (
              <RefreshCw size={12} strokeWidth={1.65} aria-hidden="true" />
            ) : (
              <Server size={12} strokeWidth={1.65} aria-hidden="true" />
            )}
            <span className="daemon-status-text">{view.text}</span>
            {view.canForceSwitch && (
              <button
                type="button"
                className="daemon-status-action"
                disabled={switching}
                onMouseDown={stopInteractiveDrag}
                onPointerDown={stopInteractiveDrag}
                onClick={(e) => {
                  e.stopPropagation();
                  setSwitchError(null);
                  setConfirmOpen(true);
                }}
              >
                {switching ? '切换中…' : '立即切换'}
              </button>
            )}
          </m.div>
        )}
      </AnimatePresence>

      <DialogShell
        open={confirmOpen}
        onClose={switching ? () => {} : () => setConfirmOpen(false)}
        width={440}
        ariaLabel="确认立即切换后台内核"
        className="daemon-switch-modal-card"
      >
        <div className="modal-head">
          <span className="modal-head-title">
            <AlertTriangle size={15} strokeWidth={1.65} color="var(--warn)" />
            <span>
              {view.versionLabel
                ? `立即切换至新内核 ${view.versionLabel}`
                : '立即切换至新版后台内核'}
            </span>
          </span>
          <button
            type="button"
            className="icon-btn action-icon"
            disabled={switching}
            onClick={() => setConfirmOpen(false)}
            aria-label="关闭"
            title="关闭"
          >
            <X size={16} strokeWidth={1.6} />
          </button>
        </div>

        <div className="daemon-switch-modal-body">
          <p className="daemon-switch-modal-desc">
            {view.activeTurns > 0
              ? `当前仍有 ${view.activeTurns} 个在途任务${
                  view.activePtys > 0 ? `与 ${view.activePtys} 个活跃终端` : ''
                }正在运行。立即切换会强制重启后台引擎并中止在途执行；如需零中断，建议选择「继续等待」让系统在任务完成后自动热切。`
              : '立即重启本地常驻内核并切换至新版本，界面与输入框草稿将保持原状并在 1 秒内自动重连追帧。'}
          </p>

          {switchError && (
            <div className="daemon-switch-modal-err" role="alert">
              {switchError}
            </div>
          )}
        </div>

        <div className="daemon-switch-modal-foot">
          <button
            type="button"
            className="btn secondary sm"
            disabled={switching}
            onClick={() => setConfirmOpen(false)}
          >
            继续等待
          </button>
          <button
            type="button"
            className="btn primary sm"
            disabled={switching}
            onClick={() => void handleConfirmForceSwitch()}
          >
            <span>{switching ? '正在切换…' : '确认立即切换'}</span>
          </button>
        </div>
      </DialogShell>
    </>
  );
});
