import React, { useMemo } from 'react';
import {
  ArrowUpRight,
  CircleAlert,
  CircleCheck,
  FileText,
  LoaderCircle,
  RotateCw,
  ShieldCheck,
  X,
} from 'kubai-icons-react/line';
import { openExternalUrl } from '../lib/ipc';
import {
  cleanVersionString,
  hasMeaningfulReleaseNotes,
  parseCategorizedReleaseNotes,
  toSafeHttpUrl,
  type ActiveWorkRestartSummary,
  type ReadyUpdateState,
  type ReleaseNoteCategory,
  type ResolvedVersionReleaseNotes,
} from '../lib/updaterFlow';
import { MarkdownContent } from './MarkdownContent';
import { DialogShell } from './motion/Overlays';

const handleSafeMarkdownUrl = (url: string) => {
  const safe = toSafeHttpUrl(url);
  if (safe) {
    void openExternalUrl(safe).catch(() => {});
  }
};

function formatShortDate(raw?: string | null): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (/^\d{4}-\d{2}-\d{2}$/.test(trimmed)) return trimmed;
  const d = new Date(trimmed);
  if (Number.isNaN(d.getTime())) return trimmed;
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, '0');
  const day = String(d.getDate()).padStart(2, '0');
  return `${y}-${m}-${day}`;
}

const CategorizedReleaseNotesList = React.memo(function CategorizedReleaseNotesList({
  categories,
  rawMarkdown,
}: {
  categories: ReleaseNoteCategory[];
  rawMarkdown: string;
}) {
  const renderedCategories = useMemo(
    () =>
      categories.map((cat) => ({
        key: cat.key,
        label: cat.label,
        count: cat.items.length,
        markdown: cat.items.map((item) => `- ${item}`).join('\n'),
      })),
    [categories],
  );

  if (renderedCategories.length > 0) {
    return (
      <div className="update-categories-list">
        {renderedCategories.map((cat) => (
          <section key={cat.key} className="update-category-block">
            <div className="update-category-head">
              <span className={`update-category-pill ${cat.key}`}>{cat.label}</span>
              <span className="update-category-count mono">{cat.count}</span>
            </div>
            <MarkdownContent
              text={cat.markdown}
              className="update-release-md update-category-md"
              onOpenUrl={handleSafeMarkdownUrl}
            />
          </section>
        ))}
      </div>
    );
  }
  return (
    <MarkdownContent
      text={rawMarkdown}
      className="update-release-md"
      onOpenUrl={handleSafeMarkdownUrl}
    />
  );
});

export interface UpdateRestartModalProps {
  open: boolean;
  readyUpdate: ReadyUpdateState | null;
  activeWork: ActiveWorkRestartSummary;
  relaunching: boolean;
  relaunchError?: string | null;
  onDefer: () => void;
  onConfirmRelaunch: () => void | Promise<void>;
}

export const UpdateRestartModal = React.memo(function UpdateRestartModal({
  open,
  readyUpdate,
  activeWork,
  relaunching,
  relaunchError = null,
  onDefer,
  onConfirmRelaunch,
}: UpdateRestartModalProps) {
  const version = cleanVersionString(readyUpdate?.version);
  const pubDate = formatShortDate(readyUpdate?.pubDate);
  const notes = readyUpdate?.notes?.trim() ?? '';
  const showNotesPreview = hasMeaningfulReleaseNotes(notes);
  const categories = useMemo(
    () => (showNotesPreview ? parseCategorizedReleaseNotes(notes) : []),
    [showNotesPreview, notes],
  );
  const safeHtmlUrl = toSafeHttpUrl(readyUpdate?.htmlUrl);

  return (
    <DialogShell
      open={open && Boolean(readyUpdate)}
      onClose={relaunching ? () => {} : onDefer}
      width={500}
      ariaLabel={version ? `Keel v${version} 已下载就绪` : '更新已下载就绪'}
      className="update-modal-card"
    >
      <div className="modal-head">
        <span className="modal-head-title">
          <RotateCw size={15} strokeWidth={1.65} color="var(--accent-signal)" trigger="none" />
          <span>{version ? `Keel v${version} 已下载就绪` : '新版本已下载就绪'}</span>
        </span>
        <button
          type="button"
          className="icon-btn action-icon"
          disabled={relaunching}
          onClick={onDefer}
          aria-label="稍后重启"
          title="稍后重启"
        >
          <X size={16} strokeWidth={1.6} />
        </button>
      </div>

      <div className="update-modal-body">
        <div className="update-modal-lead">
          <p className="update-modal-desc">
            {readyUpdate?.sha256Verified
              ? '安装包已完成下载并通过 SHA-256 校验。重启后将自动切换到新版本，你也可以先继续当前工作，稍后再重启。'
              : '安装包已完成下载并准备就绪。重启后将自动切换到新版本，你也可以先继续当前工作，稍后再重启。'}
          </p>
          <div className="update-modal-meta-row mono">
            {version && <span className="tag ok">v{version}</span>}
            {readyUpdate?.sha256Verified && (
              <span className="update-modal-meta-item">
                <ShieldCheck size={12} strokeWidth={1.6} trigger="none" />
                <span>SHA-256 已校验</span>
              </span>
            )}
            {pubDate && <span className="update-modal-meta-item">发布于 {pubDate}</span>}
          </div>
        </div>

        {activeWork.hasActiveWork && activeWork.label && (
          <div className="update-modal-notice warn" role="status">
            <CircleAlert size={14} strokeWidth={1.65} trigger="none" />
            <span>{activeWork.label}</span>
          </div>
        )}

        {relaunchError && (
          <div className="update-modal-notice danger" role="alert">
            <CircleAlert size={14} strokeWidth={1.65} trigger="none" />
            <span>重启更新失败：{relaunchError}</span>
          </div>
        )}

        {showNotesPreview && (
          <div className="update-modal-notes-wrap">
            <div className="update-modal-notes-label">更新摘要预览</div>
            <div className="update-modal-notes-scroll">
              <CategorizedReleaseNotesList categories={categories} rawMarkdown={notes} />
            </div>
          </div>
        )}
      </div>

      <div className="update-modal-foot">
        {safeHtmlUrl ? (
          <a
            className="btn ghost sm update-modal-ext-link"
            href={safeHtmlUrl}
            target="_blank"
            rel="noopener noreferrer"
            onClick={(e) => {
              e.preventDefault();
              void openExternalUrl(safeHtmlUrl).catch(() => {});
            }}
          >
            <span>查看 Release</span>
            <ArrowUpRight size={12} strokeWidth={1.6} trigger="none" />
          </a>
        ) : (
          <span />
        )}
        <div className="update-modal-foot-actions">
          <button
            type="button"
            className="btn secondary sm"
            disabled={relaunching}
            onClick={onDefer}
          >
            稍后重启
          </button>
          <button
            type="button"
            className="btn primary sm"
            disabled={relaunching}
            onClick={() => void onConfirmRelaunch()}
          >
            {relaunching ? (
              <LoaderCircle size={13} strokeWidth={1.7} className="run-icon" trigger="none" />
            ) : (
              <RotateCw size={13} strokeWidth={1.7} trigger="none" />
            )}
            <span>{relaunching ? '正在重启更新…' : '立即重启更新'}</span>
          </button>
        </div>
      </div>
    </DialogShell>
  );
});

export interface WhatsNewModalProps {
  open: boolean;
  mode: 'upgraded' | 'manual';
  resolved: ResolvedVersionReleaseNotes | null;
  loadingOnlineNotes?: boolean;
  onClose: () => void;
}

export const WhatsNewModal = React.memo(function WhatsNewModal({
  open,
  mode,
  resolved,
  loadingOnlineNotes = false,
  onClose,
}: WhatsNewModalProps) {
  const version = cleanVersionString(resolved?.version);
  const pubDate = formatShortDate(resolved?.pubDate);
  const safeHtmlUrl = toSafeHttpUrl(resolved?.htmlUrl);
  const title =
    mode === 'upgraded'
      ? `Keel v${version || '—'} 已更新`
      : `Keel v${version || '—'} 更新日志`;

  return (
    <DialogShell
      open={open && Boolean(resolved)}
      onClose={onClose}
      width={540}
      ariaLabel={title}
      className="update-modal-card whats-new-modal-card"
    >
      <div className="modal-head">
        <span className="modal-head-title">
          {mode === 'upgraded' ? (
            <CircleCheck size={15} strokeWidth={1.7} color="var(--ok)" trigger="none" />
          ) : (
            <FileText size={15} strokeWidth={1.65} color="var(--ink-secondary)" trigger="none" />
          )}
          <span>{title}</span>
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

      <div className="update-modal-body">
        <div className="update-modal-meta-row mono">
          {version && <span className="tag ok">v{version}</span>}
          {pubDate && <span className="update-modal-meta-item">发布日期 {pubDate}</span>}
          {resolved?.source === 'bundled' && (
            <span className="update-modal-meta-item">本地版本日志</span>
          )}
          {resolved?.source === 'cached' && (
            <span className="update-modal-meta-item">本次更新说明</span>
          )}
          {resolved?.source === 'online' && (
            <span className="update-modal-meta-item">在线 Release 说明</span>
          )}
        </div>

        <div className="update-modal-notes-wrap whats-new-notes-wrap">
          {loadingOnlineNotes ? (
            <div className="update-modal-loading">
              <LoaderCircle size={14} strokeWidth={1.6} className="run-icon" trigger="none" />
              <span>正在获取当前版本的更新说明…</span>
            </div>
          ) : resolved && resolved.notes.trim() ? (
            <div className="update-modal-notes-scroll whats-new-notes-scroll">
              <CategorizedReleaseNotesList
                categories={resolved.categories}
                rawMarkdown={resolved.notes}
              />
            </div>
          ) : (
            <p className="update-modal-empty">
              当前版本暂未附带结构化更新日志，可在 Gitea Release 页面查看完整提交记录。
            </p>
          )}
        </div>
      </div>

      <div className="update-modal-foot">
        {safeHtmlUrl ? (
          <a
            className="btn ghost sm update-modal-ext-link"
            href={safeHtmlUrl}
            target="_blank"
            rel="noopener noreferrer"
            onClick={(e) => {
              e.preventDefault();
              void openExternalUrl(safeHtmlUrl).catch(() => {});
            }}
          >
            <span>查看完整 Release</span>
            <ArrowUpRight size={12} strokeWidth={1.6} trigger="none" />
          </a>
        ) : (
          <span />
        )}
        <div className="update-modal-foot-actions">
          <button type="button" className="btn primary sm" onClick={onClose}>
            知道了
          </button>
        </div>
      </div>
    </DialogShell>
  );
});
