import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeftRight,
  Check,
  ChevronDown,
  Copy,
  FileCode,
  X,
} from 'kubai-icons-react/line';
import type { EngineId } from '../types/ipc';
import { MarkdownContent } from './MarkdownContent';
import { CollapseRegion } from './motion/CollapseRegion';
import { ENGINE_META, EngineLogo } from './VendorLogo';
import '../styles/resilience-perf-orca.css';

/* ============================================================================
   Rust-Aligned DTO (`src-tauri/src/acp/resilience.rs`, camelCase)
   ============================================================================ */

export interface EngineHandoffSummary {
  threadId: string;
  fromEngine: EngineId;
  toEngine: EngineId;
  turnCount: number;
  touchedFiles: string[];
  summaryMarkdown: string;
  promptPrefix: string;
  byteLen: number;
}

export interface EngineHandoffBannerProps {
  summary: EngineHandoffSummary;
  /** Whether the summary drawer starts expanded (default false) */
  defaultExpanded?: boolean;
  /** Optional handler to open a touched file chip inside Keel's FilePreviewPanel */
  onOpenFile?: (localPath: string) => void;
  /** Optional handler to open http(s) links in the system browser */
  onOpenUrl?: (url: string) => void;
  /** Optional quiet dismiss callback */
  onDismiss?: () => void;
  className?: string;
}

/* ============================================================================
   Helpers
   ============================================================================ */

const INITIAL_VISIBLE_FILES = 12;

function formatByteLen(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  return `${(bytes / 1024).toFixed(1)} KiB`;
}

function getFileDisplayName(filePath: string): string {
  const normalized = filePath.replace(/\\/g, '/');
  const parts = normalized.split('/').filter(Boolean);
  if (parts.length <= 2) return normalized;
  return `${parts[parts.length - 2]}/${parts[parts.length - 1]}`;
}

/* ============================================================================
   EngineHandoffBanner Component
   ============================================================================ */

export const EngineHandoffBanner = React.memo(function EngineHandoffBanner({
  summary,
  defaultExpanded = false,
  onOpenFile,
  onOpenUrl,
  onDismiss,
  className,
}: EngineHandoffBannerProps) {
  const [expanded, setExpanded] = useState<boolean>(defaultExpanded);
  const [showAllFiles, setShowAllFiles] = useState<boolean>(false);
  const [copied, setCopied] = useState<boolean>(false);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const fromName = ENGINE_META[summary.fromEngine]?.name ?? summary.fromEngine;
  const toName = ENGINE_META[summary.toEngine]?.name ?? summary.toEngine;
  const fileCount = summary.touchedFiles.length;
  const hiddenFileCount = Math.max(0, fileCount - INITIAL_VISIBLE_FILES);

  const visibleFiles = useMemo(() => {
    if (showAllFiles || hiddenFileCount === 0) return summary.touchedFiles;
    return summary.touchedFiles.slice(0, INITIAL_VISIBLE_FILES);
  }, [summary.touchedFiles, showAllFiles, hiddenFileCount]);

  const handleCopySummary = useCallback(() => {
    const content = summary.summaryMarkdown.trim() || summary.promptPrefix.trim();
    if (!content) return;
    void navigator.clipboard?.writeText(content).catch(() => {});
    setCopied(true);
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = window.setTimeout(() => {
      setCopied(false);
      copyTimerRef.current = null;
    }, 1800);
  }, [summary.summaryMarkdown, summary.promptPrefix]);

  return (
    <aside
      className={['ehb-shell', expanded ? 'expanded' : '', className ?? '']
        .filter(Boolean)
        .join(' ')}
      aria-label={`已从 ${fromName} 切换至 ${toName} 的上下文承接摘要`}
    >
      <div className={`ehb-capsule ${expanded ? 'expanded' : ''}`}>
        {/* Compact Frosted Header Trigger */}
        <div className="ehb-bar">
          <button
            type="button"
            className="ehb-trigger"
            aria-expanded={expanded}
            onClick={() => setExpanded((prev) => !prev)}
          >
            <span className="ehb-logos" aria-hidden="true">
              <span className="ehb-logo-chip">
                <EngineLogo engine={summary.fromEngine} size={13} />
              </span>
              <ArrowLeftRight size={11} strokeWidth={1.7} className="ehb-arrow" trigger="none" />
              <span className="ehb-logo-chip">
                <EngineLogo engine={summary.toEngine} size={13} />
              </span>
            </span>

            <span className="ehb-headline">
              已从 <strong className="ehb-engine-strong">{fromName}</strong> 切换至{' '}
              <strong className="ehb-engine-strong">{toName}</strong>
              <span className="ehb-dot" aria-hidden="true">
                ·
              </span>
              <span className="ehb-meta-inline">
                已承接上文摘要（
                <span className="mono">{summary.turnCount}</span> 轮 ·{' '}
                <span className="mono">{fileCount}</span> 个文件）
              </span>
            </span>

            <span className="ehb-toggle-cue">
              <span>{expanded ? '收起摘要' : '展开查看'}</span>
              <ChevronDown
                size={12.5}
                strokeWidth={1.75}
                className={`ehb-chev ${expanded ? 'open' : ''}`}
                trigger="none"
              />
            </span>
          </button>

          {onDismiss && (
            <button
              type="button"
              className="ehb-dismiss"
              aria-label="隐藏引擎切换摘要"
              title="隐藏"
              onClick={onDismiss}
            >
              <X size={12.5} strokeWidth={1.7} trigger="none" />
            </button>
          )}
        </div>

        {/* Expanded Summary Body */}
        <CollapseRegion open={expanded}>
          <div className="ehb-drawer">
            <div className="ehb-drawer-meta">
              <span className="ehb-drawer-note">
                已将以下压缩上下文注入新引擎会话 ·{' '}
                <span className="mono">{formatByteLen(summary.byteLen)}</span>
              </span>
              <button
                type="button"
                className="ehb-copy-btn"
                onClick={handleCopySummary}
                title="复制承接摘要 Markdown"
              >
                {copied ? (
                  <>
                    <Check size={11.5} strokeWidth={1.85} trigger="none" />
                    <span>已复制</span>
                  </>
                ) : (
                  <>
                    <Copy size={11.5} strokeWidth={1.7} trigger="none" />
                    <span>复制摘要</span>
                  </>
                )}
              </button>
            </div>

            {/* Touched File Chips */}
            {fileCount > 0 && (
              <div className="ehb-files-block">
                <div className="ehb-files-label">
                  涉及文件 <span className="mono">({fileCount})</span>
                </div>
                <div className="ehb-files-list">
                  {visibleFiles.map((filePath) =>
                    onOpenFile ? (
                      <button
                        key={filePath}
                        type="button"
                        className="ehb-file-chip interactive mono"
                        title={filePath}
                        onClick={() => onOpenFile(filePath)}
                      >
                        <FileCode size={11.5} strokeWidth={1.65} trigger="none" />
                        <span>{getFileDisplayName(filePath)}</span>
                      </button>
                    ) : (
                      <span key={filePath} className="ehb-file-chip mono" title={filePath}>
                        <FileCode size={11.5} strokeWidth={1.65} trigger="none" />
                        <span>{getFileDisplayName(filePath)}</span>
                      </span>
                    ),
                  )}
                  {hiddenFileCount > 0 && (
                    <button
                      type="button"
                      className="ehb-file-more mono"
                      onClick={() => setShowAllFiles((prev) => !prev)}
                    >
                      {showAllFiles ? '收起文件列表' : `+${hiddenFileCount} 更多`}
                    </button>
                  )}
                </div>
              </div>
            )}

            {/* Rehydration Summary Markdown */}
            <div className="ehb-markdown-box">
              {summary.summaryMarkdown.trim() ? (
                <MarkdownContent
                  text={summary.summaryMarkdown}
                  onOpenFile={onOpenFile}
                  onOpenUrl={onOpenUrl}
                />
              ) : (
                <p className="ehb-empty-summary">暂无可展示的摘要文本。</p>
              )}
            </div>
          </div>
        </CollapseRegion>
      </div>
    </aside>
  );
});
