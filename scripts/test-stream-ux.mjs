import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import ts from 'typescript';
import { highlightCodeHtml } from '../src/lib/markdownHighlight.ts';
import {
  formatCacheTooltip,
  formatCompactTokens,
  formatDurationMs,
  formatMetricsBreakdownTooltip,
  formatTps,
  formatTtft,
  hasVisibleTurnMetrics,
} from '../src/lib/telemetry.ts';

const ROOT = path.resolve(import.meta.dirname, '..');

function readRepoFile(relPath) {
  return fs.readFileSync(path.join(ROOT, relPath), 'utf8');
}

function parseTsx(relPath) {
  const src = readRepoFile(relPath);
  const sf = ts.createSourceFile(
    relPath,
    src,
    ts.ScriptTarget.Latest,
    true,
    ts.ScriptKind.TSX,
  );
  return { src, sf };
}

/**
 * Extract named top-level function/const declarations from a `.tsx` file via TypeScript AST,
 * transpile them cleanly, and bind them in-memory for real runtime behavioral testing
 * without needing a bundler or CSS loader.
 */
function loadPureHelpersFromTsx(relPath, names, injectedBindings = {}) {
  const { src, sf } = parseTsx(relPath);
  const nameSet = new Set(names);
  const snippets = [];

  for (const stmt of sf.statements) {
    if (ts.isFunctionDeclaration(stmt) && stmt.name && nameSet.has(stmt.name.text)) {
      snippets.push(src.slice(stmt.getStart(sf), stmt.getEnd()).replace(/^export\s+/, ''));
    } else if (ts.isVariableStatement(stmt)) {
      const matched = stmt.declarationList.declarations.some(
        (d) => ts.isIdentifier(d.name) && nameSet.has(d.name.text),
      );
      if (matched) {
        snippets.push(src.slice(stmt.getStart(sf), stmt.getEnd()).replace(/^export\s+/, ''));
      }
    }
  }

  const combinedTs = `${snippets.join('\n\n')}\nreturn { ${names.join(', ')} };`;
  const transpiled = ts.transpileModule(combinedTs, {
    compilerOptions: {
      target: ts.ScriptTarget.ES2022,
      module: ts.ModuleKind.None,
    },
  }).outputText;

  const argNames = Object.keys(injectedBindings);
  const argVals = Object.values(injectedBindings);
  const factory = new Function(...argNames, transpiled);
  return factory(...argVals);
}

/* ============================================================================
   1. Streaming CodeBlockView Line-Level DOM Stability & WrapText
   ============================================================================ */

test('splitHtmlIntoBalancedLines balances nested spans across multi-line comments, strings, and unclosed EOF tags', () => {
  const { splitHtmlIntoBalancedLines } = loadPureHelpersFromTsx(
    'src/components/MarkdownContent.tsx',
    ['splitHtmlIntoBalancedLines'],
  );

  const html =
    '<span class="hljs-comment">/* line 1\n * <span class="hljs-doctag">@param</span> line 2\n */</span>\n<span class="hljs-keyword">const</span> x = 1;';
  const lines = splitHtmlIntoBalancedLines(html);
  assert.equal(lines.length, 4);

  // Every line must have equal counts of opening <span ...> and closing </span>
  for (const [idx, line] of lines.entries()) {
    const opens = (line.match(/<span\b[^>]*>/g) ?? []).length;
    const closes = (line.match(/<\/span>/g) ?? []).length;
    assert.equal(opens, closes, `Line ${idx} has unbalanced <span> tags: ${line}`);
  }
  assert.ok(lines[0].includes('hljs-comment'));
  assert.ok(lines[1].includes('hljs-comment') && lines[1].includes('hljs-doctag'));
  assert.ok(lines[2].includes('hljs-comment'));
  assert.ok(lines[3].includes('hljs-keyword'));

  // Unclosed EOF tag must be closed safely
  const dangling = splitHtmlIntoBalancedLines('<span class="hljs-string">unclosed');
  assert.equal(dangling.length, 1);
  assert.equal(dangling[0], '<span class="hljs-string">unclosed</span>');
});

test('CodeBlockView streaming highlight is O(1) on trailing-line chars, never rolls back past 16KB, and protects selected lines across newline/settle', () => {
  const {
    STREAM_CODE_HIGHLIGHT_MAX_CHARS,
    STREAM_HIGHLIGHT_BUCKET_THRESHOLD_CHARS,
    STREAM_HIGHLIGHT_BUCKET_LINES,
    splitHtmlIntoBalancedLines,
    resolveStreamingHighlightSource,
    highlightCodeToLines,
    assembleCodeBlockLines,
    buildCodeBlockLines,
    mergeSelectionProtectedLines,
  } = loadPureHelpersFromTsx(
    'src/components/MarkdownContent.tsx',
    [
      'STREAM_CODE_HIGHLIGHT_MAX_CHARS',
      'STREAM_HIGHLIGHT_BUCKET_THRESHOLD_CHARS',
      'STREAM_HIGHLIGHT_BUCKET_LINES',
      'splitHtmlIntoBalancedLines',
      'resolveStreamingHighlightSource',
      'highlightCodeToLines',
      'assembleCodeBlockLines',
      'buildCodeBlockLines',
      'mergeSelectionProtectedLines',
    ],
    { highlightCodeHtml },
  );
  assert.equal(typeof STREAM_CODE_HIGHLIGHT_MAX_CHARS, 'number');
  assert.ok(STREAM_HIGHLIGHT_BUCKET_THRESHOLD_CHARS > 0 && STREAM_HIGHLIGHT_BUCKET_LINES > 0);
  assert.equal(typeof splitHtmlIntoBalancedLines, 'function');
  assert.equal(typeof highlightCodeToLines, 'function');
  assert.equal(typeof assembleCodeBlockLines, 'function');

  // 1) Trailing-line edits produce IDENTICAL highlightSource (0 re-highlights per character frame!)
  const f1 = 'const a = 1;\nconst b = 2;\ncon';
  const f2 = 'const a = 1;\nconst b = 2;\nconst c = a + b;';
  const src1 = resolveStreamingHighlightSource(f1.slice(0, f1.lastIndexOf('\n')));
  const src2 = resolveStreamingHighlightSource(f2.slice(0, f2.lastIndexOf('\n')));
  assert.equal(src1, src2, 'Trailing active line characters must not alter highlightSource');

  // 2) Strict monotonicity across BOTH 4KB (short lines & <8 long lines) and 16KB boundaries
  for (const lineTemplate of [
    (i) => `const value_${i} = ${i} * 2; // short line ${i}`,
    (i) => `const long_line_${i} = "${'x'.repeat(920)}";`,
  ]) {
    let acc = '';
    let prevSrc = '';
    for (let i = 0; i < 420; i += 1) {
      acc = i === 0 ? lineTemplate(i) : `${acc}\n${lineTemplate(i)}`;
      const curSrc = resolveStreamingHighlightSource(acc);
      assert.ok(
        curSrc.length >= prevSrc.length && curSrc.startsWith(prevSrc),
        `resolveStreamingHighlightSource rolled back at line ${i} (len=${acc.length}): prev=${prevSrc.length} -> cur=${curSrc.length}`,
      );
      prevSrc = curSrc;
      if (acc.length > STREAM_CODE_HIGHLIGHT_MAX_CHARS + 2000) break;
    }
    assert.ok(prevSrc.length > 0 && prevSrc.length <= STREAM_CODE_HIGHLIGHT_MAX_CHARS);
  }

  // 2b) P1-1 regression: <=4KB prefix followed by a >12KB giant single line jumping straight over 16KB
  const shortPrefix1 = 'a'.repeat(4000);
  const giantNext = `${shortPrefix1}\n${'b'.repeat(13000)}`;
  assert.equal(resolveStreamingHighlightSource(shortPrefix1), shortPrefix1);
  assert.equal(
    resolveStreamingHighlightSource(giantNext),
    shortPrefix1,
    '1-line <=4KB prefix pushed past 16KB by a giant line must never drop to empty string',
  );
  const shortPrefix3 = `${'x'.repeat(1000)}\n${'y'.repeat(1000)}\n${'z'.repeat(1000)}`;
  const giantNext3 = `${shortPrefix3}\n${'w'.repeat(14000)}`;
  assert.equal(resolveStreamingHighlightSource(shortPrefix3), shortPrefix3);
  assert.equal(
    resolveStreamingHighlightSource(giantNext3),
    shortPrefix3,
    '3-line <=4KB prefix pushed past 16KB must retain all 3 highlighted lines without rollback',
  );

  // 3) Selection protection preserves plain-text trailing line even when newline arrives or streaming settles
  const streamingModel = buildCodeBlockLines(f2, 'ts', true);
  const settledModel = buildCodeBlockLines(`${f2}\nexport { c };`, 'ts', false);
  const merged = mergeSelectionProtectedLines(streamingModel.lines, settledModel.lines);
  assert.equal(merged.length, 4);
  assert.deepEqual(merged[0], streamingModel.lines[0]);
  assert.deepEqual(merged[1], streamingModel.lines[1]);
  assert.equal(
    merged[2].html,
    null,
    'Line 2 selected while plain-text must stay plain-text until selection clears (no innerHTML swap)',
  );
  assert.equal(merged[2].plainText, 'const c = a + b;');
  assert.ok(merged[3].html && merged[3].html.includes('hljs-keyword'), 'New line 3 streams cleanly');
});

test('MarkdownContent removes blinking .stream-cursor, locks single <code> root via hasStreamedRef, and adds WrapText + Copy static icon group', () => {
  const { src, sf } = parseTsx('src/components/MarkdownContent.tsx');
  assert.equal(
    src.includes('stream-cursor'),
    false,
    'MarkdownContent.tsx must completely remove blinking .stream-cursor',
  );
  assert.ok(
    src.includes('hasStreamedRef'),
    'CodeBlockView must lock streaming code blocks via hasStreamedRef',
  );
  assert.ok(
    src.includes('className="md-code-line"'),
    'CodeBlockView must render line-level stable <span className="md-code-line"> nodes',
  );
  assert.ok(
    src.includes('isSelectionInsideNode'),
    'CodeBlockView must defer highlight replacement while user holds selection inside <code>',
  );
  assert.ok(
    src.includes('<WrapText') && src.includes('is-wrapped') && src.includes('aria-pressed={wrapped}'),
    'CodeBlockView must provide per-block WrapText toggle button',
  );
  assert.ok(
    src.includes("streaming ? 'is-streaming' : ''"),
    'MarkdownContent must mark streaming containers for @starting-style block reveal',
  );

  // AST check: CodeBlockView must render strictly ONE <code> root element (never ternary-swapped!)
  const codeBlockFn = sf.statements.find(
    (s) => ts.isFunctionDeclaration(s) && s.name?.text === 'CodeBlockView',
  );
  assert.ok(codeBlockFn, 'CodeBlockView must exist');
  let codeTagCount = 0;
  const walk = (n) => {
    if (ts.isJsxOpeningElement(n) && n.tagName.getText() === 'code') {
      codeTagCount += 1;
    }
    ts.forEachChild(n, walk);
  };
  walk(codeBlockFn);
  assert.equal(
    codeTagCount,
    1,
    'CodeBlockView must keep a single persistent <code> root element across streaming -> settled',
  );
});

/* ============================================================================
   2. User Bubble Grouping / Collapse & AI Reply Head De-noising
   ============================================================================ */

test('computeStreamRowGroupingFlags groups adjacent users and omits redundant 1v1 assistant headers while preserving engine switches & group chat', () => {
  const {
    STREAM_ROW_FLAG_PREV_SAME_USER,
    STREAM_ROW_FLAG_NEXT_SAME_USER,
    STREAM_ROW_FLAG_OMIT_AGENT_HEAD,
    STREAM_ROW_FLAG_MULTI_SEAT_GROUP,
    computeStreamRowGroupingFlags,
  } = loadPureHelpersFromTsx('src/components/VirtualizedStreamList.tsx', [
    'STREAM_ROW_FLAG_PREV_SAME_USER',
    'STREAM_ROW_FLAG_NEXT_SAME_USER',
    'STREAM_ROW_FLAG_OMIT_AGENT_HEAD',
    'STREAM_ROW_FLAG_MULTI_SEAT_GROUP',
    'computeStreamRowGroupingFlags',
  ]);

  // Case 1: 1v1 single-engine conversation with two adjacent user messages
  const oneOnOne = [
    { id: 'u1', type: 'user', text: 'first' },
    { id: 'u2', type: 'user', text: 'second' },
    { id: 'a1', type: 'assistant', engine: 'AGY', text: 'reply 1' },
    { id: 'u3', type: 'user', text: 'follow up' },
    { id: 'a2', type: 'assistant', engine: 'AGY', text: 'reply 2' },
    { id: 'a3', type: 'assistant', engine: 'CLAUDE', text: 'switched engine' },
    { id: 'a4', type: 'assistant', engine: 'CLAUDE', text: 'same new engine' },
  ];
  const f1 = computeStreamRowGroupingFlags(oneOnOne);
  assert.equal(Boolean(f1[0] & STREAM_ROW_FLAG_PREV_SAME_USER), false);
  assert.equal(Boolean(f1[0] & STREAM_ROW_FLAG_NEXT_SAME_USER), true);
  assert.equal(Boolean(f1[1] & STREAM_ROW_FLAG_PREV_SAME_USER), true);
  assert.equal(Boolean(f1[1] & STREAM_ROW_FLAG_NEXT_SAME_USER), false);
  // First assistant retains minimal header
  assert.equal(Boolean(f1[2] & STREAM_ROW_FLAG_OMIT_AGENT_HEAD), false);
  // Same-engine 1v1 reply omits repeated header
  assert.equal(Boolean(f1[4] & STREAM_ROW_FLAG_OMIT_AGENT_HEAD), true);
  // Engine switch retains header
  assert.equal(Boolean(f1[5] & STREAM_ROW_FLAG_OMIT_AGENT_HEAD), false);
  // Subsequent same engine omits header
  assert.equal(Boolean(f1[6] & STREAM_ROW_FLAG_OMIT_AGENT_HEAD), true);

  // Case 2: Multi-seat group chat keeps every seat's minimal header
  const groupChat = [
    { id: 'u1', type: 'user', text: 'discuss' },
    { id: 'a1', type: 'assistant', engine: 'AGY', author: '@chief', text: 'seat 1' },
    { id: 'a2', type: 'assistant', engine: 'CLAUDE', author: '@prd', text: 'seat 2' },
    { id: 'a3', type: 'assistant', engine: 'CLAUDE', author: '@prd', text: 'seat 2 again' },
  ];
  const f2 = computeStreamRowGroupingFlags(groupChat);
  assert.equal(Boolean(f2[1] & STREAM_ROW_FLAG_MULTI_SEAT_GROUP), true);
  assert.equal(Boolean(f2[1] & STREAM_ROW_FLAG_OMIT_AGENT_HEAD), false);
  assert.equal(Boolean(f2[2] & STREAM_ROW_FLAG_OMIT_AGENT_HEAD), false);
  // Case 3: Deliverable card breaks 1v1 assistant grouping so next assistant shows its header
  const withDeliverable = [
    { id: 'a1', type: 'assistant', engine: 'AGY', text: 'before' },
    { id: 'd1', type: 'deliverable', text: 'shipped' },
    { id: 'a2', type: 'assistant', engine: 'AGY', text: 'after deliverable' },
  ];
  const f3 = computeStreamRowGroupingFlags(withDeliverable);
  assert.equal(Boolean(f3[2] & STREAM_ROW_FLAG_OMIT_AGENT_HEAD), false);
});

test('isUserTextLineCollapsible collapses prompts > 12 lines and StreamItemRow/LiveStreamView drop .agent-plate', () => {
  const { USER_BUBBLE_COLLAPSE_MAX_LINES, isUserTextLineCollapsible } =
    loadPureHelpersFromTsx('src/components/StreamItemRow.tsx', [
      'USER_BUBBLE_COLLAPSE_MAX_LINES',
      'isUserTextLineCollapsible',
    ]);

  assert.equal(USER_BUBBLE_COLLAPSE_MAX_LINES, 12);
  const exactly12 = Array.from({ length: 12 }, (_, i) => `line ${i + 1}`).join('\n');
  const thirteen = Array.from({ length: 13 }, (_, i) => `line ${i + 1}`).join('\n');
  assert.equal(isUserTextLineCollapsible(exactly12), false);
  assert.equal(isUserTextLineCollapsible(thirteen), true);

  const rowSrc = readRepoFile('src/components/StreamItemRow.tsx');
  const liveSrc = readRepoFile('src/components/LiveStreamView.tsx');
  assert.equal(rowSrc.includes('agent-plate'), false, 'StreamItemRow must remove .agent-plate boxed plate');
  assert.equal(liveSrc.includes('agent-plate'), false, 'LiveStreamView must remove .agent-plate boxed plate');
  assert.ok(rowSrc.includes('展开全文') && rowSrc.includes('收起'));
  assert.ok(rowSrc.includes('<EntityMonogram') && rowSrc.includes('<EngineLogo'));
  assert.equal(
    rowSrc.includes('className="turn-metrics-bar"'),
    false,
    'StreamItemRow must move .turn-metrics-bar into TurnActionBar',
  );
});

/* ============================================================================
   3. WorkLog Auto-Collapse, Selection Guard & File-Change Diff Jump
   ============================================================================ */

test('WorkGroupDisclosure gate, summary formatting, and file-change diff path matching', () => {
  const {
    formatElapsed,
    shouldCollapseTurnToWorkGroup,
    formatWorkGroupSummary,
    isFileChangeToolName,
    extractToolFilePath,
    normalizePathSlashes,
    findMatchingDiffFileIndex,
  } = loadPureHelpersFromTsx('src/components/LiveStreamView.tsx', [
    'formatElapsed',
    'shouldCollapseTurnToWorkGroup',
    'formatWorkGroupSummary',
    'isFileChangeToolName',
    'extractToolFilePath',
    'normalizePathSlashes',
    'findMatchingDiffFileIndex',
  ]);
  assert.equal(typeof formatElapsed, 'function');
  assert.equal(typeof normalizePathSlashes, 'function');

  // Auto-collapse gate
  assert.equal(
    shouldCollapseTurnToWorkGroup({ hasDisplayText: true, hasThought: true, toolCount: 0 }),
    true,
  );
  assert.equal(
    shouldCollapseTurnToWorkGroup({ hasDisplayText: true, hasThought: false, toolCount: 2 }),
    true,
  );
  assert.equal(
    shouldCollapseTurnToWorkGroup({ hasDisplayText: true, hasThought: false, toolCount: 1 }),
    false,
  );
  assert.equal(
    shouldCollapseTurnToWorkGroup({ hasDisplayText: false, hasThought: true, toolCount: 5 }),
    false,
  );

  // Summary formatting
  assert.equal(
    formatWorkGroupSummary({ hasThought: true, thoughtSec: 4, toolCount: 7 }),
    '已思考 4s · 执行 7 项操作',
  );
  assert.equal(
    formatWorkGroupSummary({ hasThought: true, toolCount: 3 }),
    '思考过程 · 执行 3 项操作',
  );
  assert.equal(
    formatWorkGroupSummary({ hasThought: false, toolCount: 4 }),
    '执行 4 项操作',
  );

  // File-change detection: Claude Code Edit/MultiEdit/NotebookEdit + exclude TodoWrite/dispatch
  assert.equal(isFileChangeToolName('Edit'), true);
  assert.equal(isFileChangeToolName('MultiEdit'), true);
  assert.equal(isFileChangeToolName('NotebookEdit'), true);
  assert.equal(isFileChangeToolName('edit_file'), true);
  assert.equal(isFileChangeToolName('default_api:write_file'), true);
  assert.equal(isFileChangeToolName('apply_patch'), true);
  assert.equal(isFileChangeToolName('TodoWrite'), false);
  assert.equal(isFileChangeToolName('todo_write'), false);
  assert.equal(isFileChangeToolName('write_todos'), false);
  assert.equal(isFileChangeToolName('dispatch_agent'), false);
  assert.equal(isFileChangeToolName('run_command'), false);
  assert.equal(isFileChangeToolName('read_file'), false);

  assert.equal(extractToolFilePath('src/App.tsx:42'), 'src/App.tsx');
  assert.equal(extractToolFilePath('src/App.tsx:10-20'), 'src/App.tsx');
  assert.equal(extractToolFilePath('file:///repo/My%20Project/src/Foo.tsx#L10-L20'), '/repo/My Project/src/Foo.tsx');
  assert.equal(extractToolFilePath('/Users/dev/My Project/App.tsx'), '/Users/dev/My Project/App.tsx');
  assert.equal(extractToolFilePath('git diff src/App.tsx'), null);
  assert.equal(extractToolFilePath('https://example.com/a.ts'), null);

  const projFiles = [
    { path: 'src/components/StreamItemRow.tsx', short: 'StreamItemRow.tsx' },
    { path: 'packages/bar/index.ts', short: 'index.ts' },
  ];
  assert.equal(
    findMatchingDiffFileIndex('/work/repo/src/components/StreamItemRow.tsx', projFiles, '/work/repo'),
    0,
  );
  // Bare filename matches unique basename
  assert.equal(findMatchingDiffFileIndex('StreamItemRow.tsx', projFiles, '/work/repo'), 0);
  // Cross-directory homonym MUST NOT jump to the wrong directory's diff
  assert.equal(findMatchingDiffFileIndex('packages/foo/index.ts', projFiles, '/work/repo'), -1);
  assert.equal(findMatchingDiffFileIndex('packages/bar/index.ts', projFiles, '/work/repo'), 1);
  assert.equal(findMatchingDiffFileIndex('src/other/Unknown.tsx', projFiles, '/work/repo'), -1);
});

test('WorkLog disclosure guards selection on every toggle, drops inline TTFT, and uses static 14px Brain + steps(24) shimmer', () => {
  const liveSrc = readRepoFile('src/components/LiveStreamView.tsx');
  const rowSrc = readRepoFile('src/components/StreamItemRow.tsx');
  const vslSrc = readRepoFile('src/components/VirtualizedStreamList.tsx');

  // Selection guard must exist across all disclosure toggles
  const liveGuards = (liveSrc.match(/window\.getSelection\(\)\?\.toString\(\)/g) ?? []).length;
  assert.ok(
    liveGuards >= 5,
    `LiveStreamView must guard all collapsible clicks with window.getSelection()?.toString() (found ${liveGuards})`,
  );
  assert.ok(rowSrc.includes('window.getSelection()?.toString()'));
  assert.ok(vslSrc.includes('window.getSelection()?.toString()'));

  // Zero inline TTFT in LiveStreamView / ThoughtDisclosure
  assert.equal(liveSrc.includes('TTFT '), false, 'LiveStreamView must not render inline TTFT labels');
  assert.equal(liveSrc.includes('thought-trigger-ttft'), false);

  // Active shimmer class uses steps(24) and only mounts when isActive
  assert.ok(liveSrc.includes('className="thought-label-shimmer"'));
  assert.ok(
    liveSrc.includes('<ToolCallRows\n              calls={liveToolCalls}\n              totalCount={effectiveTotalTools}\n              defaultOpen'),
    'LiveStreamView active turn must expand ToolCallRows in real time (defaultOpen)',
  );

  // mesh.css constraints: max-height min(288px, 50dvh) + fade mask, detail max-height 240px font-mono 11.5px
  const meshCss = readRepoFile('src/styles/mesh.css');
  assert.ok(meshCss.includes('max-height: min(288px, 50dvh);'));
  assert.ok(meshCss.includes('mask-image: linear-gradient('));
  assert.ok(meshCss.includes('max-height: 240px;') && meshCss.includes('font-size: 11.5px;'));
});

/* ============================================================================
   4. Manual Stop De-noising, TurnActionBar Metrics & SelectionCiteToolbar
   ============================================================================ */

test('TurnErrorBanner downgrades cancelled to 20px inline badge and collapses raw errors by default', () => {
  const {
    isCancelledTurnError,
    getCancelledInlineLabel,
    isTurnErrorMessageTruncated,
    extractRawTurnErrorDetail,
    summarizeTurnErrorMessage,
  } = loadPureHelpersFromTsx('src/components/TurnErrorBanner.tsx', [
    'isCancelledTurnError',
    'getCancelledInlineLabel',
    'isTurnErrorMessageTruncated',
    'extractRawTurnErrorDetail',
    'summarizeTurnErrorMessage',
  ]);

  const cancelledWithPartial = {
    kind: { type: 'cancelled' },
    title: '本轮输出已停止',
    message: '',
    retryable: true,
    partialSaved: true,
    suggestedAction: '',
  };
  const cancelledEmpty = {
    ...cancelledWithPartial,
    partialSaved: false,
  };
  assert.equal(isCancelledTurnError(cancelledWithPartial), true);
  assert.equal(getCancelledInlineLabel(cancelledWithPartial), '已停止生成');
  assert.equal(getCancelledInlineLabel(cancelledEmpty), '已取消');

  const realCrash = {
    kind: { type: 'network', detail: '{"code":502,"raw":"bad gateway"}' },
    title: '网络连接中断',
    message: 'Line 1 summary\nLine 2 detail\nLine 3 extra noise',
    retryable: true,
    partialSaved: false,
    suggestedAction: '请稍后重试',
    rawStderrTail: 'stack trace line',
  };
  assert.equal(isCancelledTurnError(realCrash), false);
  assert.equal(summarizeTurnErrorMessage(realCrash.message), 'Line 1 summary Line 2 detail');
  const raw = extractRawTurnErrorDetail(realCrash);
  assert.ok(raw.includes('Line 3 extra noise') && raw.includes('stack trace line') && raw.includes('bad gateway'));

  // Long truncated message without rawStderrTail must still populate collapsible raw error drawer
  const longOnlyMsg = {
    kind: { type: 'auth_expired', providerHint: 'Claude' },
    title: '凭据失效',
    message: 'First line\nSecond line\nThird critical diagnostic line',
    retryable: false,
    partialSaved: false,
    suggestedAction: '重新登录',
  };
  assert.ok(
    extractRawTurnErrorDetail(longOnlyMsg).includes('Third critical diagnostic line'),
    'Truncated multi-line error.message must remain accessible in raw error drawer',
  );

  // Short 2-line message without truncation MUST NOT falsely open a redundant raw error drawer
  const shortTwoLine = {
    kind: { type: 'auth_expired', providerHint: 'Claude' },
    title: '凭据失效',
    message: '错误原因\n请重新登录',
    retryable: false,
    partialSaved: false,
    suggestedAction: '重新登录',
  };
  assert.equal(isTurnErrorMessageTruncated(shortTwoLine.message), false);
  assert.equal(extractRawTurnErrorDetail(shortTwoLine), '');

  const bannerSrc = readRepoFile('src/components/TurnErrorBanner.tsx');
  assert.ok(bannerSrc.includes('if (isCancelledTurnError(error))'));
  assert.ok(bannerSrc.includes('turn-cancelled-inline'));
  assert.ok(bannerSrc.includes('useState<boolean>(false)') && bannerSrc.includes('查看原始错误'));
});

test('TurnActionBar folds metrics into hover bar with Info Tooltip and removes copy AnimatePresence', () => {
  const { buildTurnMetricsCompactSummary } = loadPureHelpersFromTsx(
    'src/components/TurnActionBar.tsx',
    ['buildTurnMetricsCompactSummary'],
    {
      formatCacheTooltip,
      formatCompactTokens,
      formatDurationMs,
      formatMetricsBreakdownTooltip,
      formatTps,
      formatTtft,
      hasVisibleTurnMetrics,
    },
  );

  const summary = buildTurnMetricsCompactSummary({
    durationMs: 3820,
    ttftMs: 420,
    tps: 64.2,
    outputTokens: 512,
    cacheHitRate: 82,
    inputTokens: 4000,
    cachedReadTokens: 3280,
  });
  assert.ok(summary);
  assert.equal(summary.shortLabel, '3.8s');
  assert.ok(summary.detailLines.some((l) => l.includes('TTFT 420ms')));
  assert.ok(summary.detailLines.some((l) => l.includes('64.2 tok/s')));

  // Copy button inside TurnActionBar must not wrap icons in AnimatePresence spring transitions
  const { sf } = parseTsx('src/components/TurnActionBar.tsx');
  const fnExpr = (() => {
    let found = null;
    const visit = (n) => {
      if (ts.isFunctionExpression(n) && n.name?.text === 'TurnActionBar') found = n;
      ts.forEachChild(n, visit);
    };
    visit(sf);
    return found;
  })();
  assert.ok(fnExpr);
  const barText = fnExpr.getText();
  assert.equal(
    barText.includes('AnimatePresence'),
    false,
    'TurnActionBar buttons must remove AnimatePresence spring animation',
  );
  assert.ok(barText.includes('turn-act-metrics') && barText.includes('<Info'));
});

test('SelectionCiteToolbar formats citations, clamps coordinates, and mounts in VirtualizedStreamList', () => {
  const {
    TOOLBAR_ESTIMATED_WIDTH,
    TOOLBAR_ESTIMATED_HEIGHT,
    VIEWPORT_MARGIN,
    formatCitationMarkdown,
    computeCiteToolbarPosition,
  } = loadPureHelpersFromTsx('src/components/SelectionCiteToolbar.tsx', [
    'TOOLBAR_ESTIMATED_WIDTH',
    'TOOLBAR_ESTIMATED_HEIGHT',
    'VIEWPORT_MARGIN',
    'formatCitationMarkdown',
    'computeCiteToolbarPosition',
  ]);
  assert.ok(TOOLBAR_ESTIMATED_WIDTH > 0 && TOOLBAR_ESTIMATED_HEIGHT > 0 && VIEWPORT_MARGIN > 0);

  assert.equal(
    formatCitationMarkdown('第一行\n第二行'),
    '> 第一行\n> 第二行\n',
  );
  assert.equal(
    formatCitationMarkdown('const x = 1;', 'ts'),
    '```ts\nconst x = 1;\n```\n',
  );
  assert.equal(
    formatCitationMarkdown('plain', 'text'),
    '```\nplain\n```\n',
  );
  // Code containing triple backticks upgrades outer fence to 4 backticks
  assert.equal(
    formatCitationMarkdown('```js\nconst a = 1;\n```', 'md'),
    '````md\n```js\nconst a = 1;\n```\n````\n',
  );

  // Near top edge -> flips below selection
  const flipped = computeCiteToolbarPosition(
    { left: 20, right: 80, top: 20, bottom: 42, width: 60 },
    1200,
    800,
  );
  assert.equal(flipped.placement, 'below');
  assert.ok(flipped.x >= VIEWPORT_MARGIN + TOOLBAR_ESTIMATED_WIDTH / 2);

  // Mid viewport -> placed above selection
  const above = computeCiteToolbarPosition(
    { left: 400, right: 600, top: 300, bottom: 324, width: 200 },
    1200,
    800,
  );
  assert.equal(above.placement, 'above');
  assert.equal(above.x, 500);

  const vslSrc = readRepoFile('src/components/VirtualizedStreamList.tsx');
  assert.ok(
    vslSrc.includes('<SelectionCiteToolbar'),
    'VirtualizedStreamList must mount SelectionCiteToolbar without touching App.tsx',
  );

  // P0-1 regression: handleCite must NOT blindly wipe Composer caret after bridge insertion,
  // and dispatchCitationToComposer must not pre-focus editor before bridge.replaceSelection.
  const citeSrc = readRepoFile('src/components/SelectionCiteToolbar.tsx');
  assert.equal(
    citeSrc.includes('editorEl.focus({ preventScroll: true });\n  bridge.selectAll();'),
    false,
    'dispatchCitationToComposer must not focus Composer before verifying bridge.replaceSelection',
  );
  assert.ok(
    citeSrc.includes('container.contains(sel.getRangeAt(0).startContainer)'),
    'handleCite must only clear selection when it still resides inside the feed container',
  );
});

/* ============================================================================
   5. Zero-Re-render Follow Lock, 24px Top Anchor, 150ms Debounce & Quiet Rail
   ============================================================================ */

test('VirtualizedStreamList directional smooth-scroll lock, 24px top anchor, 150ms scroll button debounce & 0.2 rail opacity', () => {
  const {
    NEW_TURN_TOP_ANCHOR_OFFSET_PX,
    SMOOTH_SCROLL_GUARD_MS,
    externalFollowLocks,
    getExternalFollowLock,
    isExternalFollowPinned,
    setExternalFollowPinned,
    beginSmoothProgrammaticScroll,
    evaluateScrollFollowState,
    hasActiveTopAnchor,
  } = loadPureHelpersFromTsx('src/components/VirtualizedStreamList.tsx', [
    'NEW_TURN_TOP_ANCHOR_OFFSET_PX',
    'SMOOTH_SCROLL_GUARD_MS',
    'externalFollowLocks',
    'getExternalFollowLock',
    'isExternalFollowPinned',
    'setExternalFollowPinned',
    'beginSmoothProgrammaticScroll',
    'evaluateScrollFollowState',
    'hasActiveTopAnchor',
  ]);
  assert.equal(NEW_TURN_TOP_ANCHOR_OFFSET_PX, 24);
  assert.ok(SMOOTH_SCROLL_GUARD_MS >= 1000);
  assert.ok(externalFollowLocks instanceof WeakMap);

  const fakeEl = {};
  assert.equal(isExternalFollowPinned(fakeEl), true);
  const lock = getExternalFollowLock(fakeEl);
  lock.topAnchorKey = 'u-99';
  lock.growthSpacerPx = 500;
  assert.equal(hasActiveTopAnchor(fakeEl), true);

  // Smooth scroll from 1800 -> 2400: intermediate frames MUST NOT unstick follow lock!
  beginSmoothProgrammaticScroll(lock, 1800, 2400, 1000);
  assert.equal(
    evaluateScrollFollowState({
      lock,
      nextTop: 1835,
      scrollHeight: 3100,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 1016,
    }),
    'keep_pinned',
  );
  assert.equal(lock.pinned, true);
  assert.equal(
    evaluateScrollFollowState({
      lock,
      nextTop: 2150,
      scrollHeight: 3100,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 1080,
    }),
    'keep_pinned',
  );
  // Reaching destination arrives cleanly and remains pinned
  assert.equal(
    evaluateScrollFollowState({
      lock,
      nextTop: 2398,
      scrollHeight: 3100,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 1180,
    }),
    'arrived_pinned',
  );
  assert.equal(lock.smoothTargetTop, null);
  assert.equal(lock.pinned, true);

  // Active upward counter-scroll during smooth scroll immediately unsticks!
  beginSmoothProgrammaticScroll(lock, 1800, 2400, 2000);
  evaluateScrollFollowState({
    lock,
    nextTop: 1950,
    scrollHeight: 3100,
    clientHeight: 700,
    nearBottomThreshold: 96,
    nowMs: 2050,
  });
  assert.equal(
    evaluateScrollFollowState({
      lock,
      nextTop: 1920,
      scrollHeight: 3100,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 2070,
    }),
    'unstick',
  );
  assert.equal(lock.pinned, false);

  // Smooth scroll to bottom (spacer cleared first, matching scrollToBottom) with dynamic row growth mid-flight
  lock.growthSpacerPx = 0;
  lock.topAnchorKey = null;
  beginSmoothProgrammaticScroll(lock, 1800, 2400, 3000, true);
  assert.equal(
    evaluateScrollFollowState({
      lock,
      nextTop: 2400,
      scrollHeight: 3450, // rows grew +350px taller while scrolling down
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 3120,
    }),
    'keep_pinned',
    'Smooth scroll to bottom must not unstick prematurely when virtualized rows grow taller mid-flight',
  );
  assert.equal(
    evaluateScrollFollowState({
      lock,
      nextTop: 2720,
      scrollHeight: 3450,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 3250,
    }),
    'arrived_pinned',
  );

  // P1-2 regression: browser scrollTop clamping when growth spacer shrinks or content collapses
  // at the bottom MUST NOT misclassify the clamp as upward scrolling and break pinned follow!
  lock.topAnchorKey = null;
  lock.growthSpacerPx = 0;
  lock.pinned = true;
  lock.smoothTargetTop = null;
  lock.lastInstantTop = 1800; // previously pinned when scrollHeight was 2500 (with 500px spacer)
  assert.equal(
    evaluateScrollFollowState({
      lock,
      nextTop: 1300, // browser clamped scrollTop to exact new bottom (2000 - 700 = 1300)
      scrollHeight: 2000,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 4000,
    }),
    'arrived_pinned',
    'Spacer shrink / content collapse clamping scrollTop to exact bottom must preserve pinned=true',
  );
  assert.equal(lock.pinned, true);
  // Genuine upward scroll (>4px above clamped bottom) STILL immediately unsticks
  assert.equal(
    evaluateScrollFollowState({
      lock,
      nextTop: 1280,
      scrollHeight: 2000,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 4050,
    }),
    'unstick',
  );
  assert.equal(lock.pinned, false);

  // Round 4 P1-2 regression: while top-anchor spacer IS still active (scrollHeight=2500 incl. 500px spacer),
  // dragging the scrollbar thumb upward by even >4px MUST immediately unstick instead of hitting a deadzone!
  lock.topAnchorKey = 'u-100';
  lock.topAnchorTargetTop = 1800;
  lock.growthSpacerPx = 500;
  lock.pinned = true;
  lock.smoothTargetTop = null;
  lock.lastInstantTop = 1800;
  assert.equal(
    evaluateScrollFollowState({
      lock,
      nextTop: 1750, // user dragged scrollbar up 50px while 500px spacer is still active
      scrollHeight: 2500,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 4100,
    }),
    'unstick',
    'Dragging scrollbar upward during active top-anchor spacer must immediately unstick',
  );
  assert.equal(lock.pinned, false);

  // Round 5 P1-1 regressions: 3 real upward-scroll paths inside nearBottomThreshold (<=96px)
  // Path 1: macOS trackpad gentle wheel flick upward (1300 -> 1284 -> 1260), then scroll back down (1260 -> 1272)
  const fakeScrollable = { scrollTop: 1300 };
  const trackpadLock = getExternalFollowLock(fakeScrollable);
  trackpadLock.pinned = true;
  trackpadLock.lastInstantTop = 1300;
  trackpadLock.lastObservedTop = 1300;
  setExternalFollowPinned(fakeScrollable, false); // wheel deltaY < 0
  assert.equal(
    evaluateScrollFollowState({
      lock: trackpadLock,
      nextTop: 1284, // dist = 16 <= 96
      scrollHeight: 2000,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 5000,
    }),
    'unstick',
    'Gentle upward wheel flick within 96px must NOT snap back to pinned',
  );
  assert.equal(trackpadLock.pinned, false);
  assert.equal(
    evaluateScrollFollowState({
      lock: trackpadLock,
      nextTop: 1260, // dist = 40 <= 96
      scrollHeight: 2000,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 5016,
    }),
    'unstick',
  );
  // Scrolling back downward inside bottom zone restores pinned
  assert.equal(
    evaluateScrollFollowState({
      lock: trackpadLock,
      nextTop: 1272,
      scrollHeight: 2000,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 5040,
    }),
    'arrived_pinned',
    'Actively scrolling downward inside bottom zone restores pinned',
  );
  assert.equal(trackpadLock.pinned, true);

  // Path 2: Continuous multi-frame upward scrollbar drag (1300 -> 1280 -> 1260) stays unstuck
  trackpadLock.lastInstantTop = 1300;
  trackpadLock.lastObservedTop = 1300;
  assert.equal(
    evaluateScrollFollowState({
      lock: trackpadLock,
      nextTop: 1280,
      scrollHeight: 2000,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 5100,
    }),
    'unstick',
  );
  assert.equal(
    evaluateScrollFollowState({
      lock: trackpadLock,
      nextTop: 1260,
      scrollHeight: 2000,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 5116,
    }),
    'unstick',
    'Frame 2 of continuous upward scrollbar drag must NOT snap back to pinned',
  );
  assert.equal(trackpadLock.pinned, false);

  // Path 3: Post-unstick top-anchor spacer collapse clamp (1750 -> 1300, dist=0) stays unstuck
  lock.topAnchorKey = null;
  lock.growthSpacerPx = 0; // spacer collapsed right after unstick at 1750
  lock.pinned = false;
  lock.lastObservedTop = 1750;
  assert.equal(
    evaluateScrollFollowState({
      lock,
      nextTop: 1300, // browser clamped to bottom 0px after spacer disappeared
      scrollHeight: 2000,
      clientHeight: 700,
      nearBottomThreshold: 96,
      nowMs: 5200,
    }),
    'unstick',
    'Post-unstick spacer collapse clamping scrollTop to bottom must NOT re-pin follow lock',
  );
  assert.equal(lock.pinned, false);

  // Round 6 P1-1 & P2-1 regressions:
  // 1) Standalone LiveStreamView mount (`scrollTop=0` -> parent rAF jumps to bottom `1600`)
  //    must re-pin cleanly once `lastObservedTop` is initialized to `el.scrollTop` (0).
  const standaloneLock = getExternalFollowLock({});
  standaloneLock.pinned = false;
  standaloneLock.lastInstantTop = -1;
  standaloneLock.lastObservedTop = 0; // synced from el.scrollTop on standalone mount/thread switch
  assert.equal(
    evaluateScrollFollowState({
      lock: standaloneLock,
      nextTop: 1600,
      scrollHeight: 2200,
      clientHeight: 600,
      nearBottomThreshold: 96,
      nowMs: 5300,
    }),
    'arrived_pinned',
    'Standalone LiveStreamView jump from scrollTop=0 to bottom must recover pinned=true',
  );
  assert.equal(standaloneLock.pinned, true);

  // 2) Manual scroll-back-to-bottom (`lastInstantTop = -1`, `lastObservedTop = 1600`) followed
  //    by small upward scrollbar thumb drag (`1600 -> 1580`, dist = 20 <= 96) immediately unsticks
  assert.equal(
    evaluateScrollFollowState({
      lock: standaloneLock,
      nextTop: 1580,
      scrollHeight: 2200,
      clientHeight: 600,
      nearBottomThreshold: 96,
      nowMs: 5350,
    }),
    'unstick',
    'Upward scrollbar drag after manual re-pin must unstick immediately via prevObservedTop baseline',
  );
  assert.equal(standaloneLock.pinned, false);

  setExternalFollowPinned(fakeEl, false);
  assert.equal(isExternalFollowPinned(fakeEl), false);
  assert.equal(hasActiveTopAnchor(fakeEl), false);

  const liveSrc = readRepoFile('src/components/LiveStreamView.tsx');
  assert.ok(
    liveSrc.includes('useStreamScrollControllerRef') &&
      liveSrc.includes('handleStandaloneScroll') &&
      liveSrc.includes('lock.lastObservedTop = el.scrollTop;'),
    'LiveStreamView must detect main-feed ownership via context and sync lock.lastObservedTop on standalone mount',
  );

  const vslSrc = readRepoFile('src/components/VirtualizedStreamList.tsx');
  assert.ok(vslSrc.includes('StreamScrollControllerContext.Provider'));
  assert.ok(vslSrc.includes('topAnchorGraceTimerRef'), 'VirtualizedStreamList must auto-clear leaked growth spacer after grace timeout');
  assert.ok(vslSrc.includes('if (!isVirtualizedRef.current)'));
  assert.ok(vslSrc.includes('if (ev.deltaY < 0)') && vslSrc.includes('unstickFollowImmediately'));
  assert.ok(vslSrc.includes("ev.key !== 'PageUp' && ev.key !== 'Home'"));

  const tabSrc = readRepoFile('src/components/TurnActionBar.tsx');
  assert.ok(tabSrc.includes('SCROLL_BOTTOM_SHOW_DEBOUNCE_MS = 150'));
  assert.ok(tabSrc.includes('chat-outline-rail is-quiet'));

  const compCss = readRepoFile('src/styles/components.css');
  assert.ok(compCss.includes('.chat-outline-rail-wrap .chat-outline-rail.is-quiet'));
  assert.ok(compCss.includes('opacity: 0.2;'));
  assert.ok(compCss.includes('max-width: min(80%, 588px);'));
  assert.ok(compCss.includes('padding: 10px 14px;'));
  assert.ok(compCss.includes('@starting-style'));
  assert.ok(compCss.includes('steps(24, end)'));
  assert.equal(
    compCss.includes('.stream-cursor {'),
    false,
    'components.css must remove .stream-cursor rule',
  );
  // .md-code-head must no longer have bottom divider border
  const codeHeadBlock = compCss.slice(
    compCss.indexOf('.md-code-head {'),
    compCss.indexOf('.md-code-lang {'),
  );
  assert.equal(
    codeHeadBlock.includes('border-bottom'),
    false,
    '.md-code-head must remove hard 1px bottom divider line',
  );
});

/* ============================================================================
   6. Cleanliness Gates: Zero kubai-icons, Zero Decorative Emoji, Static Icons Only
   ============================================================================ */

test('all Wave 3A files have 0 kubai-icons and 0 decorative Emoji', () => {
  const touchedFiles = [
    'src/components/SelectionCiteToolbar.tsx',
    'src/components/StreamItemRow.tsx',
    'src/components/LiveStreamView.tsx',
    'src/components/MarkdownContent.tsx',
    'src/components/TurnActionBar.tsx',
    'src/components/TurnErrorBanner.tsx',
    'src/components/VirtualizedStreamList.tsx',
    'src/styles/mesh.css',
    'src/styles/components.css',
  ];
  const decorativeEmojiRe = /[\p{Emoji_Presentation}\u{1F000}-\u{1FAFF}\u{2600}-\u{27BF}]/u;

  for (const rel of touchedFiles) {
    const src = readRepoFile(rel);
    assert.equal(
      src.includes('kubai-icons'),
      false,
      `${rel} must not reference kubai-icons`,
    );
    assert.equal(
      decorativeEmojiRe.test(src),
      false,
      `${rel} must not contain decorative Emoji`,
    );
  }
});
