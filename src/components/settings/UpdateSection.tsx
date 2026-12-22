import React, { useEffect, useState } from 'react';
import {
  ArrowUpRight,
  Check,
  CircleAlert,
  CircleCheck,
  CloudDownload,
  Download,
  Eye,
  EyeOff,
  FileText,
  Globe,
  KeyRound,
  LoaderCircle,
  Lock,
  Package,
  RotateCw,
  ShieldCheck,
} from 'kubai-icons-react/line';
import { APP_BUILD_VERSION } from '../../lib/appVersion';
import { useImeGuard } from '../../lib/ime';
import { openExternalUrl } from '../../lib/ipc';
import { isSameVersion, toSafeHttpUrl, type ReadyUpdateState } from '../../lib/updaterFlow';
import type {
  AppSettings,
  RuntimeDiagnostics,
  UpdateCheckResult,
  UpdateInstallResult,
  UpdateProgressEvent,
} from '../../types/ipc';
import { MarkdownContent } from '../MarkdownContent';
import { SettingsDisclosure } from './SettingsDisclosure';

const DEFAULT_UPDATE_URL = 'https://github.com';
const DEFAULT_UPDATE_REPO = 'langchou/keel';

type UpdateSourceKind = 'github' | 'github_mirror' | 'gitea';

function classifyUpdateSource(rawUrl?: string | null): UpdateSourceKind {
  const trimmed = (rawUrl ?? '').trim();
  if (!trimmed) return 'github';
  try {
    const parsed = new URL(trimmed);
    const host = parsed.hostname.toLowerCase();
    const pathLower = parsed.pathname.replace(/\/+$/, '').toLowerCase();
    if (
      (host === 'github.com' || host === 'www.github.com' || host === 'api.github.com') &&
      pathLower === ''
    ) {
      return 'github';
    }
    if (
      pathLower.endsWith('/latest.json') ||
      pathLower === '/https://github.com' ||
      pathLower === '/http://github.com' ||
      pathLower === '/https:/github.com' ||
      pathLower === '/http:/github.com' ||
      pathLower === '/github.com'
    ) {
      return 'github_mirror';
    }
    return 'gitea';
  } catch {
    return 'gitea';
  }
}

function updateSourceLabel(kind: UpdateSourceKind): string {
  switch (kind) {
    case 'github':
      return 'GitHub 官方（静态 latest.json）';
    case 'github_mirror':
      return 'GitHub 镜像源';
    case 'gitea':
      return '自托管 Gitea';
  }
}

function formatVersionLabel(raw?: string | null): string {
  const clean = (raw ?? '').trim().replace(/^v/i, '');
  return clean ? `v${clean}` : '—';
}

function formatBytes(bytes?: number | null): string {
  if (bytes == null || !Number.isFinite(bytes) || bytes < 0) return '—';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function formatDateTime(iso?: string | null): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString();
}

function authSourceMeta(
  source?: string | null,
  hasAuthError?: boolean,
): {
  label: string;
  kind: 'git' | 'token' | 'warn' | 'public';
} {
  switch (source) {
    case 'git-credential':
      return { label: '本机 Git 凭据', kind: 'git' };
    case 'tea-config':
      return { label: '本机 Tea 凭据', kind: 'git' };
    case 'netrc':
      return { label: '本机 Netrc 凭据', kind: 'git' };
    case 'settings':
      return { label: 'Token', kind: 'token' };
    case 'env':
      return { label: 'Token（环境变量）', kind: 'token' };
    default:
      return hasAuthError
        ? { label: '需登录认证', kind: 'warn' }
        : { label: '匿名访问', kind: 'public' };
  }
}

function progressStageLabel(stage: string): string {
  switch (stage) {
    case 'checking':
      return '正在核对 Release 与校验和';
    case 'downloading':
      return '正在下载更新包';
    case 'verifying':
      return '正在校验 SHA-256 摘要';
    case 'installing':
      return '正在准备更新包';
    case 'ready_to_restart':
      return '已下载就绪，等待确认重启';
    case 'relaunching':
      return '正在应用更新并重启 Keel';
    case 'done':
      return '更新包已就绪';
    case 'error':
      return '更新未完成';
    default:
      return stage;
  }
}

export interface UpdateSectionProps {
  settings: AppSettings;
  diagnostics: RuntimeDiagnostics | null;
  currentAppVersion?: string | null;
  updateInfo: UpdateCheckResult | null;
  checkingUpdate: boolean;
  installingUpdate: boolean;
  relaunchingUpdate?: boolean;
  readyUpdate?: ReadyUpdateState | null;
  updateProgress: UpdateProgressEvent | null;
  installResult: UpdateInstallResult | null;
  onUpdateSettings: (next: AppSettings, toastMsg?: string) => Promise<void>;
  onCheckUpdates: (force?: boolean) => Promise<UpdateCheckResult | null>;
  onInstallUpdate: (releaseTag?: string) => Promise<UpdateInstallResult | null>;
  onPromptRestartUpdate?: () => void;
  onOpenWhatsNew?: () => void;
}

export function UpdateSection({
  settings,
  diagnostics,
  currentAppVersion = null,
  updateInfo,
  checkingUpdate,
  installingUpdate,
  relaunchingUpdate = false,
  readyUpdate = null,
  updateProgress,
  installResult,
  onUpdateSettings,
  onCheckUpdates,
  onInstallUpdate,
  onPromptRestartUpdate,
  onOpenWhatsNew,
}: UpdateSectionProps) {
  const [updateUrlDraft, setUpdateUrlDraft] = useState(
    () => settings.updateGiteaUrl || DEFAULT_UPDATE_URL,
  );
  const [updateRepoDraft, setUpdateRepoDraft] = useState(
    () => settings.updateGiteaRepo || DEFAULT_UPDATE_REPO,
  );
  const [updateTokenDraft, setUpdateTokenDraft] = useState(
    () => settings.updateGiteaToken ?? '',
  );
  const [showToken, setShowToken] = useState(false);
  const [savingSource, setSavingSource] = useState(false);
  const sourceIme = useImeGuard();

  useEffect(() => {
    setUpdateUrlDraft(settings.updateGiteaUrl || DEFAULT_UPDATE_URL);
    setUpdateRepoDraft(settings.updateGiteaRepo || DEFAULT_UPDATE_REPO);
    setUpdateTokenDraft(settings.updateGiteaToken ?? '');
  }, [settings.updateGiteaUrl, settings.updateGiteaRepo, settings.updateGiteaToken]);

  const autoCheck = settings.autoCheckUpdates !== false;
  const autoInstall = Boolean(settings.autoInstallUpdates);
  const includePrerelease = Boolean(settings.updateIncludePrerelease);

  const savedUrl = (settings.updateGiteaUrl || DEFAULT_UPDATE_URL).trim().replace(/\/+$/, '') || DEFAULT_UPDATE_URL;
  const savedRepo = (settings.updateGiteaRepo || DEFAULT_UPDATE_REPO).trim().replace(/^\/+|\/+$/g, '') || DEFAULT_UPDATE_REPO;
  const savedToken = (settings.updateGiteaToken ?? '').trim();

  const normalizedUrl = updateUrlDraft.trim().replace(/\/+$/, '');
  const normalizedRepo = updateRepoDraft.trim().replace(/^\/+|\/+$/g, '');
  const normalizedToken = updateTokenDraft.trim();

  const sourceDirty =
    normalizedUrl !== savedUrl ||
    normalizedRepo !== savedRepo ||
    normalizedToken !== savedToken;

  const savedSourceKind = classifyUpdateSource(savedUrl);
  const draftSourceKind = classifyUpdateSource(normalizedUrl || DEFAULT_UPDATE_URL);
  const isCustomSource =
    savedUrl.toLowerCase() !== DEFAULT_UPDATE_URL || savedRepo !== DEFAULT_UPDATE_REPO;

  const currentVersion =
    currentAppVersion || updateInfo?.currentVersion || diagnostics?.version || APP_BUILD_VERSION;
  const latestVersion = updateInfo?.latestVersion || null;
  const hasUpdate = Boolean(updateInfo?.hasUpdate);
  const readyMatchesLatest = Boolean(
    readyUpdate && (!latestVersion || isSameVersion(readyUpdate.version, latestVersion)),
  );
  const hasAuthError = Boolean(
    updateInfo?.error &&
      /(?:401|403|仅登录|Token|认证|无权|频次限制)/i.test(updateInfo.error),
  );
  const auth = authSourceMeta(updateInfo?.authSource, hasAuthError);
  const tokenManageUrl =
    savedSourceKind === 'github'
      ? toSafeHttpUrl('https://github.com/settings/tokens')
      : savedSourceKind === 'gitea'
      ? toSafeHttpUrl(`${savedUrl}/user/settings/applications`)
      : null;
  const tokenManageLabel =
    savedSourceKind === 'github'
      ? '前往 GitHub 创建只读访问 Token'
      : '前往 Gitea 创建只读访问 Token（read:repository）';
  const safeReleaseHtmlUrl = toSafeHttpUrl(updateInfo?.htmlUrl);

  const handleSaveSource = async (e: React.FormEvent) => {
    e.preventDefault();
    if (sourceIme.isComposingOrRecent()) return;
    setSavingSource(true);
    try {
      await onUpdateSettings(
        {
          ...settings,
          updateGiteaUrl: normalizedUrl || DEFAULT_UPDATE_URL,
          updateGiteaRepo: normalizedRepo || DEFAULT_UPDATE_REPO,
          updateGiteaToken: normalizedToken || null,
        },
        '已保存更新源配置，正在重新检查更新…',
      );
      await onCheckUpdates(true);
    } finally {
      setSavingSource(false);
    }
  };

  const handleResetDefaultSource = async () => {
    setSavingSource(true);
    try {
      setUpdateUrlDraft(DEFAULT_UPDATE_URL);
      setUpdateRepoDraft(DEFAULT_UPDATE_REPO);
      setUpdateTokenDraft('');
      await onUpdateSettings(
        {
          ...settings,
          updateGiteaUrl: DEFAULT_UPDATE_URL,
          updateGiteaRepo: DEFAULT_UPDATE_REPO,
          updateGiteaToken: null,
        },
        '已恢复默认 GitHub 更新源，正在重新检查更新…',
      );
      await onCheckUpdates(true);
    } finally {
      setSavingSource(false);
    }
  };

  const progressPct =
    updateProgress?.percent != null && Number.isFinite(updateProgress.percent)
      ? Math.max(0, Math.min(100, updateProgress.percent))
      : updateProgress?.stage === 'done' ||
        updateProgress?.stage === 'ready_to_restart' ||
        updateProgress?.stage === 'relaunching'
      ? 100
      : null;

  const showProgress =
    installingUpdate ||
    (updateProgress !== null && updateProgress.stage !== 'idle');

  return (
    <div className="settings-pane-stack">
      {/* 1. Version Status & Update Action Card */}
      <div className="setting-group">
        <div className="setting-group-head">
          <div className="setting-group-title">当前版本</div>
          {updateInfo && (
            <span
              className={`tag mono update-auth-badge ${auth.kind === 'warn' ? 'warn' : ''}`}
              title={`鉴权来源：${updateInfo.authSource}`}
            >
              {auth.kind === 'git' ? (
                <KeyRound size={11} strokeWidth={1.6} trigger="none" />
              ) : auth.kind === 'token' || auth.kind === 'warn' ? (
                <Lock size={11} strokeWidth={1.6} trigger="none" />
              ) : (
                <Globe size={11} strokeWidth={1.6} trigger="none" />
              )}
              <span>{auth.label}</span>
            </span>
          )}
        </div>

        <div className="studio-card">
          <div className="update-hero-row">
            <div className="update-version-grid">
              <div className="update-version-cell">
                <span className="update-version-label">当前版本</span>
                <span className="update-version-num mono">{formatVersionLabel(currentVersion)}</span>
              </div>
              <span className="update-version-sep" aria-hidden="true">→</span>
              <div className="update-version-cell">
                <span className="update-version-label">最新 Release</span>
                <div className="update-version-latest-row">
                  <span className="update-version-num mono">
                    {latestVersion ? formatVersionLabel(latestVersion) : '尚未检查'}
                  </span>
                  {updateInfo && !updateInfo.error && (
                    <span className={`tag ${hasUpdate ? 'ok' : ''}`}>
                      {hasUpdate ? '可更新' : '已是最新'}
                    </span>
                  )}
                  {updateInfo?.error && <span className="tag warn">检查受限</span>}
                </div>
              </div>
            </div>

            <div className="update-hero-actions">
              {onOpenWhatsNew && (
                <button
                  type="button"
                  className="btn ghost sm"
                  onClick={onOpenWhatsNew}
                >
                  <FileText size={13} strokeWidth={1.6} trigger="none" />
                  <span>查看本次更新日志</span>
                </button>
              )}

              <button
                type="button"
                className="btn secondary sm"
                disabled={checkingUpdate || installingUpdate || relaunchingUpdate}
                onClick={() => void onCheckUpdates(true)}
              >
                <RotateCw
                  size={13}
                  strokeWidth={1.6}
                  className={checkingUpdate ? 'run-icon' : undefined}
                  trigger="none"
                />
                <span>{checkingUpdate ? '检查中…' : '立即检查更新'}</span>
              </button>

              {readyUpdate && onPromptRestartUpdate && (
                <button
                  type="button"
                  className={`btn ${hasUpdate && latestVersion && !readyMatchesLatest ? 'secondary' : 'primary'} sm`}
                  disabled={relaunchingUpdate || installingUpdate}
                  onClick={onPromptRestartUpdate}
                >
                  {relaunchingUpdate ? (
                    <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                  ) : (
                    <RotateCw size={13} strokeWidth={1.6} trigger="none" />
                  )}
                  <span>
                    {relaunchingUpdate
                      ? '正在重启更新…'
                      : `已下载 ${formatVersionLabel(readyUpdate.version)} · 重启更新`}
                  </span>
                </button>
              )}

              {hasUpdate && latestVersion && !readyMatchesLatest && (
                <button
                  type="button"
                  className="btn primary sm"
                  disabled={installingUpdate || checkingUpdate || relaunchingUpdate}
                  onClick={() => void onInstallUpdate(updateInfo?.releaseTag || undefined)}
                >
                  {installingUpdate ? (
                    <LoaderCircle
                      size={13}
                      strokeWidth={1.6}
                      className="run-icon"
                      trigger="none"
                    />
                  ) : (
                    <Download size={13} strokeWidth={1.6} trigger="none" />
                  )}
                  <span>
                    {installingUpdate
                      ? '正在下载…'
                      : `下载更新 ${formatVersionLabel(latestVersion)}`}
                  </span>
                </button>
              )}
            </div>
          </div>

          {updateInfo?.error && (
            <>
              <div className="setting-divider" />
              <div className="update-banner warn">
                <CircleAlert size={14} strokeWidth={1.6} trigger="none" />
                <div className="update-banner-copy">
                  <div>{updateInfo.error}</div>
                  {hasAuthError && tokenManageUrl && (
                    <div className="update-banner-meta">
                      <a
                        href={tokenManageUrl}
                        target="_blank"
                        rel="noopener noreferrer"
                        onClick={(e) => {
                          e.preventDefault();
                          void openExternalUrl(tokenManageUrl).catch(() => {});
                        }}
                        style={{
                          display: 'inline-flex',
                          alignItems: 'center',
                          gap: 4,
                          color: 'inherit',
                          textDecoration: 'underline',
                        }}
                      >
                        <span>{tokenManageLabel}</span>
                        <ArrowUpRight size={11} strokeWidth={1.6} trigger="none" />
                      </a>
                    </div>
                  )}
                </div>
              </div>
            </>
          )}

          {showProgress && updateProgress && (
            <>
              <div className="setting-divider" />
              <div className="update-progress-box">
                <div className="update-progress-head">
                  <span className="update-progress-stage">
                    {installingUpdate && (
                      <LoaderCircle size={12} strokeWidth={1.6} className="run-icon" trigger="none" />
                    )}
                    <span>{progressStageLabel(updateProgress.stage)}</span>
                  </span>
                  <span className="update-progress-metrics mono">
                    {progressPct !== null ? `${Math.round(progressPct)}%` : '…'}
                    {updateProgress.downloadedBytes != null && (
                      <>
                        {' · '}
                        {formatBytes(updateProgress.downloadedBytes)}
                        {updateProgress.totalBytes != null
                          ? ` / ${formatBytes(updateProgress.totalBytes)}`
                          : ''}
                      </>
                    )}
                  </span>
                </div>
                <div
                  className="update-progress-track"
                  role="progressbar"
                  aria-valuenow={progressPct ?? undefined}
                  aria-valuemin={0}
                  aria-valuemax={100}
                >
                  <div
                    className={`update-progress-fill ${
                      progressPct === null ? 'indeterminate' : ''
                    } ${updateProgress.stage === 'error' ? 'warn' : ''}`}
                    style={progressPct !== null ? { width: `${progressPct}%` } : undefined}
                  />
                </div>
                {updateProgress.message && (
                  <div className="update-progress-msg">{updateProgress.message}</div>
                )}
              </div>
            </>
          )}

          {readyUpdate && (
            <>
              <div className="setting-divider" />
              <div className="update-banner ok update-ready-banner">
                <div className="update-ready-banner-main">
                  <CircleCheck size={14} strokeWidth={1.7} trigger="none" />
                  <div className="update-banner-copy">
                    <div>
                      已下载 {formatVersionLabel(readyUpdate.version)} 并准备就绪，重启后立即生效
                    </div>
                    <div className="update-banner-meta mono">
                      {readyUpdate.sha256Verified ? 'SHA-256 已校验通过' : '安装包已暂存就绪'}
                      {readyUpdate.installedPath ? ` · ${readyUpdate.installedPath}` : ''}
                    </div>
                  </div>
                </div>
                {onPromptRestartUpdate && (
                  <button
                    type="button"
                    className="btn primary xs"
                    disabled={relaunchingUpdate || installingUpdate}
                    onClick={onPromptRestartUpdate}
                  >
                    <RotateCw size={12} strokeWidth={1.7} trigger="none" />
                    <span>{relaunchingUpdate ? '重启中…' : '重启更新'}</span>
                  </button>
                )}
              </div>
            </>
          )}

          {installResult && (!readyUpdate || !installResult.ok) && (
            <>
              <div className="setting-divider" />
              <div className={`update-banner ${installResult.ok ? 'ok' : 'warn'}`}>
                {installResult.ok ? (
                  <CircleCheck size={14} strokeWidth={1.7} trigger="none" />
                ) : (
                  <CircleAlert size={14} strokeWidth={1.6} trigger="none" />
                )}
                <div className="update-banner-copy">
                  <div>{installResult.message}</div>
                  {(installResult.sha256Verified || installResult.downloadedPath) && (
                    <div className="update-banner-meta mono">
                      {installResult.sha256Verified ? 'SHA-256 已校验通过' : '未提供 SHA-256 校验'}
                      {installResult.installedPath
                        ? ` · 已安装：${installResult.installedPath}`
                        : installResult.downloadedPath
                        ? ` · 已下载：${installResult.downloadedPath}`
                        : ''}
                    </div>
                  )}
                </div>
              </div>
            </>
          )}

          {(updateInfo?.matchedAsset || updateInfo?.checkedAt) && (
            <>
              <div className="setting-divider" />
              <div className="update-meta-strip mono">
                {updateInfo.matchedAsset ? (
                  <span className="update-meta-item" title={updateInfo.matchedAsset.downloadUrl}>
                    <Package size={12} strokeWidth={1.6} trigger="none" />
                    <span>
                      {updateInfo.matchedAsset.name} ({formatBytes(updateInfo.matchedAsset.sizeBytes)})
                    </span>
                  </span>
                ) : (
                  <span className="update-meta-item">
                    <CloudDownload size={12} strokeWidth={1.6} trigger="none" />
                    <span>当前平台暂无匹配构建包</span>
                  </span>
                )}
                {updateInfo.matchedAsset?.sha256 && (
                  <span className="update-meta-item" title={updateInfo.matchedAsset.sha256}>
                    <ShieldCheck size={12} strokeWidth={1.6} trigger="none" />
                    <span>SHA256 {updateInfo.matchedAsset.sha256.slice(0, 12)}…</span>
                  </span>
                )}
                {updateInfo.checkedAt && (
                  <span className="update-meta-item update-meta-time">
                    上次检查：{formatDateTime(updateInfo.checkedAt)}
                  </span>
                )}
              </div>
            </>
          )}
        </div>
      </div>

      {/* 2. Release Notes Card */}
      {updateInfo && (updateInfo.releaseNotes?.trim() || updateInfo.releaseName?.trim()) && (
        <div className="setting-group">
          <div className="setting-group-head">
            <div className="setting-group-title">版本说明</div>
            <div className="update-notes-head-meta">
              {updateInfo.releaseTag && (
                <span className="tag mono">{updateInfo.releaseTag}</span>
              )}
              {updateInfo.publishedAt && (
                <span className="update-notes-date mono">
                  {formatDateTime(updateInfo.publishedAt)}
                </span>
              )}
              {safeReleaseHtmlUrl && (
                <a
                  className="btn ghost xs"
                  href={safeReleaseHtmlUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  onClick={(e) => {
                    e.preventDefault();
                    void openExternalUrl(safeReleaseHtmlUrl).catch(() => {});
                  }}
                >
                  <span>查看 Release</span>
                  <ArrowUpRight size={12} strokeWidth={1.6} trigger="none" />
                </a>
              )}
            </div>
          </div>

          <div className="studio-card update-notes-card">
            {updateInfo.releaseName && (
              <div className="update-notes-title">
                <FileText size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                <span>{updateInfo.releaseName}</span>
              </div>
            )}
            <div className="update-notes-body">
              {updateInfo.releaseNotes?.trim() ? (
                <MarkdownContent
                  text={updateInfo.releaseNotes}
                  className="update-release-md"
                  onOpenUrl={(url) => {
                    const safe = toSafeHttpUrl(url);
                    if (safe) void openExternalUrl(safe).catch(() => {});
                  }}
                />
              ) : (
                <p className="setting-row-hint">该版本未附带更新日志。</p>
              )}
            </div>
          </div>
        </div>
      )}

      {/* 3. Auto-Update Policy Toggles */}
      <div className="setting-group">
        <div className="setting-group-head">
          <div className="setting-group-title">更新策略</div>
        </div>
        <div className="studio-card">
          <div className="setting-row">
            <div className="setting-row-copy">
              <span className="setting-row-label">启动时及定时自动检测更新</span>
              <span className="setting-row-hint">
                启动 4 秒后与每 30 分钟静默查询更新源（默认 GitHub 静态 <code className="mono">latest.json</code>，零 API 限流），发现新版本后在标题栏轻提示。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={autoCheck}
              aria-label="启动时及定时自动检测更新"
              className="update-switch-btn"
              onClick={() =>
                void onUpdateSettings(
                  { ...settings, autoCheckUpdates: !autoCheck },
                  !autoCheck ? '已开启自动检测更新' : '已关闭自动检测更新',
                )
              }
            >
              <span className={`switch ${autoCheck ? 'on' : ''}`} aria-hidden="true">
                <span />
              </span>
            </button>
          </div>

          <div className="setting-divider" />

          <div className="setting-row">
            <div className="setting-row-copy">
              <span className="setting-row-label">检测到新版本时自动下载并更新</span>
              <span className="setting-row-hint">
                后台自动下载并校验匹配架构的 Release 包，就绪后弹框由你确认何时重启，不会自动强制重启。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={autoInstall}
              aria-label="检测到新版本时自动下载并更新"
              className="update-switch-btn"
              onClick={() =>
                void onUpdateSettings(
                  { ...settings, autoInstallUpdates: !autoInstall },
                  !autoInstall ? '已开启自动下载并更新' : '已关闭自动下载并更新',
                )
              }
            >
              <span className={`switch ${autoInstall ? 'on' : ''}`} aria-hidden="true">
                <span />
              </span>
            </button>
          </div>

          <div className="setting-divider" />

          <div className="setting-row">
            <div className="setting-row-copy">
              <span className="setting-row-label">包含预发布版本（Pre-release）</span>
              <span className="setting-row-hint">
                启用后会同时检测带有 <code className="mono">-alpha</code> / <code className="mono">-beta</code> / <code className="mono">-rc</code> 标签的预览发布。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={includePrerelease}
              aria-label="包含预发布版本（Pre-release）"
              className="update-switch-btn"
              onClick={() =>
                void onUpdateSettings(
                  { ...settings, updateIncludePrerelease: !includePrerelease },
                  !includePrerelease ? '已启用预发布版本检测' : '已切换为仅稳定版本',
                )
              }
            >
              <span className={`switch ${includePrerelease ? 'on' : ''}`} aria-hidden="true">
                <span />
              </span>
            </button>
          </div>
        </div>
      </div>

      {/* 4. Update Source Configuration (GitHub / Mirror / Self-Hosted Gitea) */}
      <SettingsDisclosure
        title="更新源设置（GitHub / 镜像 / 自托管 Gitea）"
        subtitle={`${updateSourceLabel(savedSourceKind)} · ${savedUrl} · ${savedRepo}`}
        forceOpen={sourceDirty}
      >
        <div className="studio-card" style={{ marginTop: 10 }}>
          <form className="update-source-form" onSubmit={(e) => void handleSaveSource(e)}>
            <div className="remote-host-config-grid update-source-grid">
              <label className="remote-field">
                <span>更新源地址（{updateSourceLabel(draftSourceKind)}）</span>
                <input
                  type="url"
                  className="field-input mono"
                  value={updateUrlDraft}
                  {...sourceIme.compositionProps}
                  onKeyDown={sourceIme.handleImeKeyDown}
                  onChange={(e) => setUpdateUrlDraft(e.target.value)}
                  placeholder={DEFAULT_UPDATE_URL}
                />
              </label>

              <label className="remote-field">
                <span>仓库路径</span>
                <input
                  type="text"
                  className="field-input mono"
                  value={updateRepoDraft}
                  {...sourceIme.compositionProps}
                  onKeyDown={sourceIme.handleImeKeyDown}
                  onChange={(e) => setUpdateRepoDraft(e.target.value)}
                  placeholder={DEFAULT_UPDATE_REPO}
                />
              </label>
            </div>

            <span className="setting-row-hint">
              支持 3 种更新源：官方 GitHub（<code className="mono">https://github.com</code>，稳定版直读静态 <code className="mono">latest.json</code> 零限流）、自定义 GitHub 镜像前缀（如 <code className="mono">https://mirror.example.com/https://github.com</code> 或直链 <code className="mono">.../latest.json</code>），以及自托管 Gitea（如 <code className="mono">https://git.example.com</code>）。
            </span>

            <label className="remote-field update-token-field">
              <span>访问 Token（私有仓库或预发布可选）</span>
              <div className="update-token-input-wrap">
                <input
                  type={showToken ? 'text' : 'password'}
                  className="field-input mono"
                  value={updateTokenDraft}
                  autoComplete="off"
                  spellCheck={false}
                  {...sourceIme.compositionProps}
                  onKeyDown={sourceIme.handleImeKeyDown}
                  onChange={(e) => setUpdateTokenDraft(e.target.value)}
                  placeholder={
                    draftSourceKind === 'github'
                      ? '公开 GitHub 仓库无需填写；私有仓或高频预发布可填 GitHub Token'
                      : draftSourceKind === 'github_mirror'
                      ? '仅当自定义镜像源需要 Bearer 鉴权时填写'
                      : '留空自动复用本机 Gitea / Git 凭据'
                  }
                />
                <button
                  type="button"
                  className="icon-btn sm"
                  aria-label={showToken ? '隐藏 Token' : '显示 Token'}
                  title={showToken ? '隐藏 Token' : '显示 Token'}
                  onClick={() => setShowToken((v) => !v)}
                >
                  {showToken ? (
                    <EyeOff size={13} strokeWidth={1.6} trigger="none" />
                  ) : (
                    <Eye size={13} strokeWidth={1.6} trigger="none" />
                  )}
                </button>
              </div>
              <span className="setting-row-hint">
                {draftSourceKind === 'gitea' ? (
                  <>
                    留空时会自动读取本机环境变量、<code className="mono">tea</code> CLI、<code className="mono">.netrc</code> 或 Git 凭据；如果 Gitea 开启了登录限制，在这里粘贴一个只读 Token（<code className="mono">read:repository</code>）保存后会自动复检。
                  </>
                ) : draftSourceKind === 'github_mirror' ? (
                  <>
                    出于安全隔离考虑，镜像源不会自动附带本机 <code className="mono">GITHUB_TOKEN</code> 或 Git 凭据，且跨主机重定向下载时绝不透传 <code className="mono">Authorization</code> 头。
                  </>
                ) : (
                  <>
                    默认公开仓库无需 Token（稳定通道 0 次 API 调用）。下载跳转至 GitHub CDN（<code className="mono">objects.githubusercontent.com</code>）时自动剥离鉴权头并全程流式校验 SHA-256。
                  </>
                )}
              </span>
            </label>

            <div className="update-source-foot">
              <button
                type="submit"
                className="btn primary sm"
                disabled={savingSource || !sourceDirty}
              >
                {savingSource ? (
                  <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                ) : (
                  <Check size={13} strokeWidth={1.7} trigger="none" />
                )}
                <span>{savingSource ? '保存中…' : '保存更新源配置'}</span>
              </button>
              {isCustomSource && (
                <button
                  type="button"
                  className="btn secondary sm"
                  disabled={savingSource}
                  onClick={() => void handleResetDefaultSource()}
                >
                  恢复默认 GitHub 源
                </button>
              )}
              {sourceDirty && (
                <button
                  type="button"
                  className="btn ghost sm"
                  onClick={() => {
                    setUpdateUrlDraft(savedUrl);
                    setUpdateRepoDraft(savedRepo);
                    setUpdateTokenDraft(savedToken);
                  }}
                >
                  还原修改
                </button>
              )}
            </div>
          </form>
        </div>
      </SettingsDisclosure>
    </div>
  );
}
