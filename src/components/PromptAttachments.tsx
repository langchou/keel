import React, { useEffect, useState } from 'react';
import { FileCode, Folder, Image as ImageIcon, X } from 'kubai-icons-react/line';
import {
  formatImagePlaceholder,
  isValidImageIndex,
  resolveImageIndexList,
  tokenizeUserTextWithImageRefs,
} from '../lib/imagePlaceholders';
import { ipc } from '../lib/ipc';
import type { PromptAttachment } from '../types/ipc';

const imagePreviewCache = new Map<string, string>();

export function formatDisplayPath(rawPath: string, repoPath?: string | null): string {
  const norm = rawPath.replace(/\\/g, '/');
  if (repoPath) {
    const repoNorm = repoPath.replace(/\\/g, '/').replace(/\/+$/, '');
    if (norm === repoNorm) return '.';
    if (norm.startsWith(`${repoNorm}/`)) {
      return norm.slice(repoNorm.length + 1);
    }
  }
  const parts = norm.split('/').filter(Boolean);
  if (parts.length <= 3) return norm;
  return `…/${parts.slice(-3).join('/')}`;
}

export function AttachmentImageThumb({
  att,
  size = 'md',
  badge,
  onClick,
}: {
  att: PromptAttachment;
  size?: 'sm' | 'md' | 'bubble';
  badge?: string | null;
  onClick?: () => void;
}) {
  const cached = att.previewDataUrl || imagePreviewCache.get(att.path) || null;
  const [src, setSrc] = useState<string | null>(cached);

  useEffect(() => {
    if (att.previewDataUrl) {
      imagePreviewCache.set(att.path, att.previewDataUrl);
      setSrc(att.previewDataUrl);
      return;
    }
    const hit = imagePreviewCache.get(att.path);
    if (hit) {
      setSrc(hit);
      return;
    }
    let alive = true;
    void ipc.readImagePreview(att.path).then((url) => {
      if (!alive || !url) return;
      imagePreviewCache.set(att.path, url);
      setSrc(url);
    });
    return () => {
      alive = false;
    };
  }, [att.path, att.previewDataUrl]);

  const cls = `att-thumb ${size}`;
  const badgeEl = badge ? (
    <span className={`att-thumb-badge size-${size}`} aria-hidden="true">
      {badge}
    </span>
  ) : null;

  if (!src) {
    return (
      <span className={`${cls} placeholder`} aria-hidden="true">
        <ImageIcon size={size === 'sm' ? 13 : 16} strokeWidth={1.6} trigger="none" />
        {badgeEl}
      </span>
    );
  }
  return onClick ? (
    <button
      type="button"
      className={`${cls} clickable`}
      title={badge ? `查看图片 ${badge} · ${att.path}` : `查看图片 ${att.path}`}
      onClick={onClick}
    >
      <img src={src} alt={att.name} />
      {badgeEl}
    </button>
  ) : (
    <span className={cls}>
      <img src={src} alt={att.name} />
      {badgeEl}
    </span>
  );
}

export const ComposerAttachmentsStrip = React.memo(function ComposerAttachmentsStrip({
  attachments,
  repoPath,
  onRemove,
  onPreviewImage,
  onInsertImageRef,
}: {
  attachments: PromptAttachment[];
  repoPath?: string | null;
  onRemove: (id: string) => void;
  onPreviewImage?: (att: PromptAttachment) => void;
  onInsertImageRef?: (imageIndex: number) => void;
}) {
  if (attachments.length === 0) return null;
  const imageIndexList = resolveImageIndexList(attachments);

  return (
    <div className="composer-attachments" aria-label="已附加文件与图片">
      {attachments.map((att, idx) => {
        if (att.kind === 'image') {
          const imageIndex = imageIndexList[idx] ?? 1;
          const placeholder = formatImagePlaceholder(imageIndex);
          const resolvedAtt =
            att.imageIndex === imageIndex ? att : { ...att, imageIndex };
          return (
            <div
              className="att-chip image"
              key={att.id}
              title={`${placeholder} · ${att.path}`}
            >
              <AttachmentImageThumb
                att={resolvedAtt}
                size="md"
                badge={`#${imageIndex}`}
                onClick={onPreviewImage ? () => onPreviewImage(resolvedAtt) : undefined}
              />
              <div className="att-chip-meta">
                <span className="att-chip-name">{att.name}</span>
                {onInsertImageRef ? (
                  <button
                    type="button"
                    className="att-chip-ref-btn"
                    title={`点击在当前光标处插入 ${placeholder}`}
                    aria-label={`在光标处插入 ${placeholder}`}
                    onClick={() => onInsertImageRef(imageIndex)}
                  >
                    插入 {placeholder}
                  </button>
                ) : (
                  <span className="att-chip-sub">图片 #{imageIndex}</span>
                )}
              </div>
              <button
                type="button"
                className="att-chip-del"
                aria-label={`移除图片 #${imageIndex} ${att.name}`}
                title={`移除图片 #${imageIndex}`}
                onClick={() => onRemove(att.id)}
              >
                <X size={11} strokeWidth={1.7} trigger="none" />
              </button>
            </div>
          );
        }

        const displayPath = formatDisplayPath(att.path, repoPath);
        return (
          <div className="att-chip file" key={att.id} title={`路径引用：${att.path}`}>
            {att.isDirectory ? (
              <Folder size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
            ) : (
              <FileCode size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
            )}
            <span className="att-chip-path">{displayPath}</span>
            <button
              type="button"
              className="att-chip-del"
              aria-label={`移除路径 ${att.name}`}
              title="移除"
              onClick={() => onRemove(att.id)}
            >
              <X size={11} strokeWidth={1.7} trigger="none" />
            </button>
          </div>
        );
      })}
    </div>
  );
});

export function ImageLightboxModal({
  att,
  onClose,
  onOpenFile,
}: {
  att: PromptAttachment | null;
  onClose: () => void;
  onOpenFile?: (path: string) => void;
}) {
  const [src, setSrc] = useState<string | null>(null);

  useEffect(() => {
    if (!att) {
      setSrc(null);
      return;
    }
    const hit = att.previewDataUrl || imagePreviewCache.get(att.path) || null;
    if (hit) {
      setSrc(hit);
      return;
    }
    let alive = true;
    void ipc.readImagePreview(att.path).then((url) => {
      if (!alive || !url) return;
      imagePreviewCache.set(att.path, url);
      setSrc(url);
    });
    return () => {
      alive = false;
    };
  }, [att]);

  useEffect(() => {
    if (!att) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [att, onClose]);

  if (!att) return null;

  return (
    <div
      className="att-lightbox-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label={`图片预览 ${att.name}`}
      onClick={onClose}
    >
      <div className="att-lightbox-card" onClick={(e) => e.stopPropagation()}>
        <div className="att-lightbox-head">
          <div className="att-lightbox-title-group">
            {isValidImageIndex(att.imageIndex) && (
              <span className="att-lightbox-badge">#{att.imageIndex}</span>
            )}
            <span className="att-lightbox-path" title={att.path}>
              {att.path}
            </span>
          </div>
          <div className="att-lightbox-actions">
            {onOpenFile && (
              <button
                type="button"
                className="btn secondary sm"
                onClick={() => {
                  onOpenFile(att.path);
                  onClose();
                }}
              >
                侧栏查看
              </button>
            )}
            <button
              type="button"
              className="icon-btn sm"
              aria-label="关闭预览"
              onClick={onClose}
            >
              <X size={14} strokeWidth={1.6} trigger="none" />
            </button>
          </div>
        </div>
        <div className="att-lightbox-body">
          {src ? (
            <img src={src} alt={att.name} />
          ) : (
            <div className="att-lightbox-empty">无法预览图片（本地路径：{att.path}）</div>
          )}
        </div>
      </div>
    </div>
  );
}

export function MessageAttachmentsRow({
  attachments,
  repoPath,
  onOpenFile,
  onPreviewImage,
}: {
  attachments?: PromptAttachment[];
  repoPath?: string | null;
  onOpenFile?: (localPath: string) => void;
  onPreviewImage?: (att: PromptAttachment) => void;
}) {
  if (!attachments || attachments.length === 0) return null;

  const resolvedList = resolveImageIndexList(attachments);
  const images: Array<{ att: PromptAttachment; imageIndex: number }> = [];
  const files: PromptAttachment[] = [];
  for (let i = 0; i < attachments.length; i += 1) {
    const att = attachments[i];
    if (att.kind === 'image') {
      images.push({ att, imageIndex: resolvedList[i] ?? 1 });
    } else {
      files.push(att);
    }
  }

  return (
    <div className="msg-attachments">
      {images.length > 0 && (
        <div className="msg-att-images">
          {images.map(({ att, imageIndex }) => {
            const resolvedAtt =
              att.imageIndex === imageIndex ? att : { ...att, imageIndex };
            return (
              <div
                className="msg-att-img-card"
                key={att.id}
                title={`${formatImagePlaceholder(imageIndex)} · ${att.path}`}
              >
                <AttachmentImageThumb
                  att={resolvedAtt}
                  size="bubble"
                  badge={`#${imageIndex}`}
                  onClick={onPreviewImage ? () => onPreviewImage(resolvedAtt) : undefined}
                />
              </div>
            );
          })}
        </div>
      )}
      {files.length > 0 && (
        <div className="msg-att-files">
          {files.map((att) => (
            <button
              key={att.id}
              type="button"
              className="msg-att-file-pill"
              title={`在右侧栏查看：${att.path}`}
              onClick={() => onOpenFile?.(att.path)}
            >
              {att.isDirectory ? (
                <Folder size={12} strokeWidth={1.6} trigger="none" />
              ) : (
                <FileCode size={12} strokeWidth={1.6} trigger="none" />
              )}
              <span>{formatDisplayPath(att.path, repoPath)}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

/**
 * Render user message text with lightweight inline badges for `[图片 #N]` references
 * that match an attached image in the message, preserving `@mentions`, inline `code`,
 * and lossless plain-text selection/copy.
 */
export function renderUserTextWithImageRefs(
  text: string,
  attachments?: readonly PromptAttachment[],
  onPreviewImage?: (att: PromptAttachment) => void,
): React.ReactNode {
  const tokens = tokenizeUserTextWithImageRefs(text);
  if (tokens.length === 0) return null;

  let imageByIndex: Map<number, PromptAttachment> | null = null;
  if (attachments && attachments.length > 0) {
    const hasImageRef = tokens.some((t) => t.kind === 'imageRef');
    if (hasImageRef) {
      const idxList = resolveImageIndexList(attachments);
      imageByIndex = new Map<number, PromptAttachment>();
      for (let i = 0; i < attachments.length; i += 1) {
        const att = attachments[i];
        const idx = idxList[i];
        if (att.kind !== 'image' || idx === null) continue;
        imageByIndex.set(idx, att.imageIndex === idx ? att : { ...att, imageIndex: idx });
      }
    }
  }

  return tokens.map((token, i) => {
    if (token.kind === 'code') {
      return <code key={i}>{token.value}</code>;
    }
    if (token.kind === 'mention') {
      return (
        <span key={i} className="mention-ink">
          {token.raw}
        </span>
      );
    }
    if (token.kind === 'imageRef') {
      const matched = imageByIndex?.get(token.imageIndex);
      if (!matched) {
        return <React.Fragment key={i}>{token.raw}</React.Fragment>;
      }
      if (onPreviewImage) {
        return (
          <span
            key={i}
            className="img-ref-pill is-clickable"
            title={`点击预览图片 #${token.imageIndex}（${matched.name}）`}
            onClick={(e) => {
              const sel = typeof window !== 'undefined' ? window.getSelection() : null;
              if (sel && sel.toString().length > 0) return;
              e.stopPropagation();
              onPreviewImage(matched);
            }}
          >
            {token.raw}
          </span>
        );
      }
      return (
        <span key={i} className="img-ref-pill">
          {token.raw}
        </span>
      );
    }
    return <React.Fragment key={i}>{token.raw}</React.Fragment>;
  });
}
