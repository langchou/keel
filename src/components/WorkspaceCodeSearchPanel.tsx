import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ipc } from '../lib/ipc';
import {
  AtSign,
  ChevronDown,
  ChevronRight,
  ChevronsDownUp,
  ChevronsUpDown,
  CircleAlert,
  FileCode,
  FileText,
  Filter,
  ListTree,
  LoaderCircle,
  Search,
  SearchX,
  X,
  Zap,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../lib/ime';
import '../styles/orca-polish-search.css';

/* =========================================================================
 * Exported Types (1:1 camelCase parity with Rust DTOs)
 * ========================================================================= */

export interface CodeSearchRequest {
  rootPath: string;
  query: string;
  caseSensitive?: boolean;
  useRegex?: boolean;
  fileGlob?: string;
  maxResults?: number;
}

export interface CodeSearchMatch {
  line: number;
  column: number;
  lineText: string;
  matchStart: number;
  matchEnd: number;
}

export interface CodeSearchFileGroup {
  path: string;
  relativePath: string;
  matchCount: number;
  matches: CodeSearchMatch[];
}

export interface CodeSearchResponse {
  rootPath: string;
  query: string;
  engine: 'ripgrep' | 'builtin';
  totalMatches: number;
  truncated: boolean;
  durationMs: number;
  files: CodeSearchFileGroup[];
}

export type CodeSymbolKind =
  | 'function'
  | 'class'
  | 'struct'
  | 'enum'
  | 'trait'
  | 'interface'
  | 'type'
  | 'const'
  | 'heading';

export interface CodeSymbolItem {
  name: string;
  kind: CodeSymbolKind;
  line: number;
  detail: string;
}

export interface WorkspaceCodeSearchPanelProps {
  rootPath?: string | null;
  initialQuery?: string;
  maxResults?: number;
  onSearch?: (req: CodeSearchRequest) => Promise<CodeSearchResponse>;
  onOpenFileAtLine: (absPath: string, line: number, column?: number) => void;
  onReferenceLineInChat?: (relPath: string, line: number, lineText: string) => void;
  className?: string;
}

export interface FileSymbolOutlineBarProps {
  filePath?: string | null;
  repoRoot?: string | null;
  symbols?: CodeSymbolItem[];
  activeLine?: number | null;
  loading?: boolean;
  onLoadSymbols?: (path: string, repoRoot?: string | null) => Promise<CodeSymbolItem[]>;
  onJumpToLine: (line: number, symbol: CodeSymbolItem) => void;
  className?: string;
}

/* =========================================================================
 * Constants & Helpers
 * ========================================================================= */

const SEARCH_DEBOUNCE_MS = 180;
const DEFAULT_MAX_RESULTS = 200;
const INLINE_SYMBOL_CHIP_LIMIT = 24;

const GLOB_PRESETS: ReadonlyArray<{ label: string; glob: string }> = [
  { label: 'TS', glob: '*.ts, *.tsx' },
  { label: 'Rust', glob: '*.rs' },
  { label: 'MD', glob: '*.md' },
];

const CODE_EXTENSIONS = new Set([
  'ts',
  'tsx',
  'mts',
  'cts',
  'js',
  'jsx',
  'mjs',
  'cjs',
  'rs',
  'py',
  'go',
  'swift',
  'java',
  'kt',
  'c',
  'cc',
  'cpp',
  'h',
  'hpp',
  'css',
  'scss',
  'html',
  'json',
  'toml',
  'yaml',
  'yml',
  'sh',
  'sql',
]);

async function defaultInvokeCodeSearch(req: CodeSearchRequest): Promise<CodeSearchResponse> {
  return ipc.workspaceSearchContent(req);
}

async function defaultInvokeFileSymbols(
  path: string,
  repoRoot?: string | null,
): Promise<CodeSymbolItem[]> {
  return ipc.workspaceFileSymbols(path, repoRoot ?? null);
}

function splitRelativePath(relativePath: string): { fileName: string; dirPath: string } {
  const normalized = relativePath.replace(/\\/g, '/');
  const slashIdx = normalized.lastIndexOf('/');
  if (slashIdx < 0) {
    return { fileName: normalized, dirPath: '' };
  }
  return {
    fileName: normalized.slice(slashIdx + 1),
    dirPath: normalized.slice(0, slashIdx),
  };
}

function isCodeFilePath(path: string): boolean {
  const dot = path.lastIndexOf('.');
  if (dot < 0) return false;
  return CODE_EXTENSIONS.has(path.slice(dot + 1).toLowerCase());
}

function renderHighlightedLine(match: CodeSearchMatch): React.ReactNode {
  const text = match.lineText;
  const start = Math.max(0, Math.min(match.matchStart, text.length));
  const end = Math.max(start, Math.min(match.matchEnd, text.length));
  if (end <= start) {
    return text;
  }
  return (
    <>
      {text.slice(0, start)}
      <mark className="wcs-mark">{text.slice(start, end)}</mark>
      {text.slice(end)}
    </>
  );
}

function symbolKindBadgeLabel(kind: CodeSymbolKind, detail: string): string {
  switch (kind) {
    case 'function':
      return 'fn';
    case 'class':
      return 'cls';
    case 'struct':
      return 'str';
    case 'enum':
      return 'enm';
    case 'trait':
      return 'trt';
    case 'interface':
      return 'ifc';
    case 'type':
      return 'typ';
    case 'const':
      return 'val';
    case 'heading': {
      const trimmed = detail.trim();
      if (/^H[1-4]$/.test(trimmed)) return trimmed;
      return '#';
    }
  }
}

/* =========================================================================
 * WorkspaceCodeSearchPanel
 * ========================================================================= */

export function WorkspaceCodeSearchPanel({
  rootPath,
  initialQuery = '',
  maxResults = DEFAULT_MAX_RESULTS,
  onSearch,
  onOpenFileAtLine,
  onReferenceLineInChat,
  className,
}: WorkspaceCodeSearchPanelProps) {
  const [query, setQuery] = useState(initialQuery);
  const [caseSensitive, setCaseSensitive] = useState(false);
  const [useRegex, setUseRegex] = useState(false);
  const [fileGlob, setFileGlob] = useState('');

  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [response, setResponse] = useState<CodeSearchResponse | null>(null);
  const [collapsedFiles, setCollapsedFiles] = useState<Set<string>>(() => new Set());
  const [composingTick, setComposingTick] = useState(0);

  const queryInputRef = useRef<HTMLInputElement | null>(null);
  const debounceRef = useRef<number | null>(null);
  const requestSeqRef = useRef(0);

  const queryIme = useImeGuard();
  const globIme = useImeGuard();

  const normalizedRoot = rootPath?.trim() ?? '';

  // Sync external initialQuery updates cleanly.
  useEffect(() => {
    if (initialQuery) {
      setQuery(initialQuery);
    }
  }, [initialQuery]);

  // Clear stale search state if workspace switches.
  useEffect(() => {
    setResponse(null);
    setError(null);
    setCollapsedFiles(new Set());
  }, [normalizedRoot]);

  const executeSearch = useCallback(
    async (
      targetQuery: string,
      opts: {
        caseSensitive: boolean;
        useRegex: boolean;
        fileGlob: string;
      },
    ) => {
      const seq = ++requestSeqRef.current;

      if (!normalizedRoot) {
        setLoading(false);
        setResponse(null);
        setError(null);
        return;
      }

      if (!targetQuery.trim()) {
        setLoading(false);
        setResponse(null);
        setError(null);
        return;
      }

      setLoading(true);
      setError(null);

      const req: CodeSearchRequest = {
        rootPath: normalizedRoot,
        query: targetQuery,
        caseSensitive: opts.caseSensitive,
        useRegex: opts.useRegex,
        fileGlob: opts.fileGlob.trim() || undefined,
        maxResults,
      };

      try {
        const searchFn = onSearch ?? defaultInvokeCodeSearch;
        const result = await searchFn(req);
        if (seq !== requestSeqRef.current) return;
        setResponse(result);
        setCollapsedFiles(new Set());
        setError(null);
      } catch (err) {
        if (seq !== requestSeqRef.current) return;
        const message = err instanceof Error ? err.message : String(err);
        setError(message);
      } finally {
        if (seq === requestSeqRef.current) {
          setLoading(false);
        }
      }
    },
    [maxResults, normalizedRoot, onSearch],
  );

  // 180ms debounced search; pauses while IME composition is active and resumes immediately on compositionEnd.
  useEffect(() => {
    if (debounceRef.current !== null) {
      window.clearTimeout(debounceRef.current);
      debounceRef.current = null;
    }

    if (queryIme.isComposingNow() || globIme.isComposingNow()) {
      return;
    }

    if (!normalizedRoot || !query.trim()) {
      requestSeqRef.current += 1;
      setLoading(false);
      setResponse(null);
      setError(null);
      return;
    }

    debounceRef.current = window.setTimeout(() => {
      debounceRef.current = null;
      void executeSearch(query, { caseSensitive, useRegex, fileGlob });
    }, SEARCH_DEBOUNCE_MS);

    return () => {
      if (debounceRef.current !== null) {
        window.clearTimeout(debounceRef.current);
        debounceRef.current = null;
      }
    };
  }, [
    caseSensitive,
    composingTick,
    executeSearch,
    fileGlob,
    globIme,
    normalizedRoot,
    query,
    queryIme,
    useRegex,
  ]);

  const handleQueryKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLInputElement>) => {
      if (queryIme.handleImeKeyDown(e)) return;
      if (e.key === 'Enter') {
        e.preventDefault();
        if (debounceRef.current !== null) {
          window.clearTimeout(debounceRef.current);
          debounceRef.current = null;
        }
        void executeSearch(query, { caseSensitive, useRegex, fileGlob });
      } else if (e.key === 'Escape') {
        if (query) {
          e.preventDefault();
          setQuery('');
        }
      }
    },
    [caseSensitive, executeSearch, fileGlob, query, queryIme, useRegex],
  );

  const handleGlobKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLInputElement>) => {
      if (globIme.handleImeKeyDown(e)) return;
      if (e.key === 'Enter') {
        e.preventDefault();
        if (debounceRef.current !== null) {
          window.clearTimeout(debounceRef.current);
          debounceRef.current = null;
        }
        void executeSearch(query, { caseSensitive, useRegex, fileGlob });
      } else if (e.key === 'Escape' && fileGlob) {
        e.preventDefault();
        setFileGlob('');
      }
    },
    [caseSensitive, executeSearch, fileGlob, globIme, query, useRegex],
  );

  const toggleFileCollapsed = useCallback((relativePath: string) => {
    setCollapsedFiles((prev) => {
      const next = new Set(prev);
      if (next.has(relativePath)) {
        next.delete(relativePath);
      } else {
        next.add(relativePath);
      }
      return next;
    });
  }, []);

  const allCollapsed = useMemo(() => {
    if (!response || response.files.length === 0) return false;
    return collapsedFiles.size >= response.files.length;
  }, [collapsedFiles.size, response]);

  const handleToggleCollapseAll = useCallback(() => {
    if (!response || response.files.length === 0) return;
    if (allCollapsed) {
      setCollapsedFiles(new Set());
    } else {
      setCollapsedFiles(new Set(response.files.map((f) => f.relativePath)));
    }
  }, [allCollapsed, response]);

  const handleResetFilters = useCallback(() => {
    setCaseSensitive(false);
    setUseRegex(false);
    setFileGlob('');
  }, []);

  const hasActiveFilters = caseSensitive || useRegex || fileGlob.trim().length > 0;

  return (
    <div className={className ? `wcs-shell ${className}` : 'wcs-shell'}>
      {/* ── Search Controls ── */}
      <div className="wcs-header">
        <div className="wcs-input-box">
          <span className="wcs-input-icon" aria-hidden="true">
            {loading ? (
              <LoaderCircle size={14} className="wcs-spin" />
            ) : (
              <Search size={14} />
            )}
          </span>
          <input
            ref={queryInputRef}
            type="text"
            className="wcs-input"
            value={query}
            placeholder={normalizedRoot ? '搜索工作区代码…' : '请先选择工作区'}
            disabled={!normalizedRoot}
            aria-label="搜索工作区代码"
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={handleQueryKeyDown}
            onCompositionStart={queryIme.compositionProps.onCompositionStart}
            onCompositionUpdate={queryIme.compositionProps.onCompositionUpdate}
            onBeforeInput={queryIme.compositionProps.onBeforeInput}
            onCompositionEnd={() => {
              queryIme.compositionProps.onCompositionEnd();
              setComposingTick((t) => t + 1);
            }}
            onKeyUp={queryIme.compositionProps.onKeyUp}
          />
          {query && (
            <button
              type="button"
              className="wcs-clear-btn"
              title="清空搜索"
              aria-label="清空搜索"
              onClick={() => {
                setQuery('');
                queryInputRef.current?.focus();
              }}
            >
              <X size={12} />
            </button>
          )}
          <div className="wcs-flag-group" role="group" aria-label="匹配选项">
            <button
              type="button"
              className={caseSensitive ? 'wcs-pill-toggle is-active' : 'wcs-pill-toggle'}
              aria-pressed={caseSensitive}
              title="区分大小写 (Aa)"
              onClick={() => setCaseSensitive((v) => !v)}
            >
              Aa
            </button>
            <button
              type="button"
              className={useRegex ? 'wcs-pill-toggle is-active' : 'wcs-pill-toggle'}
              aria-pressed={useRegex}
              title="正则表达式 (.*)"
              onClick={() => setUseRegex((v) => !v)}
            >
              .*
            </button>
          </div>
        </div>

        {/* ── File Glob Filter Bar ── */}
        <div className="wcs-glob-row">
          <div className="wcs-glob-box">
            <span className="wcs-input-icon" aria-hidden="true">
              <Filter size={12} />
            </span>
            <input
              type="text"
              className="wcs-input wcs-input-mono"
              value={fileGlob}
              placeholder="文件过滤，如 *.ts, *.rs, !*.test.ts"
              disabled={!normalizedRoot}
              aria-label="文件过滤 glob"
              onChange={(e) => setFileGlob(e.target.value)}
              onKeyDown={handleGlobKeyDown}
              onCompositionStart={globIme.compositionProps.onCompositionStart}
              onCompositionUpdate={globIme.compositionProps.onCompositionUpdate}
              onBeforeInput={globIme.compositionProps.onBeforeInput}
              onCompositionEnd={() => {
                globIme.compositionProps.onCompositionEnd();
                setComposingTick((t) => t + 1);
              }}
              onKeyUp={globIme.compositionProps.onKeyUp}
            />
            {fileGlob && (
              <button
                type="button"
                className="wcs-clear-btn"
                title="清空文件过滤"
                aria-label="清空文件过滤"
                onClick={() => setFileGlob('')}
              >
                <X size={11} />
              </button>
            )}
          </div>
          <div className="wcs-glob-presets" aria-label="常用文件过滤">
            {GLOB_PRESETS.map((preset) => {
              const active = fileGlob.trim() === preset.glob;
              return (
                <button
                  key={preset.label}
                  type="button"
                  className={active ? 'wcs-glob-chip is-active' : 'wcs-glob-chip'}
                  disabled={!normalizedRoot}
                  title={`仅搜索 ${preset.glob}`}
                  onClick={() => setFileGlob(active ? '' : preset.glob)}
                >
                  {preset.label}
                </button>
              );
            })}
          </div>
        </div>
      </div>

      {/* ── Summary & Engine Strip ── */}
      {response && (
        <div className="wcs-meta-bar">
          <div className="wcs-meta-left">
            <span className="wcs-meta-count">
              {response.totalMatches} 处匹配 · {response.files.length} 个文件
            </span>
            <span className="wcs-meta-dur">{response.durationMs} ms</span>
            {response.truncated && (
              <span className="wcs-truncated-pill" title="已达到结果上限，请缩小搜索范围">
                已截断
              </span>
            )}
          </div>
          <div className="wcs-meta-right">
            <span
              className={
                response.engine === 'ripgrep'
                  ? 'wcs-engine-badge is-rg'
                  : 'wcs-engine-badge'
              }
              title={
                response.engine === 'ripgrep'
                  ? '由原生 ripgrep (rg) 驱动'
                  : '由纯 Rust 内置引擎驱动'
              }
            >
              {response.engine === 'ripgrep' && <Zap size={10} />}
              {response.engine === 'ripgrep' ? 'ripgrep' : '内置'}
            </span>
            {response.files.length > 0 && (
              <button
                type="button"
                className="wcs-collapse-btn"
                title={allCollapsed ? '展开全部文件' : '折叠全部文件'}
                aria-label={allCollapsed ? '展开全部文件' : '折叠全部文件'}
                onClick={handleToggleCollapseAll}
              >
                {allCollapsed ? <ChevronsUpDown size={13} /> : <ChevronsDownUp size={13} />}
              </button>
            )}
          </div>
        </div>
      )}

      {/* ── Inline Error ── */}
      {error && (
        <div className="wcs-error" role="alert">
          <CircleAlert size={14} className="wcs-error-icon" />
          <span>{error}</span>
        </div>
      )}

      {/* ── Results / Empty / Idle Body ── */}
      {!normalizedRoot ? (
        <div className="wcs-empty">
          <div className="wcs-empty-icon">
            <Search size={16} />
          </div>
          <div className="wcs-empty-title">尚未选择工作区</div>
          <div className="wcs-empty-hint">
            打开或关联本地仓库后，可在此极速检索全部源码并跳转到精确行号。
          </div>
        </div>
      ) : !query.trim() ? (
        <div className="wcs-empty">
          <div className="wcs-empty-icon">
            <Search size={16} />
          </div>
          <div className="wcs-empty-title">工作区全文检索</div>
          <div className="wcs-empty-hint">
            支持区分大小写、正则与 glob 过滤；自动遵循 .gitignore 并跳过密钥与二进制文件。
          </div>
        </div>
      ) : response && response.files.length === 0 && !loading && !error ? (
        <div className="wcs-empty">
          <div className="wcs-empty-icon">
            <SearchX size={16} />
          </div>
          <div className="wcs-empty-title">未找到匹配结果</div>
          <div className="wcs-empty-hint">
            尝试调整关键字或放宽匹配条件。
          </div>
          {hasActiveFilters && (
            <button
              type="button"
              className="wcs-empty-action"
              onClick={handleResetFilters}
            >
              重置筛选条件
            </button>
          )}
        </div>
      ) : (
        <div className="wcs-results" role="tree" aria-label="代码搜索结果">
          {response?.files.map((group) => {
            const collapsed = collapsedFiles.has(group.relativePath);
            const { fileName, dirPath } = splitRelativePath(group.relativePath);
            const codeLike = isCodeFilePath(fileName);

            return (
              <div
                key={group.relativePath}
                className="wcs-file-group"
                role="treeitem"
                aria-expanded={!collapsed}
              >
                <button
                  type="button"
                  className="wcs-file-header"
                  onClick={() => toggleFileCollapsed(group.relativePath)}
                  title={group.relativePath}
                >
                  <span className="wcs-file-chevron" aria-hidden="true">
                    {collapsed ? <ChevronRight size={13} /> : <ChevronDown size={13} />}
                  </span>
                  <span className="wcs-file-icon" aria-hidden="true">
                    {codeLike ? <FileCode size={13} /> : <FileText size={13} />}
                  </span>
                  <span className="wcs-file-path-wrap">
                    <span className="wcs-file-name">{fileName}</span>
                    {dirPath && <span className="wcs-file-dir">{dirPath}</span>}
                  </span>
                  <span className="wcs-file-count">{group.matchCount}</span>
                </button>

                {!collapsed && (
                  <div className="wcs-match-list" role="group">
                    {group.matches.map((match, idx) => (
                      <div
                        key={`${group.relativePath}:${match.line}:${match.column}:${idx}`}
                        role="button"
                        tabIndex={0}
                        className="wcs-match-row"
                        title={`${group.relativePath}:${match.line}:${match.column}`}
                        onClick={() => onOpenFileAtLine(group.path, match.line, match.column)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' || e.key === ' ') {
                            e.preventDefault();
                            onOpenFileAtLine(group.path, match.line, match.column);
                          }
                        }}
                      >
                        <span className="wcs-line-num">{match.line}</span>
                        <span className="wcs-line-code">{renderHighlightedLine(match)}</span>
                        {onReferenceLineInChat && (
                          <button
                            type="button"
                            className="wcs-ref-btn"
                            title={`引用 ${group.relativePath}:${match.line} 到对话`}
                            onClick={(e) => {
                              e.stopPropagation();
                              onReferenceLineInChat(
                                group.relativePath,
                                match.line,
                                match.lineText,
                              );
                            }}
                          >
                            <AtSign size={11} />
                            <span>引用到对话</span>
                          </button>
                        )}
                      </div>
                    ))}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

/* =========================================================================
 * FileSymbolOutlineBar — Compact Horizontal + Dropdown Outline for FilePreviewPanel
 * ========================================================================= */

export function FileSymbolOutlineBar({
  filePath,
  repoRoot,
  symbols: controlledSymbols,
  activeLine,
  loading: controlledLoading,
  onLoadSymbols,
  onJumpToLine,
  className,
}: FileSymbolOutlineBarProps) {
  const [fetchedSymbols, setFetchedSymbols] = useState<CodeSymbolItem[]>([]);
  const [fetching, setFetching] = useState(false);
  const [open, setOpen] = useState(false);
  const [filterText, setFilterText] = useState('');
  const [highlightIndex, setHighlightIndex] = useState(0);

  const barRef = useRef<HTMLDivElement | null>(null);
  const filterInputRef = useRef<HTMLInputElement | null>(null);
  const fetchSeqRef = useRef(0);
  const filterIme = useImeGuard();

  const isControlled = controlledSymbols !== undefined;

  useEffect(() => {
    if (isControlled) return;
    const targetPath = filePath?.trim() ?? '';
    if (!targetPath) {
      setFetchedSymbols([]);
      setFetching(false);
      return;
    }

    const seq = ++fetchSeqRef.current;
    setFetching(true);
    const loader = onLoadSymbols ?? defaultInvokeFileSymbols;
    void loader(targetPath, repoRoot)
      .then((items) => {
        if (seq !== fetchSeqRef.current) return;
        setFetchedSymbols(Array.isArray(items) ? items : []);
      })
      .catch(() => {
        if (seq !== fetchSeqRef.current) return;
        setFetchedSymbols([]);
      })
      .finally(() => {
        if (seq === fetchSeqRef.current) {
          setFetching(false);
        }
      });
  }, [filePath, isControlled, onLoadSymbols, repoRoot]);

  // Close dropdown on file change
  useEffect(() => {
    setOpen(false);
    setFilterText('');
    setHighlightIndex(0);
  }, [filePath]);

  // Close dropdown on click outside
  useEffect(() => {
    if (!open) return;
    const handlePointerDown = (e: MouseEvent) => {
      if (barRef.current && !barRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    document.addEventListener('mousedown', handlePointerDown);
    return () => {
      document.removeEventListener('mousedown', handlePointerDown);
    };
  }, [open]);

  // Focus quick filter input when popover opens
  useEffect(() => {
    if (open) {
      window.setTimeout(() => filterInputRef.current?.focus(), 0);
    }
  }, [open]);

  const symbols = isControlled ? controlledSymbols : fetchedSymbols;
  const isLoading = controlledLoading ?? fetching;

  // Determine active symbol nearest to (and <=) activeLine
  const activeSymbolIndex = useMemo(() => {
    if (!activeLine || symbols.length === 0) return -1;
    let best = -1;
    for (let i = 0; i < symbols.length; i += 1) {
      if (symbols[i].line <= activeLine) {
        best = i;
      } else {
        break;
      }
    }
    return best;
  }, [activeLine, symbols]);

  const activeSymbol = activeSymbolIndex >= 0 ? symbols[activeSymbolIndex] : null;

  const filteredSymbols = useMemo(() => {
    const q = filterText.trim().toLowerCase();
    if (!q) return symbols;
    return symbols.filter(
      (sym) =>
        sym.name.toLowerCase().includes(q) ||
        sym.kind.toLowerCase().includes(q) ||
        sym.detail.toLowerCase().includes(q),
    );
  }, [filterText, symbols]);

  useEffect(() => {
    setHighlightIndex(0);
  }, [filterText, open]);

  const selectSymbol = useCallback(
    (sym: CodeSymbolItem) => {
      onJumpToLine(sym.line, sym);
      setOpen(false);
      setFilterText('');
    },
    [onJumpToLine],
  );

  const handleFilterKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLInputElement>) => {
      if (filterIme.handleImeKeyDown(e)) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        setOpen(false);
      } else if (e.key === 'ArrowDown') {
        e.preventDefault();
        setHighlightIndex((prev) =>
          filteredSymbols.length === 0 ? 0 : (prev + 1) % filteredSymbols.length,
        );
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        setHighlightIndex((prev) =>
          filteredSymbols.length === 0
            ? 0
            : (prev - 1 + filteredSymbols.length) % filteredSymbols.length,
        );
      } else if (e.key === 'Enter') {
        e.preventDefault();
        const chosen = filteredSymbols[highlightIndex];
        if (chosen) {
          selectSymbol(chosen);
        }
      }
    },
    [filterIme, filteredSymbols, highlightIndex, selectSymbol],
  );

  if (!isLoading && symbols.length === 0) {
    return null;
  }

  const inlineChips = symbols.slice(0, INLINE_SYMBOL_CHIP_LIMIT);
  const hiddenCount = Math.max(0, symbols.length - inlineChips.length);

  return (
    <div
      ref={barRef}
      className={className ? `fso-bar ${className}` : 'fso-bar'}
      aria-label="文件符号大纲"
    >
      <button
        type="button"
        className={open ? 'fso-trigger is-open' : 'fso-trigger'}
        aria-expanded={open}
        aria-haspopup="listbox"
        title="打开符号大纲列表"
        onClick={() => setOpen((v) => !v)}
      >
        {isLoading ? (
          <LoaderCircle size={12} className="wcs-spin" />
        ) : (
          <ListTree size={12} />
        )}
        <span className="fso-trigger-label">
          {activeSymbol ? activeSymbol.name : '符号大纲'}
        </span>
        {symbols.length > 0 && (
          <span className="fso-trigger-count">{symbols.length}</span>
        )}
        <ChevronDown size={11} />
      </button>

      {/* Compact Horizontal Symbol Chips */}
      <div className="fso-strip" role="navigation" aria-label="快捷符号跳转">
        {inlineChips.map((sym, idx) => {
          const isActive = activeSymbolIndex === idx;
          return (
            <button
              key={`${sym.kind}:${sym.name}:${sym.line}:${idx}`}
              type="button"
              className={isActive ? 'fso-chip is-active' : 'fso-chip'}
              title={`${sym.detail || sym.name} (L${sym.line})`}
              onClick={() => onJumpToLine(sym.line, sym)}
            >
              <span className={`fso-kind-badge fso-kind-${sym.kind}`}>
                {symbolKindBadgeLabel(sym.kind, sym.detail)}
              </span>
              <span className="fso-chip-name">{sym.name}</span>
            </button>
          );
        })}
        {hiddenCount > 0 && (
          <button
            type="button"
            className="fso-more-pill"
            title={`查看全部 ${symbols.length} 个符号`}
            onClick={() => setOpen(true)}
          >
            +{hiddenCount}
          </button>
        )}
      </div>

      {/* Searchable Dropdown Outline */}
      {open && (
        <div className="fso-popover" role="dialog" aria-label="符号快速跳转">
          <div className="fso-popover-search">
            <Search size={12} className="wcs-input-icon" />
            <input
              ref={filterInputRef}
              type="text"
              className="fso-popover-input"
              value={filterText}
              placeholder="筛选符号名称或类型…"
              aria-label="筛选符号"
              onChange={(e) => setFilterText(e.target.value)}
              onKeyDown={handleFilterKeyDown}
              {...filterIme.compositionProps}
            />
            {filterText && (
              <button
                type="button"
                className="wcs-clear-btn"
                aria-label="清空筛选"
                onClick={() => setFilterText('')}
              >
                <X size={11} />
              </button>
            )}
          </div>
          <div className="fso-popover-list" role="listbox">
            {filteredSymbols.length === 0 ? (
              <div className="fso-popover-empty">未找到匹配符号</div>
            ) : (
              filteredSymbols.map((sym, idx) => {
                const isActive = activeSymbol?.line === sym.line && activeSymbol.name === sym.name;
                const isHighlighted = idx === highlightIndex;
                const itemClass = [
                  'fso-item',
                  isActive ? 'is-active' : '',
                  isHighlighted ? 'is-highlighted' : '',
                ]
                  .filter(Boolean)
                  .join(' ');
                return (
                  <button
                    key={`${sym.kind}:${sym.name}:${sym.line}:${idx}`}
                    type="button"
                    role="option"
                    aria-selected={isActive}
                    className={itemClass}
                    onMouseEnter={() => setHighlightIndex(idx)}
                    onClick={() => selectSymbol(sym)}
                  >
                    <span className={`fso-kind-badge fso-kind-${sym.kind}`}>
                      {symbolKindBadgeLabel(sym.kind, sym.detail)}
                    </span>
                    <span className="fso-item-main">
                      <span className="fso-item-name">{sym.name}</span>
                      {sym.detail && sym.detail !== sym.name && (
                        <span className="fso-item-detail">{sym.detail}</span>
                      )}
                    </span>
                    <span className="fso-item-line">L{sym.line}</span>
                  </button>
                );
              })
            )}
          </div>
        </div>
      )}
    </div>
  );
}
