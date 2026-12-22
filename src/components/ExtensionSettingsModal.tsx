import React, { useEffect, useMemo, useState } from 'react';
import {
  Check,
  CircleAlert,
  Globe,
  KeyRound,
  Settings,
  ShieldAlert,
  ShieldCheck,
  Unlink,
  X,
} from 'kubai-icons-react/line';
import {
  canonicalCapabilityKey,
  describeCapability,
  diffCapabilities,
  getExtensionSourceBadge,
  validateExtensionSettingsDraft,
} from '../lib/extensionHostRuntime';
import { ipc } from '../lib/ipc';
import type {
  ExtOriginApprovalNeededEvent,
  ExtensionDescriptor,
  ManifestCapability,
  PendingOriginPrompt,
} from '../types/extensions';
import { DialogShell } from './motion/Overlays';
import '../styles/extensions-stage.css';

const EMPTY_CAPABILITIES: ManifestCapability[] = [];

/* ── 1. First-Time Enable & Capability Re-Consent Modal ── */

export interface ExtensionConsentModalProps {
  open: boolean;
  descriptor: ExtensionDescriptor | null;
  mode: 'initial' | 'reconsent';
  previousCapabilities?: ManifestCapability[];
  busy?: boolean;
  onClose: () => void;
  onApprove: (descriptor: ExtensionDescriptor) => Promise<void> | void;
  onRejectDisable?: (descriptor: ExtensionDescriptor) => Promise<void> | void;
}

export function ExtensionConsentModal({
  open,
  descriptor,
  mode,
  previousCapabilities,
  busy = false,
  onClose,
  onApprove,
  onRejectDisable,
}: ExtensionConsentModalProps) {
  const sourceBadge = descriptor ? getExtensionSourceBadge(descriptor) : null;
  const declaredCaps = descriptor?.manifest?.capabilities ?? EMPTY_CAPABILITIES;
  const prevCaps = previousCapabilities ?? descriptor?.grantedCapabilities ?? EMPTY_CAPABILITIES;

  const diff = useMemo(
    () => diffCapabilities(prevCaps, declaredCaps),
    [prevCaps, declaredCaps],
  );

  const isReconsent = mode === 'reconsent' && prevCaps.length > 0;
  const orderedCaps = useMemo(() => {
    const items = isReconsent ? [...diff.added, ...diff.unchanged] : declaredCaps;
    const addedKeys = new Set(diff.added.map(canonicalCapabilityKey));
    const described = items.map((cap) => {
      const info = describeCapability(cap);
      return {
        ...info,
        isAdded: isReconsent && addedKeys.has(info.key),
      };
    });
    // Surface high-risk capabilities first for clear informed consent
    return described.sort((a, b) => Number(b.highRisk) - Number(a.highRisk));
  }, [declaredCaps, diff, isReconsent]);

  return (
    <DialogShell
      open={open && Boolean(descriptor)}
      onClose={onClose}
      width={500}
      ariaLabel={isReconsent ? '扩展权限变更确认' : '外部扩展启用授权'}
    >
      {descriptor && sourceBadge && (
        <>
          <div className="modal-head">
            <span className="modal-head-title">
              <ShieldAlert size={16} strokeWidth={1.65} color="var(--warn-ink)" trigger="none" />
              <span>{isReconsent ? '扩展权限已变更，需重新确认' : '确认启用外部扩展'}</span>
            </span>
            <button
              type="button"
              className="icon-btn action-icon"
              onClick={onClose}
              aria-label="关闭"
            >
              <X size={16} strokeWidth={1.6} />
            </button>
          </div>

          <div className="ext-modal-body">
            <div className="ext-modal-meta">
              <strong style={{ color: 'var(--ink-primary)' }}>{descriptor.name}</strong>
              <span className="ext-card-version">v{descriptor.version}</span>
              <span className={`ext-badge tone-${sourceBadge.tone}`}>{sourceBadge.label}</span>
              {descriptor.hasShadowedDirectory && (
                <span className="ext-badge tone-accent">覆盖同名目录</span>
              )}
            </div>

            {descriptor.sourcePath && (
              <div className="ext-card-path mono" title={descriptor.sourcePath}>
                路径：{descriptor.sourcePath}
              </div>
            )}

            <p className={`ext-modal-note ${isReconsent ? 'warn' : ''}`}>
              {isReconsent
                ? '该扩展在重新加载或更新后修改了声明的能力集合。旧后台 Worker 已被宿主暂停，请核对以下权限后再决定是否恢复运行。'
                : '外部第三方扩展运行于隔离的 Web Worker 与受限沙箱 iframe 中，无权直接访问主界面 DOM 或发起未授权网络请求。启用前请确认其申请的能力：'}
            </p>

            <div className="ext-cap-list">
              {orderedCaps.length === 0 ? (
                <div className="ext-cap-row">
                  <div>
                    <div className="ext-cap-row-title">未申请额外敏感权限</div>
                    <div className="ext-cap-row-detail">该扩展仅在隔离沙箱内运行基础展示逻辑。</div>
                  </div>
                </div>
              ) : (
                orderedCaps.map((item) => (
                  <div
                    key={item.key}
                    className={`ext-cap-row ${item.highRisk ? 'high-risk' : ''} ${
                      item.isAdded ? 'added' : ''
                    }`}
                  >
                    <div>
                      <div className="ext-cap-row-title">
                        <span>{item.label}</span>
                        <span className="ext-card-version">{item.kind}</span>
                        {item.highRisk && <span className="ext-badge tone-warn">重点关注</span>}
                        {item.isAdded && <span className="ext-badge tone-accent">新增权限</span>}
                      </div>
                      <div className="ext-cap-row-detail">{item.detail}</div>
                    </div>
                  </div>
                ))
              )}
            </div>

            <div className="modal-foot">
              {isReconsent && onRejectDisable ? (
                <button
                  type="button"
                  className="btn secondary"
                  disabled={busy}
                  onClick={() => void onRejectDisable(descriptor)}
                >
                  <span>拒绝并停用</span>
                </button>
              ) : (
                <button type="button" className="btn secondary" disabled={busy} onClick={onClose}>
                  <span>取消</span>
                </button>
              )}
              <button
                type="button"
                className="btn primary"
                disabled={busy}
                onClick={() => void onApprove(descriptor)}
              >
                <ShieldCheck size={14} strokeWidth={1.7} trigger="none" />
                <span>{busy ? '处理中…' : isReconsent ? '批准新权限并恢复' : '批准并启用'}</span>
              </button>
            </div>
          </div>
        </>
      )}
    </DialogShell>
  );
}

/* ── 2. Dynamic HTTP Origin Secondary Approval Modal ── */

export interface ExtensionOriginApprovalModalProps {
  open: boolean;
  prompt: ExtOriginApprovalNeededEvent | null;
  busy?: boolean;
  onClose: () => void;
  onApprove: (prompt: ExtOriginApprovalNeededEvent) => Promise<void> | void;
}

export function ExtensionOriginApprovalModal({
  open,
  prompt,
  busy = false,
  onClose,
  onApprove,
}: ExtensionOriginApprovalModalProps) {
  return (
    <DialogShell
      open={open && Boolean(prompt)}
      onClose={onClose}
      width={460}
      ariaLabel="外部扩展域名网络访问授权"
    >
      {prompt && (
        <>
          <div className="modal-head">
            <span className="modal-head-title">
              <Globe size={16} strokeWidth={1.65} color="var(--warn-ink)" trigger="none" />
              <span>批准扩展访问外部域名</span>
            </span>
            <button type="button" className="icon-btn action-icon" onClick={onClose} aria-label="关闭">
              <X size={16} strokeWidth={1.6} />
            </button>
          </div>
          <div className="ext-modal-body">
            <p className="ext-modal-note warn">
              外部扩展 <strong>{prompt.extName}</strong>（<code className="mono">{prompt.extId}</code>
              ）请求通过受控网络代理访问以下站点：
            </p>
            <div className="ext-origin-row">
              <strong className="mono">{prompt.origin}</strong>
              <span className="ext-badge tone-warn">{prompt.methods.join(', ')}</span>
            </div>
            <p className="ext-field-desc" style={{ margin: 0 }}>
              关联设置项：<code className="mono">{prompt.settingKey}</code>。批准后仅允许向该精确
              Origin 发起上述 HTTP 方法请求；本机回环地址与云元数据地址始终由内核 SSRF 防线强制拦截。
            </p>
            <div className="modal-foot">
              <button type="button" className="btn secondary" disabled={busy} onClick={onClose}>
                <span>暂不批准</span>
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={busy}
                onClick={() => void onApprove(prompt)}
              >
                <Check size={14} strokeWidth={1.7} trigger="none" />
                <span>{busy ? '授权中…' : '批准该域名访问'}</span>
              </button>
            </div>
          </div>
        </>
      )}
    </DialogShell>
  );
}

/* ── 3. Tiered Remove Confirmation Modal (Spec 3.4 #3) ── */

export interface ExtensionRemoveModalProps {
  open: boolean;
  descriptor: ExtensionDescriptor | null;
  busy?: boolean;
  onClose: () => void;
  onConfirmRemove: (extId: string, purgeDataAndSecrets: boolean) => Promise<void> | void;
}

export function ExtensionRemoveModal({
  open,
  descriptor,
  busy = false,
  onClose,
  onConfirmRemove,
}: ExtensionRemoveModalProps) {
  const [purgeData, setPurgeData] = useState(false);

  useEffect(() => {
    if (open) setPurgeData(false);
  }, [open, descriptor?.id]);

  const isLocalLink = descriptor?.sourceKind === 'local_link';
  const isSymlinkDir = descriptor?.sourceKind === 'directory' && descriptor.isSymlink;

  return (
    <DialogShell
      open={open && Boolean(descriptor)}
      onClose={onClose}
      width={460}
      ariaLabel={isLocalLink ? '解除开发目录链接' : '移除外部扩展'}
    >
      {descriptor && (
        <>
          <div className="modal-head">
            <span className="modal-head-title">
              <Unlink size={16} strokeWidth={1.65} color="var(--danger-ink)" trigger="none" />
              <span>{isLocalLink ? '解除开发目录链接' : '移除外部扩展'}</span>
            </span>
            <button type="button" className="icon-btn action-icon" onClick={onClose} aria-label="关闭">
              <X size={16} strokeWidth={1.6} />
            </button>
          </div>
          <div className="ext-modal-body">
            {isLocalLink ? (
              <p className="ext-modal-note">
                仅从 Keel 解除该开发目录的挂载注册，<strong>不会删除</strong>{' '}
                <code className="mono">{descriptor.sourcePath || descriptor.id}</code>{' '}
                中的任何源代码或构建文件。
                {descriptor.hasShadowedDirectory
                  ? ' 解除后将自动恢复同名本地目录扩展。'
                  : ''}
              </p>
            ) : isSymlinkDir ? (
              <p className="ext-modal-note">
                将移除 <code className="mono">~/.keel/extensions/{descriptor.id}</code>{' '}
                符号链接本身，<strong>不会删除</strong>符号链接指向的外部目录源文件。
              </p>
            ) : (
              <p className="ext-modal-note warn">
                将停止该扩展的运行态并从 <code className="mono">~/.keel/extensions/{descriptor.id}</code>{' '}
                移除已托管的扩展文件。
              </p>
            )}

            {!isLocalLink && (
              <label className="ext-checkbox-row">
                <input
                  type="checkbox"
                  checked={purgeData}
                  onChange={(e) => setPurgeData(e.target.checked)}
                />
                <span>
                  同时彻底清除该扩展的本地配置、缓存数据（
                  <code className="mono">~/.keel/extensions-data/{descriptor.id}</code>
                  ）及系统钥匙串凭据
                </span>
              </label>
            )}

            <div className="modal-foot">
              <button type="button" className="btn secondary" disabled={busy} onClick={onClose}>
                <span>取消</span>
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={busy}
                onClick={() => void onConfirmRemove(descriptor.id, isLocalLink ? false : purgeData)}
              >
                <span>{busy ? '处理中…' : isLocalLink ? '确认解除链接' : '确认移除'}</span>
              </button>
            </div>
          </div>
        </>
      )}
    </DialogShell>
  );
}

/* ── 4. Schema-Driven Generic Extension Settings Modal ── */

export interface ExtensionSettingsModalProps {
  open: boolean;
  descriptor: ExtensionDescriptor | null;
  onClose: () => void;
  onRefreshExtensions?: () => Promise<unknown> | void;
  onApproveOrigin?: (extId: string, pending: PendingOriginPrompt) => Promise<void> | void;
  onRevokeOrigin?: (extId: string, origin: string) => Promise<void> | void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

export function ExtensionSettingsModal({
  open,
  descriptor,
  onClose,
  onRefreshExtensions,
  onApproveOrigin,
  onRevokeOrigin,
  onNotify,
}: ExtensionSettingsModalProps) {
  const schemas = descriptor?.manifest?.settings ?? [];
  const hasSecretsCap = Boolean(
    descriptor?.manifest?.capabilities.some((c) => c.kind === 'secrets:own'),
  );
  const hasNetworkCap = Boolean(
    descriptor?.manifest?.capabilities.some((c) => c.kind === 'network:http'),
  );

  const [draft, setDraft] = useState<Record<string, unknown>>({});
  const [initialValues, setInitialValues] = useState<Record<string, unknown>>({});
  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [localPendingOrigins, setLocalPendingOrigins] = useState<PendingOriginPrompt[]>([]);
  const [originActionBusy, setOriginActionBusy] = useState<string | null>(null);

  const canEditSettings = Boolean(
    descriptor && descriptor.installed && descriptor.grantStatus !== 'grant_pending',
  );

  const activePendingOrigins = useMemo(() => {
    const approvedSet = new Set(
      (descriptor?.approvedOrigins ?? []).map((o) => o.origin.toLowerCase()),
    );
    const byOrigin = new Map<string, PendingOriginPrompt>();
    for (const item of descriptor?.pendingOrigins ?? []) {
      const key = item.origin.toLowerCase();
      if (!approvedSet.has(key)) byOrigin.set(key, item);
    }
    for (const item of localPendingOrigins) {
      const key = item.origin.toLowerCase();
      if (!approvedSet.has(key) && !byOrigin.has(key)) byOrigin.set(key, item);
    }
    return Array.from(byOrigin.values());
  }, [descriptor?.approvedOrigins, descriptor?.pendingOrigins, localPendingOrigins]);

  useEffect(() => {
    if (!open || !descriptor) return;
    let cancelled = false;
    const defaults: Record<string, unknown> = {};
    for (const s of descriptor.manifest?.settings ?? []) {
      defaults[s.key] = s.default;
    }
    setDraft(defaults);
    setInitialValues(defaults);
    setFieldErrors({});
    setLocalPendingOrigins([]);

    if (!descriptor.installed || descriptor.grantStatus === 'grant_pending') {
      setLoading(false);
      return;
    }

    setLoading(true);
    void ipc
      .extHostCall({
        extId: descriptor.id,
        caller: 'panel',
        requestId: `modal-get-${Date.now()}`,
        method: 'settings.get',
        params: {},
      })
      .then((resp) => {
        if (cancelled) return;
        if (resp.ok && resp.result && typeof resp.result === 'object') {
          const merged = { ...defaults, ...(resp.result as Record<string, unknown>) };
          setDraft(merged);
          setInitialValues(merged);
        }
      })
      .catch(() => {
        // Fallback cleanly to manifest defaults
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [open, descriptor?.id, descriptor?.installed, descriptor?.grantStatus]);

  const handleSave = async () => {
    if (!descriptor || !canEditSettings) return;
    const validation = validateExtensionSettingsDraft(
      schemas,
      draft,
      descriptor.manifest?.capabilities ?? [],
      descriptor.approvedOrigins,
    );
    setFieldErrors(validation.errors);
    if (!validation.valid) {
      onNotify?.('请先修正表单中的配置项错误', 'amber');
      return;
    }

    setSaving(true);
    const committedValues: Record<string, unknown> = { ...initialValues };
    const detectedPendingList: PendingOriginPrompt[] = [];
    try {
      for (const schema of schemas) {
        const nextVal = validation.normalized[schema.key];
        if (nextVal === committedValues[schema.key]) continue;
        const resp = await ipc.extHostCall({
          extId: descriptor.id,
          caller: 'panel',
          requestId: `modal-set-${schema.key}-${Date.now()}`,
          method: 'settings.set',
          params: { key: schema.key, value: nextVal },
        });
        if (!resp.ok) {
          throw new Error(resp.error?.message || `保存 ${schema.title} 失败`);
        }
        committedValues[schema.key] = nextVal;
        const resObj = resp.result as { pendingOrigin?: PendingOriginPrompt } | undefined;
        if (resObj?.pendingOrigin) {
          detectedPendingList.push(resObj.pendingOrigin);
        }
      }

      if (detectedPendingList.length === 0 && validation.pendingOrigins.length > 0) {
        detectedPendingList.push(...validation.pendingOrigins);
      }

      setInitialValues(committedValues);
      setDraft(validation.normalized);
      await onRefreshExtensions?.();

      if (detectedPendingList.length > 0) {
        setLocalPendingOrigins(detectedPendingList);
        onNotify?.(`设置已保存，请批准新域名 ${detectedPendingList[0].origin}`, 'amber');
      } else {
        onNotify?.(`已保存 ${descriptor.name} 配置`, 'emerald');
        onClose();
      }
    } catch (err) {
      // Preserve any fields that already succeeded before the failing key
      setInitialValues(committedValues);
      onNotify?.(
        `保存扩展配置失败：${err instanceof Error ? err.message : String(err)}`,
        'amber',
      );
    } finally {
      setSaving(false);
    }
  };

  const handleApproveOriginClick = async (pending: PendingOriginPrompt) => {
    if (!descriptor || originActionBusy) return;
    setOriginActionBusy(pending.origin);
    try {
      if (onApproveOrigin) {
        await onApproveOrigin(descriptor.id, pending);
      } else {
        await ipc.extApproveOrigin({
          extId: descriptor.id,
          origin: pending.origin,
          settingKey: pending.settingKey,
          methods: pending.methods,
          revoke: false,
        });
        await onRefreshExtensions?.();
        onNotify?.(`已批准 ${descriptor.name} 访问 ${pending.origin}`, 'emerald');
      }
      setLocalPendingOrigins((prev) =>
        prev.filter((item) => item.origin.toLowerCase() !== pending.origin.toLowerCase()),
      );
    } catch (err) {
      if (!onApproveOrigin) {
        onNotify?.(
          `域名授权失败：${err instanceof Error ? err.message : String(err)}`,
          'amber',
        );
      }
    } finally {
      setOriginActionBusy(null);
    }
  };

  const handleRevokeOriginClick = async (origin: string) => {
    if (!descriptor || originActionBusy) return;
    setOriginActionBusy(origin);
    try {
      if (onRevokeOrigin) {
        await onRevokeOrigin(descriptor.id, origin);
      } else {
        await ipc.extApproveOrigin({
          extId: descriptor.id,
          origin,
          revoke: true,
        });
        await onRefreshExtensions?.();
        onNotify?.(`已撤销 ${origin} 访问授权`, 'emerald');
      }
    } catch (err) {
      if (!onRevokeOrigin) {
        onNotify?.(
          `撤销授权失败：${err instanceof Error ? err.message : String(err)}`,
          'amber',
        );
      }
    } finally {
      setOriginActionBusy(null);
    }
  };

  const sourceBadge = descriptor ? getExtensionSourceBadge(descriptor) : null;

  return (
    <DialogShell
      open={open && Boolean(descriptor)}
      onClose={onClose}
      width={540}
      ariaLabel={descriptor ? `${descriptor.name} 扩展设置` : '扩展设置'}
    >
      {descriptor && sourceBadge && (
        <>
          <div className="modal-head">
            <span className="modal-head-title">
              <Settings size={16} strokeWidth={1.65} trigger="none" />
              <span>{descriptor.name} · 设置</span>
            </span>
            <button type="button" className="icon-btn action-icon" onClick={onClose} aria-label="关闭">
              <X size={16} strokeWidth={1.6} />
            </button>
          </div>

          <div className="ext-modal-body">
            <div className="ext-modal-meta">
              <span className={`ext-badge tone-${sourceBadge.tone}`}>{sourceBadge.label}</span>
              <span className="ext-card-version">v{descriptor.version}</span>
              {hasSecretsCap && (
                <span
                  className={`ext-badge ${
                    descriptor.secretProtection === 'os-keyring' ? 'tone-ok' : 'tone-warn'
                  }`}
                >
                  <KeyRound size={10} strokeWidth={1.7} trigger="none" />
                  <span>
                    {descriptor.secretProtection === 'os-keyring'
                      ? '系统钥匙串已就绪'
                      : '系统钥匙串不可用（拒绝明文落盘）'}
                  </span>
                </span>
              )}
            </div>

            {activePendingOrigins.map((pending) => (
              <div key={pending.origin} className="ext-modal-note warn">
                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 10 }}>
                  <div>
                    <strong>需二次确认网络域名：</strong>
                    <span className="mono">{pending.origin}</span>（
                    {pending.methods.join(', ')}）
                  </div>
                  <button
                    type="button"
                    className="btn primary sm"
                    disabled={originActionBusy === pending.origin}
                    onClick={() => void handleApproveOriginClick(pending)}
                  >
                    <span>
                      {originActionBusy === pending.origin ? '批准中…' : '批准访问'}
                    </span>
                  </button>
                </div>
              </div>
            ))}

            {!descriptor.installed ? (
              <div className="ext-modal-note">
                <CircleAlert size={13} strokeWidth={1.65} trigger="none" /> 该扩展当前处于停用态，请先启用扩展后再保存配置项。
              </div>
            ) : descriptor.grantStatus === 'grant_pending' ? (
              <div className="ext-modal-note warn">
                <ShieldAlert size={13} strokeWidth={1.65} trigger="none" /> 该扩展权限尚未确认或发生变更，请先完成权限授权后再修改配置项。
              </div>
            ) : null}

            {schemas.length === 0 ? (
              <p className="ext-modal-note">该扩展未声明可配置的设置项。</p>
            ) : (
              schemas.map((schema) => {
                const value = schema.key in draft ? draft[schema.key] : schema.default;
                const error = fieldErrors[schema.key];
                const disabled = loading || saving || !canEditSettings;

                if (schema.type === 'boolean') {
                  return (
                    <div key={schema.key} className="ext-field-group">
                      <label className="ext-toggle-row">
                        <div>
                          <div className="ext-field-label">{schema.title}</div>
                          {schema.description && (
                            <div className="ext-field-desc">{schema.description}</div>
                          )}
                        </div>
                        <input
                          type="checkbox"
                          checked={Boolean(value)}
                          disabled={disabled}
                          onChange={(e) =>
                            setDraft((prev) => ({ ...prev, [schema.key]: e.target.checked }))
                          }
                        />
                      </label>
                      {error && <div className="ext-field-error">{error}</div>}
                    </div>
                  );
                }

                if (schema.enum && schema.enum.length > 0) {
                  return (
                    <div key={schema.key} className="ext-field-group">
                      <div className="ext-field-label-row">
                        <label className="ext-field-label" htmlFor={`ext-set-${schema.key}`}>
                          {schema.title}
                        </label>
                        <span className="ext-card-version">{schema.key}</span>
                      </div>
                      <select
                        id={`ext-set-${schema.key}`}
                        className="ext-select"
                        value={String(value ?? schema.default)}
                        disabled={disabled}
                        onChange={(e) =>
                          setDraft((prev) => ({ ...prev, [schema.key]: e.target.value }))
                        }
                      >
                        {schema.enum.map((opt, idx) => (
                          <option key={opt} value={opt}>
                            {schema.enumLabels?.[idx] ?? opt}
                          </option>
                        ))}
                      </select>
                      {schema.description && (
                        <div className="ext-field-desc">{schema.description}</div>
                      )}
                      {error && <div className="ext-field-error">{error}</div>}
                    </div>
                  );
                }

                if (schema.type === 'integer' || schema.type === 'number') {
                  return (
                    <div key={schema.key} className="ext-field-group">
                      <div className="ext-field-label-row">
                        <label className="ext-field-label" htmlFor={`ext-set-${schema.key}`}>
                          {schema.title}
                        </label>
                        {(schema.minimum !== undefined || schema.maximum !== undefined) && (
                          <span className="ext-card-version">
                            {schema.minimum ?? '-∞'} .. {schema.maximum ?? '+∞'}
                          </span>
                        )}
                      </div>
                      <input
                        id={`ext-set-${schema.key}`}
                        type="number"
                        className="ext-input mono"
                        step={schema.type === 'integer' ? 1 : 'any'}
                        min={schema.minimum}
                        max={schema.maximum}
                        value={value === undefined || value === null ? '' : String(value)}
                        placeholder={schema.placeholder}
                        disabled={disabled}
                        onChange={(e) =>
                          setDraft((prev) => ({ ...prev, [schema.key]: e.target.value }))
                        }
                      />
                      {schema.description && (
                        <div className="ext-field-desc">{schema.description}</div>
                      )}
                      {error && <div className="ext-field-error">{error}</div>}
                    </div>
                  );
                }

                return (
                  <div key={schema.key} className="ext-field-group">
                    <div className="ext-field-label-row">
                      <label className="ext-field-label" htmlFor={`ext-set-${schema.key}`}>
                        {schema.title}
                      </label>
                      {schema.format === 'http-origin' && (
                        <span className="ext-badge">Origin</span>
                      )}
                    </div>
                    <input
                      id={`ext-set-${schema.key}`}
                      type="text"
                      className={`ext-input ${
                        schema.format === 'http-origin' || schema.format === 'regex' ? 'mono' : ''
                      }`}
                      value={String(value ?? '')}
                      placeholder={
                        schema.placeholder ??
                        (schema.format === 'http-origin' ? 'https://wiki.example.test' : undefined)
                      }
                      disabled={disabled}
                      onChange={(e) =>
                        setDraft((prev) => ({ ...prev, [schema.key]: e.target.value }))
                      }
                    />
                    {schema.description && (
                      <div className="ext-field-desc">{schema.description}</div>
                    )}
                    {error && <div className="ext-field-error">{error}</div>}
                  </div>
                );
              })
            )}

            {hasNetworkCap && (
              <div className="ext-field-group">
                <div className="ext-field-label">已授权网络域名</div>
                {descriptor.approvedOrigins.length === 0 ? (
                  <div className="ext-field-desc">尚未批准任何外部域名访问。</div>
                ) : (
                  <div className="ext-origin-list">
                    {descriptor.approvedOrigins.map((entry) => (
                      <div key={entry.origin} className="ext-origin-row">
                        <div>
                          <strong className="mono">{entry.origin}</strong>{' '}
                          <span className="ext-card-version">({entry.methods.join(', ')})</span>
                        </div>
                        <button
                          type="button"
                          className="btn secondary sm"
                          disabled={originActionBusy === entry.origin}
                          onClick={() => void handleRevokeOriginClick(entry.origin)}
                        >
                          <span>撤销</span>
                        </button>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            )}

            <div className="modal-foot">
              <button type="button" className="btn secondary" onClick={onClose}>
                <span>关闭</span>
              </button>
              {schemas.length > 0 && (
                <button
                  type="button"
                  className="btn primary"
                  disabled={loading || saving || !canEditSettings}
                  onClick={() => void handleSave()}
                >
                  <span>{saving ? '保存中…' : '保存设置'}</span>
                </button>
              )}
            </div>
          </div>
        </>
      )}
    </DialogShell>
  );
}
