import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  ChevronDown,
  ChevronRight,
  CircleAlert,
  Clock,
  FileDiff,
  History,
  LoaderCircle,
  RotateCcw,
  ShieldCheck,
  TriangleAlert,
  X,
} from 'kubai-icons-react/line';
import type { DiffFile } from '../types/ipc';
import { DialogShell } from './motion/Overlays';
import '../styles/git-diff-orca.css';

export interface TurnCheckpointSummary {
  checkpointId: string;
  threadId?: string;
  turnId?: string;
  refName?: string;
  commitOid?: string;
  label: string;
  filesChanged: number;
  createdAt: string;
}

export interface CheckpointRestorePreview {
  checkpointId: string;
  summary?: string;
  files: DiffFile[];
}

export interface CheckpointRestoreOutcome {
  ok: boolean;
  checkpointId?: string;
  restoredFiles?: number;
  backupCheckpointId?: string | null;
  message?: string;
}

export interface CheckpointRestoreModalProps {
  open: boolean;
  checkpoint: TurnCheckpointSummary | null;
  preview?: CheckpointRestorePreview | null;
  loadingPreview?: boolean;
  restoring?: boolean;
  onClose: () => void;
  onLoadPreview?: (checkpoint: TurnCheckpointSummary) => Promise<CheckpointRestorePreview | null>;
  onConfirmRestore: (
    checkpoint: TurnCheckpointSummary,
  ) => Promise<CheckpointRestoreOutcome | void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

function formatCheckpointTimestamp(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return '未知时间';
  const parsed = Date.parse(trimmed);
  if (Number.isNaN(parsed)) return trimmed;
  const d = new Date(parsed);
  const pad = (n: number) => String(n).padStart(2, '0');
  const datePart = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  const timePart = `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;

  const diffSec = Math.round((Date.now() - parsed) / 1000);
  let rel = '';
  if (diffSec >= 0 && diffSec < 60) rel = '刚刚';
  else if (diffSec >= 60 && diffSec < 3600) rel = `${Math.floor(diffSec / 60)} 分钟前`;
  else if (diffSec >= 3600 && diffSec < 86400) rel = `${Math.floor(diffSec / 3600)} 小时前`;

  return rel ? `${datePart} ${timePart}（${rel}）` : `${datePart} ${timePart}`;
}

function inferMiniFileBadge(file: DiffFile): { code: string; tone: 'add' | 'del' | 'ren' | 'mod' } {
  const s = file.summary.trim();
  if (s.startsWith('新增') || s.includes('未跟踪')) return { code: 'A', tone: 'add' };
  if (s.startsWith('删除')) return { code: 'D', tone: 'del' };
  if (s.startsWith('重命名')) return { code: 'R', tone: 'ren' };
  if (file.add > 0 && file.del === 0 && file.lines.length > 0 && file.lines.every((l) => l.kind === 'add')) {
    return { code: 'A', tone: 'add' };
  }
  if (file.del > 0 && file.add === 0 && file.lines.length > 0 && file.lines.every((l) => l.kind === 'del')) {
    return { code: 'D', tone: 'del' };
  }
  return { code: 'M', tone: 'mod' };
}

function stripLeadingSign(code: string, kind: 'ctx' | 'add' | 'del'): string {
  if (kind === 'add' && code.startsWith('+')) return code.slice(1);
  if (kind === 'del' && code.startsWith('-')) return code.slice(1);
  return code;
}

export function CheckpointRestoreModal({
  open,
  checkpoint,
  preview: previewProp,
  loadingPreview: loadingPreviewProp = false,
  restoring: restoringProp = false,
  onClose,
  onLoadPreview,
  onConfirmRestore,
  onNotify,
}: CheckpointRestoreModalProps) {
  const [step, setStep] = useState<1 | 2>(1);
  const [fetchedPreview, setFetchedPreview] = useState<CheckpointRestorePreview | null>(null);
  const [fetchingPreview, setFetchingPreview] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [expandedFilePath, setExpandedFilePath] = useState<string | null>(null);

  const onLoadPreviewRef = useRef(onLoadPreview);
  onLoadPreviewRef.current = onLoadPreview;

  // Reset modal step & load diff preview when opened for a checkpoint
  useEffect(() => {
    if (!open || !checkpoint) return;
    setStep(1);
    setErrorMsg(null);
    setExpandedFilePath(null);
    setFetchedPreview(null);

    if (previewProp && previewProp.checkpointId === checkpoint.checkpointId) {
      return;
    }

    const loader = onLoadPreviewRef.current;
    if (!loader) return;

    let cancelled = false;
    setFetchingPreview(true);
    void loader(checkpoint)
      .then((res) => {
        if (!cancelled && res) {
          setFetchedPreview(res);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setErrorMsg(
            `预览差异加载失败：${err instanceof Error ? err.message : String(err)}`,
          );
        }
      })
      .finally(() => {
        if (!cancelled) setFetchingPreview(false);
      });

    return () => {
      cancelled = true;
    };
  }, [open, checkpoint, previewProp]);

  const activePreview =
    previewProp && checkpoint && previewProp.checkpointId === checkpoint.checkpointId
      ? previewProp
      : fetchedPreview;

  const isLoadingPreview = loadingPreviewProp || fetchingPreview;
  const isRestoring = restoringProp || submitting;

  const previewFiles = activePreview?.files ?? [];

  const totals = useMemo(() => {
    let add = 0;
    let del = 0;
    for (const f of previewFiles) {
      add += f.add;
      del += f.del;
    }
    return { add, del };
  }, [previewFiles]);

  const handleRestoreClick = async () => {
    if (!checkpoint || isRestoring) return;
    setSubmitting(true);
    setErrorMsg(null);
    try {
      const outcome = await onConfirmRestore(checkpoint);
      if (outcome && outcome.ok === false) {
        setErrorMsg(outcome.message || '回退检查点失败，请稍后重试。');
        return;
      }
      const backupSuffix = outcome?.backupCheckpointId
        ? `（已自动备份为 ${outcome.backupCheckpointId.slice(0, 12)}）`
        : '（已自动创建安全备份）';
      const successMsg =
        outcome?.message || `已回退到检查点「${checkpoint.label}」${backupSuffix}`;
      onNotify?.(successMsg, 'emerald');
      onClose();
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  const safeClose = () => {
    if (isRestoring) return;
    onClose();
  };

  return (
    <DialogShell
      open={open && Boolean(checkpoint)}
      onClose={safeClose}
      width={540}
      ariaLabel="回退到代码检查点"
    >
      {checkpoint && (
        <>
          <div className="modal-head">
            <span className="modal-head-title">
              <History size={16} strokeWidth={1.65} color="var(--ink-secondary)" trigger="none" />
              <span>回退到代码检查点</span>
              {checkpoint.commitOid && (
                <span className="tag">{checkpoint.commitOid.slice(0, 7)}</span>
              )}
            </span>
            <button
              type="button"
              className="icon-btn action-icon"
              disabled={isRestoring}
              onClick={safeClose}
              aria-label="关闭"
            >
              <X size={16} strokeWidth={1.6} />
            </button>
          </div>

          <div className="gdo-cp-body">
            {/* Checkpoint Turn & Timestamp Metadata */}
            <div className="gdo-cp-meta-card">
              <div className="gdo-cp-label-row">
                <span className="gdo-cp-turn-label" title={checkpoint.label}>
                  {checkpoint.label || '代码检查点'}
                </span>
                <span className="gdo-cp-step-pill">步骤 {step} / 2</span>
              </div>
              <div className="gdo-cp-sub-row">
                <span className="gdo-cp-sub-item">
                  <Clock size={12} strokeWidth={1.6} trigger="none" />
                  <span>{formatCheckpointTimestamp(checkpoint.createdAt)}</span>
                </span>
                {checkpoint.turnId && (
                  <span className="gdo-cp-sub-item mono">
                    Turn #{checkpoint.turnId.slice(0, 10)}
                  </span>
                )}
                <span className="gdo-cp-sub-item">
                  <FileDiff size={12} strokeWidth={1.6} trigger="none" />
                  <span>
                    {previewFiles.length > 0 ? previewFiles.length : checkpoint.filesChanged} 个文件
                  </span>
                </span>
              </div>
            </div>

            {errorMsg && (
              <div className="gdo-git-error" role="alert">
                <CircleAlert
                  size={14}
                  strokeWidth={1.65}
                  style={{ flexShrink: 0, marginTop: 1 }}
                  trigger="none"
                />
                <span>{errorMsg}</span>
              </div>
            )}

            {/* Changed Files Preview */}
            <div className="gdo-cp-files-box">
              <div className="gdo-cp-files-head">
                <span>
                  {activePreview?.summary || '受影响文件预览（点击可展开变更明细）'}
                </span>
                {previewFiles.length > 0 && (
                  <span className="diffstat">
                    <span className="add">+{totals.add}</span>
                    <span className="del">−{totals.del}</span>
                  </span>
                )}
              </div>

              <div className="gdo-cp-files-list">
                {isLoadingPreview ? (
                  <div className="diff-filter-empty" style={{ padding: '20px 12px' }}>
                    <LoaderCircle size={14} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                    <span>正在计算工作区差异预览…</span>
                  </div>
                ) : previewFiles.length === 0 ? (
                  <div className="diff-filter-empty" style={{ padding: '18px 12px' }}>
                    <span>
                      {checkpoint.filesChanged > 0
                        ? `将恢复此节点记录的 ${checkpoint.filesChanged} 个文件快照。`
                        : '当前工作区与该检查点内容一致，无额外文本差异。'}
                    </span>
                  </div>
                ) : (
                  previewFiles.map((file) => {
                    const badge = inferMiniFileBadge(file);
                    const isExpanded = expandedFilePath === file.path;
                    const previewLines = file.lines.slice(0, 40);
                    return (
                      <div className="gdo-cp-file-entry" key={file.path}>
                        <button
                          type="button"
                          className="gdo-cp-file-btn"
                          aria-expanded={isExpanded}
                          onClick={() =>
                            setExpandedFilePath((prev) =>
                              prev === file.path ? null : file.path,
                            )
                          }
                        >
                          <div className="gdo-cp-file-left">
                            {isExpanded ? (
                              <ChevronDown size={12} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                            ) : (
                              <ChevronRight size={12} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                            )}
                            <span className={`diff-status-badge ${badge.tone}`}>
                              {badge.code}
                            </span>
                            <span className="gdo-cp-file-path" title={file.path}>
                              {file.path}
                            </span>
                          </div>
                          <span className="diff-row-stat">
                            {file.add > 0 && <span className="add">+{file.add}</span>}
                            {file.del > 0 && <span className="del">−{file.del}</span>}
                            {file.add === 0 && file.del === 0 && <span className="zero">0</span>}
                          </span>
                        </button>

                        {isExpanded && previewLines.length > 0 && (
                          <div className="gdo-cp-mini-diff">
                            {previewLines.map((lineObj, i) => (
                              <div
                                key={`${lineObj.ln}-${i}`}
                                className={`gdo-cp-mini-line ${
                                  lineObj.kind === 'add'
                                    ? 'add'
                                    : lineObj.kind === 'del'
                                      ? 'del'
                                      : ''
                                }`}
                              >
                                <span className="diff-ln">{lineObj.ln}</span>
                                <span className="gdo-sign">
                                  {lineObj.kind === 'add'
                                    ? '+'
                                    : lineObj.kind === 'del'
                                      ? '−'
                                      : ' '}
                                </span>
                                <span>{stripLeadingSign(lineObj.code, lineObj.kind)}</span>
                              </div>
                            ))}
                            {file.lines.length > previewLines.length && (
                              <div
                                className="gdo-cp-mini-line"
                                style={{ color: 'var(--ink-muted)', paddingLeft: 12 }}
                              >
                                <span />
                                <span />
                                <span>… 其余 {file.lines.length - previewLines.length} 行已省略</span>
                              </div>
                            )}
                          </div>
                        )}
                      </div>
                    );
                  })
                )}
              </div>
            </div>

            {/* Automatic Safety Backup Guarantee */}
            <div className="gdo-cp-safety-note">
              <ShieldCheck
                size={16}
                strokeWidth={1.7}
                style={{ flexShrink: 0, marginTop: 1 }}
                trigger="none"
              />
              <div className="gdo-cp-safety-copy">
                <span className="gdo-cp-safety-title">回退前将自动保存安全备份检查点</span>
                <span className="gdo-cp-safety-desc">
                  Keel 会在覆盖工作区前，先把当前未提交代码保存至隐藏备份检查点（不修改 Git
                  提交历史与暂存区），随时可以再次回退撤销。
                </span>
              </div>
            </div>

            {/* Step 2 Explicit Confirmation Callout */}
            {step === 2 && (
              <div className="gdo-cp-step2-warn" role="alert">
                <TriangleAlert
                  size={15}
                  strokeWidth={1.7}
                  style={{ flexShrink: 0, marginTop: 1 }}
                  trigger="none"
                />
                <span>
                  请二次确认：点击「确认回退到此节点」后，工作区文件将立即恢复为{' '}
                  <strong>{checkpoint.label}</strong> 时的快照状态。
                </span>
              </div>
            )}

            {/* Footer Controls (2-Step Flow) */}
            <div className="gdo-cp-foot">
              <span className="kbd">
                {checkpoint.refName ? checkpoint.refName.replace(/^refs\/keel\/checkpoints\//, '') : '可逆快照'}
              </span>

              <div className="gdo-cp-foot-actions">
                {step === 1 ? (
                  <>
                    <button
                      type="button"
                      className="btn secondary sm"
                      disabled={isRestoring}
                      onClick={safeClose}
                    >
                      取消
                    </button>
                    <button
                      type="button"
                      className="btn primary sm"
                      disabled={isLoadingPreview || isRestoring}
                      onClick={() => setStep(2)}
                    >
                      <span>继续回退</span>
                    </button>
                  </>
                ) : (
                  <>
                    <button
                      type="button"
                      className="btn secondary sm"
                      disabled={isRestoring}
                      onClick={() => setStep(1)}
                    >
                      返回检查
                    </button>
                    <button
                      type="button"
                      className="btn danger-solid sm"
                      disabled={isRestoring}
                      onClick={() => void handleRestoreClick()}
                    >
                      {isRestoring ? (
                        <LoaderCircle size={13} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                      ) : (
                        <RotateCcw size={13} strokeWidth={1.7} trigger="none" />
                      )}
                      <span>{isRestoring ? '正在安全回退…' : '确认回退到此节点'}</span>
                    </button>
                  </>
                )}
              </div>
            </div>
          </div>
        </>
      )}
    </DialogShell>
  );
}
