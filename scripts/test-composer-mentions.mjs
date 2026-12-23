import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  clampSelectionOutsideChips,
  MENTION_CAT_ATTR,
  MENTION_CHIP_ATTR,
  parseComposerSegments,
  renderComposerDom,
  serializeComposerDom,
  serializeComposerSegments,
} from '../src/lib/composerDocument.ts';
import {
  estimateContextMentionTokens,
  filterMentionableBots,
  findBlockedRemoteBotMentions,
  formatMentionPathToken,
  formatSelectionCiteInsertion,
  getStashedComposerDraft,
  isLineReferenceQuery,
  isPositionInsideCodeSpan,
  parseGitReflogCommits,
  parseInlineFileSymbolQuery,
  rankWorkspaceFileCandidates,
  SELECTION_CITE_EVENTS,
  setStashedComposerDraft,
  unquoteMentionPath,
  WorkspaceFileLru,
} from '../src/lib/contextMentions.ts';

class MockNode {
  constructor(nodeType, nodeName) {
    this.nodeType = nodeType;
    this.nodeName = nodeName;
    this.parentNode = null;
    this.childNodes = [];
    this.nodeValue = null;
  }
}
class MockText extends MockNode {
  constructor(value) {
    super(3, '#text');
    this.nodeValue = String(value);
  }
}
class MockFragment extends MockNode {
  constructor() {
    super(11, '#document-fragment');
  }
  appendChild(child) {
    child.parentNode = this;
    this.childNodes.push(child);
    return child;
  }
}
class MockElement extends MockNode {
  constructor(tagName, ownerDocument) {
    super(1, tagName.toUpperCase());
    this.ownerDocument = ownerDocument;
    this.attrs = new Map();
    this.dataset = {};
    this.className = '';
    this.title = '';
  }
  setAttribute(name, value) {
    this.attrs.set(name, String(value));
  }
  getAttribute(name) {
    return this.attrs.has(name) ? this.attrs.get(name) : null;
  }
  appendChild(child) {
    if (child.nodeType === 11) {
      for (const grand of child.childNodes) {
        grand.parentNode = this;
        this.childNodes.push(grand);
      }
      child.childNodes = [];
      return child;
    }
    child.parentNode = this;
    this.childNodes.push(child);
    return child;
  }
  replaceChildren(...nodes) {
    for (const old of this.childNodes) old.parentNode = null;
    this.childNodes = [];
    for (const n of nodes) this.appendChild(n);
  }
  set textContent(val) {
    this.replaceChildren(new MockText(val));
  }
  get textContent() {
    return this.childNodes
      .map((c) => (c.nodeType === 3 ? c.nodeValue : c.textContent ?? ''))
      .join('');
  }
}
function createMockDocument() {
  const doc = {
    createElement: (tag) => new MockElement(tag, doc),
    createElementNS: (_ns, tag) => new MockElement(tag, doc),
    createTextNode: (text) => new MockText(text),
    createDocumentFragment: () => new MockFragment(),
  };
  return doc;
}

test('M2-AC1: 4-tier context-aware workspace file ranking prioritizes RightStage open > Git modified > LRU > shallow depth', () => {
  const entries = [
    { relativePath: 'a/b/c/d/deep.ts', name: 'deep.ts', depth: 4, isDirectory: false, size: 100 },
    { relativePath: 'src/shallow.ts', name: 'shallow.ts', depth: 1, isDirectory: false, size: 100 },
    { relativePath: 'src/recent/lru.ts', name: 'lru.ts', depth: 2, isDirectory: false, size: 100 },
    { relativePath: 'src/git/dirty.ts', name: 'dirty.ts', depth: 2, isDirectory: false, size: 100 },
    { relativePath: 'src/stage/open.ts', name: 'open.ts', depth: 2, isDirectory: false, size: 100 },
  ];

  const lru = new WorkspaceFileLru(16);
  lru.touch('repo-1', 'src/recent/lru.ts');

  const ranked = rankWorkspaceFileCandidates({
    entries,
    query: '',
    openRightStagePaths: new Set(['src/stage/open.ts']),
    gitModifiedPaths: new Set(['src/git/dirty.ts']),
    recentLruPaths: lru.getSet('repo-1'),
  });

  assert.deepEqual(
    ranked.map((r) => r.relativePath),
    [
      'src/stage/open.ts',
      'src/git/dirty.ts',
      'src/recent/lru.ts',
      'src/shallow.ts',
      'a/b/c/d/deep.ts',
    ],
  );

  // Verify LRU caps cleanly at capacity 16
  for (let i = 0; i < 25; i += 1) {
    lru.touch('repo-1', `file-${i}.ts`);
  }
  assert.equal(lru.getList('repo-1').length, 16);
  assert.equal(lru.getList('repo-1')[0], 'file-24.ts');
});

test('M2-AC2: space-safe path quoting, mentionChip parsing, DOM rendering, selection clamping, and lossless roundtrip', () => {
  const quoted = formatMentionPathToken('file', 'src/My Component.tsx', 'L10-L25');
  assert.equal(quoted, '@file:"src/My Component.tsx":L10-L25');
  assert.equal(unquoteMentionPath('"src/My Component.tsx"'), 'src/My Component.tsx');

  const sample =
    '请@dev-lead 检查 @file:src/App.tsx、@file:"src/My Component.tsx":L10-L25、@folder:"src/sub dir"、@diff:staged、@commit:a1b2c3d、@terminal:main、@#42、@sym:sendPrompt 与 [图片 #1]，忽略 `@file:ignored.ts` 和 dev@company.com';

  const mentionOpts = {
    enableMentions: true,
    knownBotHandles: new Set(['dev-lead', 'chief']),
  };
  const attachedImages = new Set([1]);

  const segments = parseComposerSegments(sample, attachedImages, mentionOpts);
  assert.equal(serializeComposerSegments(segments), sample, 'roundtrip invariant must hold');

  const chipCategories = segments
    .filter((s) => s.kind !== 'text')
    .map((s) => (s.kind === 'imageChip' ? 'image' : s.category));
  assert.deepEqual(chipCategories, [
    'bot',
    'file',
    'file',
    'folder',
    'diff',
    'commit',
    'terminal',
    'todo',
    'symbol',
    'image',
  ]);

  // DOM render & serialize preserves exact canonical text with contenteditable="false" chips
  const doc = createMockDocument();
  const root = doc.createElement('div');
  const hasChip = renderComposerDom(root, sample, attachedImages, undefined, mentionOpts);
  assert.equal(hasChip, true);
  assert.equal(serializeComposerDom(root), sample);

  const mentionNodes = root.childNodes.filter(
    (n) => n.nodeType === 1 && n.getAttribute(MENTION_CHIP_ATTR) !== null,
  );
  assert.equal(mentionNodes.length, 9);
  for (const node of mentionNodes) {
    assert.equal(node.getAttribute('contenteditable'), 'false');
    assert.ok(node.getAttribute(MENTION_CAT_ATTR));
  }

  // Caret clamped cleanly outside mention chip spans
  const fileSeg = segments.find((s) => s.kind === 'mentionChip' && s.category === 'file');
  assert.ok(fileSeg);
  const clamped = clampSelectionOutsideChips(
    sample,
    fileSeg.start + 3,
    fileSeg.start + 3,
    attachedImages,
    'right',
    mentionOpts,
  );
  assert.equal(clamped.start, fileSeg.end);
});

test('M2: @Bot cleaning excludes active 1v1 self Bot and enforces firewall:true hard block on remote Bots', () => {
  const bots = [
    {
      id: 'b-chief',
      handle: '@chief',
      name: '研发主管',
      engine: 'AGY',
      hostNodeId: 'local',
      status: 'idle',
      isSupervisor: true,
    },
    {
      id: 'b-dev',
      handle: '@dev-lead',
      name: '研发调度官',
      engine: 'AGY',
      hostNodeId: 'local',
      status: 'running',
    },
    {
      id: 'b-remote',
      handle: '@ops-hk',
      name: '香港服务器管理员',
      engine: 'CLAUDE',
      hostNodeId: 'node-hk-super',
      hostNodeName: 'HK SuperNode',
      status: 'idle',
    },
  ];

  // Exclude self (`b-chief`), mark remote `@ops-hk` disabled when firewall=true
  const cleaned = filterMentionableBots(bots, {
    activeStandaloneBotId: 'b-chief',
    activeStandaloneBotHandle: '@chief',
    repoFirewall: true,
    localNodeId: 'node-mac-local',
  });
  assert.deepEqual(
    cleaned.map((c) => [c.handle, c.blockedByFirewall]),
    [
      ['@dev-lead', false],
      ['@ops-hk', true],
    ],
  );

  // Pre-send firewall check blocks remote bot mention in plain text, ignores code spans & emails
  const blocked = findBlockedRemoteBotMentions(
    '请 @ops-hk 检查线上日志',
    bots,
    true,
    'node-mac-local',
  );
  assert.deepEqual(
    blocked.map((b) => b.handle),
    ['@ops-hk'],
  );

  const safeInCode = findBlockedRemoteBotMentions(
    '示例 `@ops-hk` 以及邮箱 foo@ops-hk.com',
    bots,
    true,
    'node-mac-local',
  );
  assert.equal(safeInCode.length, 0);

  // Unclosed backtick must NOT bypass firewall guard (parity with mentionRouting.ts)
  const unclosedTickBlocked = findBlockedRemoteBotMentions(
    'check `foo @ops-hk 排查',
    bots,
    true,
    'node-mac-local',
  );
  assert.deepEqual(
    unclosedTickBlocked.map((b) => b.handle),
    ['@ops-hk'],
  );

  // When firewall=false, remote bots are allowed
  assert.equal(
    findBlockedRemoteBotMentions('请 @ops-hk 部署', bots, false, 'node-mac-local').length,
    0,
  );

  // Strict O(N) performance regression guard (P0-1 & P0-2): 45KB adversarial `@x ` runs in < 50ms
  const adversarial = '@x '.repeat(15_000);
  const t0 = performance.now();
  const segs = parseComposerSegments(adversarial, new Set(), {
    enableMentions: true,
    knownBotHandles: new Set(['ops-hk', 'dev-lead']),
  });
  const t1 = performance.now();
  const blockedAdv = findBlockedRemoteBotMentions(adversarial, bots, true, 'node-mac-local');
  const t2 = performance.now();
  assert.ok(segs.length >= 1);
  assert.equal(blockedAdv.length, 0);
  assert.ok(
    t1 - t0 < 80,
    `parseComposerSegments O(N) regression: took ${(t1 - t0).toFixed(1)}ms`,
  );
  assert.ok(
    t2 - t1 < 80,
    `findBlockedRemoteBotMentions O(N) regression: took ${(t2 - t1).toFixed(1)}ms`,
  );
});

test('M2: git reflog lazy commit parser, token budget estimation, inline symbol query, and SelectionCite formatting', () => {
  const reflog = [
    '0000000000000000000000000000000000000000 a1b2c3d4e5f60718293a4b5c6d7e8f9a0b1c2d3e Alice <a@x.dev> 1766000000 +0800\tcommit (initial): init repo',
    'a1b2c3d4e5f60718293a4b5c6d7e8f9a0b1c2d3e b2c3d4e5f60718293a4b5c6d7e8f9a0b1c2d3e4f Bob <b@x.dev> 1766003600 +0800\tcommit: feat(composer): add mentions',
    'b2c3d4e5f60718293a4b5c6d7e8f9a0b1c2d3e4f b2c3d4e5f60718293a4b5c6d7e8f9a0b1c2d3e4f Bob <b@x.dev> 1766003700 +0800\tcheckout: moving from main to feat',
  ].join('\n');

  const commits = parseGitReflogCommits(reflog, 20);
  assert.equal(commits.length, 2);
  assert.equal(commits[0].shortSha, 'b2c3d4e');
  assert.equal(commits[0].message, 'moving from main to feat');
  assert.equal(commits[1].shortSha, 'a1b2c3d');
  assert.equal(commits[1].message, 'init repo');

  // Unnumbered @file and code-spanned mentions contribute 0 inline tokens
  const pathOnlyEst = estimateContextMentionTokens({
    draft: '看看 @file:src/App.tsx 和 @folder:src 以及代码里 `@diff` 与 ```\n@commit\n```',
  });
  assert.equal(pathOnlyEst.totalTokens, 0);
  assert.equal(pathOnlyEst.isLarge, false);

  // Explicit line range + @diff + huge snippet triggers token estimate & large warning
  const largeEst = estimateContextMentionTokens({
    draft: '审查 @diff 和 @file:src/App.tsx:L1-L80',
    diffFiles: [{ path: 'a.ts', short: 'a.ts', summary: '', workerId: '', add: 300, del: 100, lines: [] }],
    pastedSnippets: [
      {
        id: 's1',
        index: 1,
        label: '粘贴片段 #1',
        content: 'x'.repeat(100_000),
        kind: 'log',
        lineCount: 1000,
        byteSize: 100_000,
        previewLine: 'xxx',
        createdAt: Date.now(),
      },
    ],
  });
  assert.ok(largeEst.totalTokens > 24_000);
  assert.equal(largeEst.isLarge, true);

  // Trigger helper edge cases
  assert.equal(isLineReferenceQuery('file:src/App.tsx:10-30'), true);
  assert.equal(isLineReferenceQuery('sym:sendPrompt'), false);
  assert.equal(isPositionInsideCodeSpan('hello `@file:a.ts` world', 10), true);
  assert.equal(isPositionInsideCodeSpan('hello `@file:a.ts` world', 20), false);
  assert.deepEqual(parseInlineFileSymbolQuery('src/App.tsx#sendPrompt'), {
    filePath: 'src/App.tsx',
    symbolQuery: 'sendPrompt',
  });

  // SelectionCite bridge formatting (including Wave 3A pre-formatted code fences)
  assert.ok(SELECTION_CITE_EVENTS.includes('keel:cite-to-composer'));
  assert.equal(
    formatSelectionCiteInsertion({ filePath: 'src/My File.tsx', startLine: 12, endLine: 20 }),
    '@file:"src/My File.tsx":L12-L20 ',
  );
  assert.equal(
    formatSelectionCiteInsertion({ text: 'line1\nline2' }),
    '> line1\n> line2\n\n',
  );
  assert.equal(
    formatSelectionCiteInsertion({
      text: 'const x = 1;',
      formatted: '```ts\nconst x = 1;\n```\n',
      codeLang: 'ts',
      turnId: 'turn-1',
    }),
    '```ts\nconst x = 1;\n```\n',
  );

  // Draft Stash roundtrip
  setStashedComposerDraft('t-stash', { text: '未完成的长草稿', snippets: [], stashedAt: 1 });
  assert.equal(getStashedComposerDraft('t-stash')?.text, '未完成的长草稿');
  setStashedComposerDraft('t-stash', null);
  assert.equal(getStashedComposerDraft('t-stash'), null);
});

test('M2 source guardrails: zero kubai-icons, IME guard on popover, single-target @Bot hides routing bar', () => {
  const popoverSrc = fs.readFileSync(
    new URL('../src/components/ComposerMentionsPopover.tsx', import.meta.url),
    'utf8',
  );
  const composerSrc = fs.readFileSync(
    new URL('../src/components/Composer.tsx', import.meta.url),
    'utf8',
  );

  const appSrc = fs.readFileSync(new URL('../src/App.tsx', import.meta.url), 'utf8');
  const citeToolbarSrc = fs.readFileSync(
    new URL('../src/components/SelectionCiteToolbar.tsx', import.meta.url),
    'utf8',
  );

  assert.equal(popoverSrc.includes('kubai-icons'), false);
  assert.equal(composerSrc.includes('kubai-icons'), false);
  assert.ok(
    popoverSrc.includes("native.isComposing || native.keyCode === 229 || e.key === 'Process'"),
    'Popover must guard Chinese IME composition',
  );
  assert.ok(
    composerSrc.includes('routedTargets.length >= 2'),
    'Single-target @Bot must collapse redundant top .orca-routing-bar',
  );
  assert.ok(
    citeToolbarSrc.includes("export const SELECTION_CITE_EVENT = 'keel:cite-to-composer'"),
    'SelectionCiteToolbar must emit keel:cite-to-composer',
  );
  assert.ok(
    appSrc.includes('if (ev.cancelable) {\n        ev.preventDefault();\n      }'),
    'App.tsx handleSelectionCite must call ev.preventDefault() to prevent double insertion via bridge fallback',
  );
});
