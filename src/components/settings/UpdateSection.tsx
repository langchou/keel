import React, { useEffect, useState, useSyncExternalStore } from 'react';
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
  GitBranch,
  Globe,
  KeyRound,
  LoaderCircle,
  Lock,
  Package,
  RotateCw,
  Server,
  ShieldCheck,
} from 'lucide-react';
import { APP_BUILD_VERSION } from '../../lib/appVersion';
import { formatDaemonRuntimeSummary } from '../../lib/daemonUiModel';
import { useImeGuard } from '../../lib/ime';
import { ipc, openExternalUrl } from '../../lib/ipc';
import { getDaemonRuntime } from '../../lib/transport';
import { isSameVersion, toSafeHttpUrl, type ReadyUpdateState } from '../../lib/updaterFlow';
import type {
  AppSettings,
  RuntimeDiagnostics,
  UpdateCheckResult,
  UpdateInstallResult,
  UpdateProgressEvent,
} from '../../types/ipc';
import { MarkdownContent } from '../MarkdownContent';
import { matchesSearchQuery, useExtSettings } from './extSettings';
import { ADVANCED_SEARCH_HAYSTACKS } from './settingsRoutes';
import { SettingsDisclosure } from './SettingsDisclosure';

const DEFAULT_UPDATE_URL = 'https://github.com';
const DEFAULT_UPDATE_REPO = 'langchou/keel';
const BRANCH_PRESETS = ['main', 'master', 'develop'] as const;

type UpdateSourceKind = 'github' | 'github_mirror' | 'gitea';
type AutoUpdateTriState = 'manual' | 'auto_notify' | 'auto_download';

const AUTO_UPDATE_OPTIONS: ReadonlyArray<{ id: AutoUpdateTriState; label: string }> = [
  { id: 'manual', label: '手动检查' },
  { id: 'auto_notify', label: '自动提醒' },
  { id: 'auto_download', label: '自动下载待重启' },
];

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
  searchQuery?: string;
  forceOpenAdvanced?: boolean;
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
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
  advancedBadge?: React.ReactNode;
  advancedActions?: React.ReactNode;
  diagnosticsNode?: React.ReactNode;
  usageNode?: React.ReactNode;
}

export function UpdateSection({
  settings,
  diagnostics,
  searchQuery = '',
  forceOpenAdvanced = false,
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
  onNotify,
  advancedBadge,
  advancedActions,
  diagnosticsNode,
  usageNode,
}: UpdateSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [branchDraft, setBranchDraft] = useState(() => ext.defaultBaseBranch);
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
  const [restartingDaemon, setRestartingDaemon] = useState(false);
  const sourceIme = useImeGuard();

  const daemonRuntime = getDaemonRuntime();
  const daemonSnapshot = useSyncExternalStore(
    daemonRuntime.subscribeSnapshot,
    daemonRuntime.getSnapshot,
    daemonRuntime.getSnapshot,
  );
  const embeddedKernelFallback = Boolean(settings.embeddedKernelFallback);
  const canRestartDaemon =
    daemonSnapshot.mode === 'daemon' && Boolean(daemonSnapshot.daemonStatus?.running);

  useEffect(() => {
    void daemonRuntime.refreshStatus().catch(() => {});
  }, [daemonRuntime]);

  const handleRestartDaemon = async () => {
    if (restartingDaemon) return;
    setRestartingDaemon(true);
    try {
      const next = await ipc.hostDaemonDrainRestart(false);
      if (next.draining) {
        onNotify?.(
          next.activeTurns > 0
            ? `后台引擎已进入排空模式，将在当前 ${next.activeTurns} 个任务结束后自动切换`
            : '后台引擎已进入排空模式，即将自动切换',
          'emerald',
        );
      } else {
        onNotify?.(
          next.pid ? `后台引擎已重启（PID ${next.pid}）` : '后台引擎已完成重启',
          'emerald',
        );
      }
    } catch (err) {
      onNotify?.(
        `重启后台引擎失败：${String(err).replace(/^Error:\s*/, '')}`,
        'amber',
      );
    } finally {
      setRestartingDaemon(false);
    }
  };

  useEffect(() => {
    setBranchDraft(ext.defaultBaseBranch);
  }, [ext.defaultBaseBranch]);

  useEffect(() => {
    setUpdateUrlDraft(settings.updateGiteaUrl || DEFAULT_UPDATE_URL);
    setUpdateRepoDraft(settings.updateGiteaRepo || DEFAULT_UPDATE_REPO);
    setUpdateTokenDraft(settings.updateGiteaToken ?? '');
  }, [settings.updateGiteaUrl, settings.updateGiteaRepo, settings.updateGiteaToken]);

  const autoCheck = settings.autoCheckUpdates !== false;
  const autoInstall = Boolean(settings.autoInstallUpdates);
  const autoUpdateMode: AutoUpdateTriState = !autoCheck
    ? 'manual'
    : autoInstall
    ? 'auto_download'
    : 'auto_notify';
  const includePrerelease = Boolean(settings.updateIncludePrerelease);

  const savedUrl =
    (settings.updateGiteaUrl || DEFAULT_UPDATE_URL).trim().replace(/\/+$/, '') ||
    DEFAULT_UPDATE_URL;
  const savedRepo =
    (settings.updateGiteaRepo || DEFAULT_UPDATE_REPO).trim().replace(/^\/+|\/+$/g, '') ||
    DEFAULT_UPDATE_REPO;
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

  const handleSaveBranch = (e: React.FormEvent) => {
    e.preventDefault();
    if (sourceIme.isComposingOrRecent()) return;
    const cleaned = branchDraft.trim() || 'main';
    setBranchDraft(cleaned);
    updateExt({ defaultBaseBranch: cleaned });
    onNotify?.(`默认基准分支已设为 ${cleaned}`, 'emerald');
  };

  const handleSelectAutoUpdateMode = (mode: AutoUpdateTriState) => {
    if (mode === autoUpdateMode) return;
    const nextCheck = mode !== 'manual';
    const nextInstall = mode === 'auto_download';
    const label = AUTO_UPDATE_OPTIONS.find((o) => o.id === mode)?.label ?? mode;
    void onUpdateSettings(
      {
        ...settings,
        autoCheckUpdates: nextCheck,
        autoInstallUpdates: nextInstall,
      },
      `自动更新策略已设为「${label}」`,
    );
  };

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
        '已保存更新源配置，正在复检…',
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
        '已恢复默认 GitHub 更新源，正在复检…',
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
    installingUpdate || (updateProgress !== null && updateProgress.stage !== 'idle');

  const coreMatch = matchesSearchQuery(
    searchQuery,
    'git branch 默认基准分支 main master develop updates release version auto 更新 版本 自动',
  );
  const advancedMatch = matchesSearchQuery(searchQuery, ADVANCED_SEARCH_HAYSTACKS.systemAdvanced);

  return (
    <div className="ks-stack">
      {/* Card 2: Git Default Base Branch & Software Updates (2 first-screen controls) */}
      <section className="ks-section" id="ks-anchor-updates">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">Git 与软件更新</h3>
              {updateInfo && (
                <span
                  className={`ks-count-pill mono ${auth.kind === 'warn' ? 'warn' : ''}`}
                  title={`鉴权来源：${updateInfo.authSource}`}
                >
                  {auth.kind === 'git' ? (
                    <KeyRound size={11} strokeWidth={1.6} />
                  ) : auth.kind === 'token' || auth.kind === 'warn' ? (
                    <Lock size={11} strokeWidth={1.6} />
                  ) : (
                    <Globe size={11} strokeWidth={1.6} />
                  )}
                  <span>{auth.label}</span>
                </span>
              )}
            </div>
          </div>
        </div>

        <div className={`ks-card ${coreMatch ? 'search-match' : ''}`}>
          {/* 1. Single-row Git Default Base Branch */}
          <form className="ks-row" id="ks-anchor-git" onSubmit={handleSaveBranch}>
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <GitBranch size={15} strokeWidth={1.6} />
              </span>
              <div className="ks-row-copy">
                <span className="ks-row-label">Git 默认基准分支</span>
                <span className="ks-row-desc">仓库未单独配置分支时，新建工作树的默认基线。</span>
              </div>
            </div>
            <div className="ks-row-control ks-branch-control">
              <div className="ks-chip-list">
                {BRANCH_PRESETS.map((b) => (
                  <button
                    key={b}
                    type="button"
                    className={`ks-search-chip mono ${ext.defaultBaseBranch === b ? 'active' : ''}`}
                    onClick={() => {
                      setBranchDraft(b);
                      updateExt({ defaultBaseBranch: b });
                      onNotify?.(`默认基准分支已设为 ${b}`, 'emerald');
                    }}
                  >
                    {b}
                  </button>
                ))}
              </div>
              <input
                type="text"
                className="ks-input mono ks-branch-input"
                value={branchDraft}
                onChange={(e) => setBranchDraft(e.target.value)}
                placeholder="main"
                aria-label="Git 默认基准分支"
                {...sourceIme.compositionProps}
                onKeyDown={sourceIme.handleImeKeyDown}
              />
              {branchDraft.trim() !== ext.defaultBaseBranch && (
                <button type="submit" className="btn primary xs">
                  <Check size={12} strokeWidth={1.7} />
                  <span>保存</span>
                </button>
              )}
            </div>
          </form>

          {/* 2. Version Status & Actions */}
          <div className="ks-row column">
            <div className="update-hero-row" style={{ width: '100%' }}>
              <div className="update-version-grid">
                <div className="update-version-cell">
                  <span className="update-version-label">当前版本</span>
                  <span className="update-version-num mono">
                    {formatVersionLabel(currentVersion)}
                  </span>
                </div>
                <span className="update-version-sep" aria-hidden="true">
                  →
                </span>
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
                  <button type="button" className="btn ghost sm" onClick={onOpenWhatsNew}>
                    <FileText size={13} strokeWidth={1.6} />
                    <span>更新日志</span>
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
                  />
                  <span>{checkingUpdate ? '检查中…' : '检查更新'}</span>
                </button>

                {readyUpdate && onPromptRestartUpdate && (
                  <button
                    type="button"
                    className={`btn ${
                      hasUpdate && latestVersion && !readyMatchesLatest ? 'secondary' : 'primary'
                    } sm`}
                    disabled={relaunchingUpdate || installingUpdate}
                    onClick={onPromptRestartUpdate}
                  >
                    {relaunchingUpdate ? (
                      <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" />
                    ) : (
                      <RotateCw size={13} strokeWidth={1.6} />
                    )}
                    <span>
                      {relaunchingUpdate
                        ? '正在重启…'
                        : `重启更新 ${formatVersionLabel(readyUpdate.version)}`}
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
                      <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" />
                    ) : (
                      <Download size={13} strokeWidth={1.6} />
                    )}
                    <span>
                      {installingUpdate
                        ? '下载中…'
                        : `下载 ${formatVersionLabel(latestVersion)}`}
                    </span>
                  </button>
                )}
              </div>
            </div>

            {updateInfo?.error && (
              <div className="update-banner warn">
                <CircleAlert size={14} strokeWidth={1.6} />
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
                        <ArrowUpRight size={11} strokeWidth={1.6} />
                      </a>
                    </div>
                  )}
                </div>
              </div>
            )}

            {showProgress && updateProgress && (
              <div className="update-progress-box">
                <div className="update-progress-head">
                  <span className="update-progress-stage">
                    {installingUpdate && (
                      <LoaderCircle size={12} strokeWidth={1.6} className="run-icon" />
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
            )}

            {readyUpdate && (
              <div className="update-banner ok update-ready-banner">
                <div className="update-ready-banner-main">
                  <CircleCheck size={14} strokeWidth={1.7} />
                  <div className="update-banner-copy">
                    <div>
                      已下载 {formatVersionLabel(readyUpdate.version)}，重启后立即生效
                    </div>
                    <div className="update-banner-meta mono">
                      {readyUpdate.sha256Verified ? 'SHA-256 校验通过' : '安装包已就绪'}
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
                    <RotateCw size={12} strokeWidth={1.7} />
                    <span>{relaunchingUpdate ? '重启中…' : '重启更新'}</span>
                  </button>
                )}
              </div>
            )}

            {installResult && (!readyUpdate || !installResult.ok) && (
              <div className={`update-banner ${installResult.ok ? 'ok' : 'warn'}`}>
                {installResult.ok ? (
                  <CircleCheck size={14} strokeWidth={1.7} />
                ) : (
                  <CircleAlert size={14} strokeWidth={1.6} />
                )}
                <div className="update-banner-copy">
                  <div>{installResult.message}</div>
                </div>
              </div>
            )}

            {(updateInfo?.matchedAsset || updateInfo?.checkedAt) && (
              <div className="update-meta-strip mono">
                {updateInfo.matchedAsset ? (
                  <span className="update-meta-item" title={updateInfo.matchedAsset.downloadUrl}>
                    <Package size={12} strokeWidth={1.6} />
                    <span>
                      {updateInfo.matchedAsset.name} (
                      {formatBytes(updateInfo.matchedAsset.sizeBytes)})
                    </span>
                  </span>
                ) : (
                  <span className="update-meta-item">
                    <CloudDownload size={12} strokeWidth={1.6} />
                    <span>当前平台暂无匹配包</span>
                  </span>
                )}
                {updateInfo.matchedAsset?.sha256 && (
                  <span className="update-meta-item" title={updateInfo.matchedAsset.sha256}>
                    <ShieldCheck size={12} strokeWidth={1.6} />
                    <span>SHA256 {updateInfo.matchedAsset.sha256.slice(0, 12)}…</span>
                  </span>
                )}
                {updateInfo.checkedAt && (
                  <span className="update-meta-item update-meta-time">
                    上次检查：{formatDateTime(updateInfo.checkedAt)}
                  </span>
                )}
              </div>
            )}
          </div>

          {/* 3. Merged 3-state Auto-Update Selector */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">自动更新策略</span>
              <span className="ks-row-desc">控制定时检查与后台下载行为，绝不强制自动重启。</span>
            </div>
            <div className="ks-segmented" role="radiogroup" aria-label="自动更新策略">
              {AUTO_UPDATE_OPTIONS.map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={autoUpdateMode === opt.id}
                  className={`ks-seg-btn ${autoUpdateMode === opt.id ? 'active' : ''}`}
                  onClick={() => handleSelectAutoUpdateMode(opt.id)}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>
        </div>
      </section>

      {/* Dynamic Release Notes (only rendered when available) */}
      {updateInfo && (updateInfo.releaseNotes?.trim() || updateInfo.releaseName?.trim()) && (
        <section className="ks-section">
          <div className="ks-section-head">
            <div className="ks-section-head-copy">
              <div className="ks-section-title-row">
                <h3 className="ks-section-title">版本说明</h3>
                {updateInfo.releaseTag && (
                  <span className="ks-count-pill mono">{updateInfo.releaseTag}</span>
                )}
              </div>
            </div>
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
                <ArrowUpRight size={12} strokeWidth={1.6} />
              </a>
            )}
          </div>

          <div className="ks-card update-notes-card">
            {updateInfo.releaseName && (
              <div className="update-notes-title">
                <FileText size={13} strokeWidth={1.6} color="var(--ink-muted)" />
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
        </section>
      )}

      {/* Bottom Disclosure: Advanced (Pre-release, Custom Update Source, Usage & Diagnostics) */}
      <SettingsDisclosure
        id="ks-anchor-diagnostics"
        title="高级：更新源、预发布与开发者诊断"
        subtitle={`${updateSourceLabel(savedSourceKind)} · 自举沙箱、DevTools 与内核日志`}
        badge={advancedBadge}
        actions={advancedActions}
        forceOpen={forceOpenAdvanced || advancedMatch || sourceDirty}
        highlighted={advancedMatch}
      >
        <div className="ks-stack">
          <div className="ks-card">
            <div className="ks-row">
              <div className="ks-row-copy">
                <span className="ks-row-label">包含预发布版本（Pre-release）</span>
                <span className="ks-row-desc">同时检测 alpha / beta / rc 预览发布通道。</span>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={includePrerelease}
                aria-label="包含预发布版本（Pre-release）"
                className={`ks-switch ${includePrerelease ? 'on' : ''}`}
                onClick={() =>
                  void onUpdateSettings(
                    { ...settings, updateIncludePrerelease: !includePrerelease },
                    !includePrerelease ? '已启用预发布版本检测' : '已切换为仅稳定版本',
                  )
                }
              >
                <span className="ks-switch-thumb" />
              </button>
            </div>

            <form className="ks-row column" onSubmit={(e) => void handleSaveSource(e)}>
              <div className="ks-field-grid-2">
                <label className="ks-field-block">
                  <span className="ks-field-label">
                    更新源地址（{updateSourceLabel(draftSourceKind)}）
                  </span>
                  <input
                    type="url"
                    className="ks-input mono"
                    value={updateUrlDraft}
                    {...sourceIme.compositionProps}
                    onKeyDown={sourceIme.handleImeKeyDown}
                    onChange={(e) => setUpdateUrlDraft(e.target.value)}
                    placeholder={DEFAULT_UPDATE_URL}
                  />
                </label>

                <label className="ks-field-block">
                  <span className="ks-field-label">仓库路径</span>
                  <input
                    type="text"
                    className="ks-input mono"
                    value={updateRepoDraft}
                    {...sourceIme.compositionProps}
                    onKeyDown={sourceIme.handleImeKeyDown}
                    onChange={(e) => setUpdateRepoDraft(e.target.value)}
                    placeholder={DEFAULT_UPDATE_REPO}
                  />
                </label>
              </div>

              <label className="ks-field-block">
                <span className="ks-field-label">访问 Token（私有源可选，不写入明文 config.toml）</span>
                <div className="update-token-input-wrap">
                  <input
                    type={showToken ? 'text' : 'password'}
                    className="ks-input mono"
                    value={updateTokenDraft}
                    autoComplete="off"
                    spellCheck={false}
                    {...sourceIme.compositionProps}
                    onKeyDown={sourceIme.handleImeKeyDown}
                    onChange={(e) => setUpdateTokenDraft(e.target.value)}
                    placeholder={
                      draftSourceKind === 'github'
                        ? '公开 GitHub 仓库无需填写'
                        : draftSourceKind === 'github_mirror'
                        ? '仅当镜像源要求 Bearer 鉴权时填写'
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
                      <EyeOff size={13} strokeWidth={1.6} />
                    ) : (
                      <Eye size={13} strokeWidth={1.6} />
                    )}
                  </button>
                </div>
              </label>

              <div className="update-source-foot">
                <button
                  type="submit"
                  className="btn primary sm"
                  disabled={savingSource || !sourceDirty}
                >
                  {savingSource ? (
                    <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" />
                  ) : (
                    <Check size={13} strokeWidth={1.7} />
                  )}
                  <span>{savingSource ? '保存中…' : '保存更新源'}</span>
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

          <div className="ks-card">
            <div className="ks-row">
              <div className="ks-engine-head-left">
                <span className="ks-engine-tile">
                  <Server size={15} strokeWidth={1.6} />
                </span>
                <div className="ks-row-copy">
                  <span className="ks-row-label">后台内核运行态</span>
                  <span className="ks-row-desc mono">
                    {formatDaemonRuntimeSummary(daemonSnapshot)}
                  </span>
                </div>
              </div>
              <div className="ks-row-control">
                <button
                  type="button"
                  className="btn secondary xs"
                  disabled={restartingDaemon || !canRestartDaemon}
                  title={
                    canRestartDaemon
                      ? '排空当前任务并重启独立常驻 keeld 后台引擎'
                      : daemonSnapshot.mode === 'daemon'
                      ? '后台引擎正在重连中，请稍候再试'
                      : '当前处于单进程内嵌模式，无需单独重启后台引擎'
                  }
                  onClick={() => void handleRestartDaemon()}
                >
                  <RotateCw size={12} strokeWidth={1.6} />
                  <span>{restartingDaemon ? '重启中…' : '重启后台引擎'}</span>
                </button>
              </div>
            </div>

            <div className="ks-row">
              <div className="ks-row-copy">
                <span className="ks-row-label">回退单进程内嵌内核模式（重启生效）</span>
                <span className="ks-row-desc">
                  默认由独立 keeld 后台常驻，关窗销毁界面不中断任务；开启后退回单进程模式。
                </span>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={embeddedKernelFallback}
                aria-label="回退单进程内嵌内核模式（重启生效）"
                className={`ks-switch ${embeddedKernelFallback ? 'on' : ''}`}
                onClick={() => {
                  const next = !embeddedKernelFallback;
                  void onUpdateSettings(
                    { ...settings, embeddedKernelFallback: next },
                    next
                      ? '已开启单进程内嵌内核模式，重启 Keel 后生效'
                      : '已恢复独立常驻 keeld 守护模式，重启 Keel 后生效',
                  );
                }}
              >
                <span className="ks-switch-thumb" />
              </button>
            </div>
          </div>

          {diagnosticsNode}
          {usageNode}
        </div>
      </SettingsDisclosure>
    </div>
  );
}
