import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  applyPlainTextReplacement,
  clampSelectionOutsideChips,
  ComposerUndoStack,
  createImageChipElement,
  extractSafeClipboardPlainText,
  findNextAtomicChip,
  findPreviousAtomicChip,
  getAtomicChipImageIndex,
  getCanonicalOffsetForDomPoint,
  isAtomicChipNode,
  isFormattingInputType,
  parseComposerSegments,
  renderComposerDom,
  resolveDomPointFromCanonicalOffset,
  sanitizePastedPlainText,
  SENTINEL_BR_ATTR,
  serializeComposerDom,
  serializeComposerDomWithSelection,
  serializeComposerSegments,
} from '../src/lib/composerDocument.ts';
import { isImeComposingEvent } from '../src/lib/ime.ts';
import {
  applyImagePlaceholderOps,
  insertImagePlaceholdersAtSelection,
  removeImagePlaceholderFromText,
} from '../src/lib/imagePlaceholders.ts';

/* ============================================================================
   Minimal Mock DOM for testing renderComposerDom / serializeComposerDom in Node
   ============================================================================ */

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
    for (const old of this.childNodes) {
      old.parentNode = null;
    }
    this.childNodes = [];
    for (const n of nodes) {
      this.appendChild(n);
    }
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
    createElement(tag) {
      return new MockElement(tag, doc);
    },
    createElementNS(_ns, tag) {
      return new MockElement(tag, doc);
    },
    createTextNode(text) {
      return new MockText(text);
    },
    createDocumentFragment() {
      return new MockFragment();
    },
  };
  return doc;
}

function collectElementsByTag(root, tagUpper, out = []) {
  for (const child of root.childNodes) {
    if (child.nodeType === 1) {
      if (child.nodeName === tagUpper) out.push(child);
      collectElementsByTag(child, tagUpper, out);
    }
  }
  return out;
}

/* ============================================================================
   1. Serialization / Deserialization & O(N) Performance
   ============================================================================ */

test('parseComposerSegments & serializeComposerSegments roundtrip losslessly while respecting attachments and code spans', () => {
  const samples = [
    '',
    '普通纯文本，没有图片',
    '[图片 #1] 另外，为什么这里缓存始终是0？',
    '请对比 [图片 #1] [图片 #2] 和 [图片 #10]',
    '[图片 #1][图片 #2]',
    '第一行\n[图片 #1] 第二行\n第三行\n',
    '@dev-lead 请看 [图片 #1]，但 `[图片 #2]` 是字面量代码',
    '```\n[图片 #1]\n```\n对照 [图片 #1] 与 [图片 #3]',
    '[图片 #0] [图片 #01] [图片 #-1] [图片 #999999999999]',
  ];

  const attached = new Set([1, 2, 3, 10]);

  for (const sample of samples) {
    const segs = parseComposerSegments(sample, attached);
    assert.equal(serializeComposerSegments(segs), sample, `roundtrip failed for: ${sample}`);
  }

  // Empty-attachment fast path returns a single text segment without scanning tokens
  assert.deepEqual(parseComposerSegments('参考 [图片 #1]', new Set()), [
    { kind: 'text', text: '参考 [图片 #1]', start: 0, end: 10 },
  ]);

  // Inline code `[图片 #2]` stays text, real [图片 #1] becomes atomic chip
  const codeSegs = parseComposerSegments(
    '@dev-lead 请看 [图片 #1]，但 `[图片 #2]` 是字面量代码',
    attached,
  );
  assert.deepEqual(
    codeSegs.filter((s) => s.kind === 'imageChip').map((s) => s.imageIndex),
    [1],
  );

  // Fenced code block skips [图片 #1], outside [图片 #1] and [图片 #3] become chips
  const fencedSegs = parseComposerSegments('```\n[图片 #1]\n```\n对照 [图片 #1] 与 [图片 #3]', attached);
  assert.deepEqual(
    fencedSegs.filter((s) => s.kind === 'imageChip').map((s) => s.imageIndex),
    [1, 3],
  );

  // Unattached index stays plain editable text when attachedImageIndices is supplied
  const filtered = parseComposerSegments('参考 [图片 #1] 和 [图片 #9]', new Set([1]));
  assert.deepEqual(
    filtered.filter((s) => s.kind === 'imageChip').map((s) => s.imageIndex),
    [1],
  );

  // Invalid indices (#0, #01, overflow) never become chips even without attachment filter
  const invalid = parseComposerSegments('[图片 #0] [图片 #01] [图片 #4294967296]');
  assert.equal(
    invalid.filter((s) => s.kind === 'imageChip').length,
    0,
  );
});

test('parseComposerSegments runs in strict O(N) time on adversarial single-line inline backticks & prefixes', () => {
  // Single-line 15,000 inline backtick spans + trailing chip (catches O(N^2) indexOf('\n') regression)
  const singleLineBackticks = `${'`a`'.repeat(15_000)} [图片 #1]`;
  const t0 = performance.now();
  const segs1 = parseComposerSegments(singleLineBackticks, new Set([1]));
  const elapsed1 = performance.now() - t0;
  assert.equal(serializeComposerSegments(segs1), singleLineBackticks);
  assert.equal(segs1.filter((s) => s.kind === 'imageChip').length, 1);
  assert.ok(elapsed1 < 100, `Expected linear O(N) single-line backtick parse (<100ms), took ${elapsed1.toFixed(2)}ms`);

  // Repeated broken prefixes + fenced backticks
  const huge = `${'[图片 #'.repeat(10_000)}[图片 #1] ${'`'.repeat(10_000)}`;
  const t1 = performance.now();
  const segs2 = parseComposerSegments(huge, new Set([1]));
  const elapsed2 = performance.now() - t1;
  assert.equal(serializeComposerSegments(segs2), huge);
  assert.equal(segs2.filter((s) => s.kind === 'imageChip').length, 1);
  assert.ok(elapsed2 < 100, `Expected linear O(N) parsing (<100ms), took ${elapsed2.toFixed(2)}ms`);
});

/* ============================================================================
   2. Atomic Selection Clamping & Single-Pass DOM Selection/Serialization
   ============================================================================ */

test('clampSelectionOutsideChips prevents cursor from ever landing inside a chip and expands partial range', () => {
  const text = '请看 [图片 #1] 这里';
  const attached = new Set([1]);
  // "[图片 #1]" occupies [3, 10)

  // Caret strictly inside chip snaps outside
  assert.deepEqual(clampSelectionOutsideChips(text, 5, 5, attached, 'left'), { start: 3, end: 3 });
  assert.deepEqual(clampSelectionOutsideChips(text, 5, 5, attached, 'right'), { start: 10, end: 10 });
  assert.deepEqual(clampSelectionOutsideChips(text, 4, 4, attached, 'nearest'), { start: 3, end: 3 });
  assert.deepEqual(clampSelectionOutsideChips(text, 8, 8, attached, 'nearest'), { start: 10, end: 10 });

  // Non-collapsed selection cutting half of chip expands to full chip atomically
  assert.deepEqual(clampSelectionOutsideChips(text, 1, 6, attached), { start: 1, end: 10 });
  assert.deepEqual(clampSelectionOutsideChips(text, 6, 12, attached), { start: 3, end: 12 });

  // Fast path with empty attachments leaves selection untouched
  assert.deepEqual(clampSelectionOutsideChips(text, 5, 5, new Set()), { start: 5, end: 5 });
});

test('renderComposerDom creates non-editable atomic chips and serializes deterministically to [图片 #N]', () => {
  const doc = createMockDocument();
  const root = doc.createElement('div');
  const attached = new Set([1, 3]);
  const meta = new Map([
    [1, { name: 'paste-20261217.png' }],
    [3, { name: '"><img src=x onerror=alert(1)>.png' }],
  ]);

  const draft = '[图片 #1] 另外，对比 [图片 #3] 和 `[图片 #1]`\n第二行\n';
  const hasChip = renderComposerDom(root, draft, attached, meta);
  assert.equal(hasChip, true);

  // Canonical serialization roundtrips 100% identically
  assert.equal(serializeComposerDom(root), draft);
  assert.equal(root.dataset.empty, 'false');

  // Verify chip DOM attributes & visual non-bracket label
  const chips = root.childNodes.filter((n) => isAtomicChipNode(n));
  assert.equal(chips.length, 2);
  assert.equal(getAtomicChipImageIndex(chips[0]), 1);
  assert.equal(chips[0].getAttribute('contenteditable'), 'false');
  assert.equal(chips[0].getAttribute('draggable'), 'false');
  assert.equal(chips[0].getAttribute('aria-label'), '[图片 #1]');
  assert.equal(chips[0].textContent, '图片#1');

  assert.equal(getAtomicChipImageIndex(chips[1]), 3);
  assert.equal(chips[1].getAttribute('contenteditable'), 'false');
  // Malicious filename NEVER injected as <img> element in DOM
  assert.equal(collectElementsByTag(root, 'IMG').length, 0);
  assert.equal(collectElementsByTag(root, 'SCRIPT').length, 0);

  // Trailing newline has explicit sentinel <br>
  const lastNode = root.childNodes[root.childNodes.length - 1];
  assert.equal(lastNode.nodeName, 'BR');
  assert.equal(lastNode.getAttribute(SENTINEL_BR_ATTR), 'true');
});

test('serializeComposerDomWithSelection snaps drag-selection chip descendants inclusively (start->chipStart, end->chipEnd)', () => {
  const doc = createMockDocument();
  const root = doc.createElement('div');
  const draft = '请看 [图片 #1] 这里';
  renderComposerDom(root, draft, new Set([1]));

  const textBefore = root.childNodes[0]; // "请看 "
  const chip = root.childNodes[1]; // [图片 #1] => [3, 10)
  const textAfter = root.childNodes[2]; // " 这里"
  const innerLabel = chip.childNodes[1]; // child span inside chip

  // Drag starting inside chip descendant to end of " 这里" -> MUST include entire chip [3, 13)
  const dragStartInsideChip = serializeComposerDomWithSelection(root, {
    startNode: innerLabel,
    startOffset: 0,
    endNode: textAfter,
    endOffset: 3,
    collapsed: false,
  });
  assert.equal(dragStartInsideChip.hasChip, true);
  assert.equal(dragStartInsideChip.text, draft);
  assert.equal(dragStartInsideChip.start, 3);
  assert.equal(dragStartInsideChip.end, 13);
  assert.equal(dragStartInsideChip.text.slice(dragStartInsideChip.start, dragStartInsideChip.end), '[图片 #1] 这里');

  // Drag starting at an interior child boundary of the chip element itself (chip, 1) -> MUST include chip [3, 13)
  const dragStartInteriorChip = serializeComposerDomWithSelection(root, {
    startNode: chip,
    startOffset: 1,
    endNode: textAfter,
    endOffset: 3,
    collapsed: false,
  });
  assert.equal(dragStartInteriorChip.start, 3);
  assert.equal(dragStartInteriorChip.end, 13);

  // Drag starting in textBefore and ending inside chip descendant -> MUST include entire chip [1, 10)
  const dragEndInsideChip = serializeComposerDomWithSelection(root, {
    startNode: textBefore,
    startOffset: 1,
    endNode: innerLabel,
    endOffset: 1,
    collapsed: false,
  });
  assert.equal(dragEndInsideChip.start, 1);
  assert.equal(dragEndInsideChip.end, 10);
  assert.equal(dragEndInsideChip.text.slice(dragEndInsideChip.start, dragEndInsideChip.end), '看 [图片 #1]');
});

test('serializeComposerDom normalizes NBSP, ZWS, browser bogus <br>, and <div> wrappers cleanly', () => {
  const doc = createMockDocument();

  // 1. Empty editor with browser placeholder <br>
  const emptyBr = doc.createElement('div');
  emptyBr.appendChild(doc.createElement('br'));
  assert.equal(serializeComposerDom(emptyBr), '');

  // 2. WebKit NBSP + ZWS around chip
  const nbspHost = doc.createElement('div');
  nbspHost.appendChild(createImageChipElement(doc, 1));
  nbspHost.appendChild(doc.createTextNode('\u00a0另外\u200b'));
  assert.equal(serializeComposerDom(nbspHost), '[图片 #1] 另外');

  // 3. Single trailing browser <br> after text is ignored (1 line), explicit newline uses sentinel <br>
  const singleTrail = doc.createElement('div');
  singleTrail.appendChild(doc.createTextNode('hello'));
  singleTrail.appendChild(doc.createElement('br'));
  assert.equal(serializeComposerDom(singleTrail), 'hello');

  const explicitNewline = doc.createElement('div');
  explicitNewline.appendChild(doc.createTextNode('hello'));
  explicitNewline.appendChild(doc.createElement('br'));
  const sentinel = doc.createElement('br');
  sentinel.setAttribute(SENTINEL_BR_ATTR, 'true');
  explicitNewline.appendChild(sentinel);
  assert.equal(serializeComposerDom(explicitNewline), 'hello\n');

  // 4. Browser <div> line wrappers serialize to clean LF newlines
  const divLines = doc.createElement('div');
  const line1 = doc.createElement('div');
  line1.appendChild(createImageChipElement(doc, 2));
  line1.appendChild(doc.createTextNode(' 顶部'));
  const line2 = doc.createElement('div');
  line2.appendChild(doc.createTextNode('底部'));
  divLines.appendChild(line1);
  divLines.appendChild(line2);
  assert.equal(serializeComposerDom(divLines), '[图片 #2] 顶部\n底部');
});

test('resolveDomPointFromCanonicalOffset & getCanonicalOffsetForDomPoint roundtrip and never enter chips', () => {
  const doc = createMockDocument();
  const root = doc.createElement('div');
  const attached = new Set([1, 2]);
  const draft = '前 [图片 #1][图片 #2]\n后';
  renderComposerDom(root, draft, attached);

  const chipRanges = parseComposerSegments(draft, attached)
    .filter((s) => s.kind === 'imageChip')
    .map((s) => [s.start, s.end]);

  for (let offset = 0; offset <= draft.length; offset += 1) {
    const pt = resolveDomPointFromCanonicalOffset(root, offset);
    let cur = pt.node;
    while (cur && cur !== root) {
      assert.equal(isAtomicChipNode(cur), false, `Caret leaked inside chip at offset ${offset}`);
      cur = cur.parentNode;
    }

    const mappedBack = getCanonicalOffsetForDomPoint(root, pt.node, pt.offset);
    const strictlyInsideChip = chipRanges.some(([s, e]) => offset > s && offset < e);
    if (!strictlyInsideChip) {
      assert.equal(mappedBack, offset, `Offset roundtrip mismatch at ${offset}`);
    } else {
      const matching = chipRanges.find(([s, e]) => offset > s && offset < e);
      assert.ok(
        mappedBack === matching[0] || mappedBack === matching[1],
        `Expected chip boundary for ${offset}, got ${mappedBack}`,
      );
    }
  }

  // Defensive: rogue DOM point inside chip snaps cleanly via explicit bias
  const firstChip = root.childNodes.find((n) => isAtomicChipNode(n));
  const innerLabel = firstChip.childNodes[1];
  assert.equal(getCanonicalOffsetForDomPoint(root, innerLabel, 1, 'start'), 2);
  assert.equal(getCanonicalOffsetForDomPoint(root, innerLabel, 1, 'end'), 9);
});

test('findPreviousAtomicChip & findNextAtomicChip detect adjacent chips and stop cleanly at block line boundaries', () => {
  const doc = createMockDocument();
  const root = doc.createElement('div');
  const t1 = doc.createTextNode('前');
  const c1 = createImageChipElement(doc, 1);
  const empty = doc.createTextNode('');
  const c2 = createImageChipElement(doc, 2);
  const t2 = doc.createTextNode('后');
  root.replaceChildren(t1, c1, empty, c2, t2);

  // Same-line adjacency across empty text nodes
  assert.equal(findPreviousAtomicChip(root, t2, 0), c2);
  assert.equal(findPreviousAtomicChip(root, t2, 1), null);
  assert.equal(findPreviousAtomicChip(root, empty, 0), c1);
  assert.equal(findNextAtomicChip(root, empty, 0), c2);
  assert.equal(findNextAtomicChip(root, t1, 1), c1);
  assert.equal(findPreviousAtomicChip(root, t1, 1), null);
  assert.equal(findNextAtomicChip(root, root, 1), c1);
  assert.equal(findPreviousAtomicChip(root, root, 1), null);

  // Block-wrapped lines (WebKit <div> quirk): Backspace at start of line 2 must NOT reach chip on line 1
  const blockRoot = doc.createElement('div');
  const divLine1 = doc.createElement('div');
  const chipLine1 = createImageChipElement(doc, 1);
  divLine1.appendChild(chipLine1);
  const divLine2 = doc.createElement('div');
  const textLine2 = doc.createTextNode('第二行');
  divLine2.appendChild(textLine2);
  blockRoot.replaceChildren(divLine1, divLine2);

  assert.equal(findPreviousAtomicChip(blockRoot, textLine2, 0), null);
  assert.equal(findNextAtomicChip(blockRoot, divLine1, 1), null);
});

/* ============================================================================
   3. Plain-Text Paste XSS Disinfection & Formatting Guard
   ============================================================================ */

test('extractSafeClipboardPlainText & renderComposerDom block rich HTML and XSS payloads completely', () => {
  let htmlRequested = false;
  const maliciousClipboard = {
    getData(type) {
      if (type === 'text/html') {
        htmlRequested = true;
        return '<div style="font-size:72px;color:red"><script>alert(1)</script><img src=x onerror=alert(1)>恶意富文本</div>';
      }
      if (type === 'text/plain') {
        return '<script>alert("xss")</script>\r\n<img src=x onerror=alert(1)>\u0000\u200b\u00a0正常文本';
      }
      return '';
    },
  };

  const extracted = extractSafeClipboardPlainText(maliciousClipboard);
  assert.equal(htmlRequested, false, 'Must NEVER read text/html from clipboard');
  assert.equal(extracted, '<script>alert("xss")</script>\n<img src=x onerror=alert(1)> 正常文本');

  // Render pasted XSS payload into DOM -> strictly inert text nodes, zero HTML tags parsed
  const doc = createMockDocument();
  const root = doc.createElement('div');
  const { nextText, nextCaret } = applyPlainTextReplacement('前缀 ', 3, 3, extracted, new Set([1]));
  assert.equal(nextCaret, nextText.length);
  renderComposerDom(root, nextText, new Set([1]));

  assert.equal(collectElementsByTag(root, 'SCRIPT').length, 0);
  assert.equal(collectElementsByTag(root, 'IMG').length, 0);
  assert.equal(collectElementsByTag(root, 'DIV').length, 0);
  assert.equal(serializeComposerDom(root), nextText);

  // Sanitizer normalizes mixed CRLF/CR/NBSP/null/ZWS
  assert.equal(sanitizePastedPlainText('a\r\nb\rc\u0000\u200b\u00a0d'), 'a\nb\nc d');

  // Rich formatting beforeinput types are blocked; plain text & IME composition allowed
  assert.equal(isFormattingInputType('formatBold'), true);
  assert.equal(isFormattingInputType('formatItalic'), true);
  assert.equal(isFormattingInputType('formatUnderline'), true);
  assert.equal(isFormattingInputType('insertLink'), true);
  assert.equal(isFormattingInputType('insertOrderedList'), true);
  assert.equal(isFormattingInputType('insertText'), false);
  assert.equal(isFormattingInputType('insertCompositionText'), false);
  assert.equal(isFormattingInputType('insertFromComposition'), false);
  assert.equal(isFormattingInputType('deleteContentBackward'), false);
});

/* ============================================================================
   4. Undo/Redo History & Attachment Deletion Stability
   ============================================================================ */

test('ComposerUndoStack supports coalesced typing, discrete chip ops, redo, and purges deleted attachments', () => {
  const stack = new ComposerUndoStack({ text: '', start: 0, end: 0 }, { maxEntries: 50, coalesceMs: 500 });

  // Rapid continuous typing coalesces into one undo step
  stack.record({ text: '请', start: 1, end: 1 }, { coalesce: true, now: 1000 });
  stack.record({ text: '请看', start: 2, end: 2 }, { coalesce: true, now: 1120 });
  assert.equal(stack.canUndo(), true);

  // Discrete atomic chip insertion creates a new undo boundary
  const inserted1 = insertImagePlaceholdersAtSelection('请看', 2, 2, [1]);
  stack.record({ text: inserted1.nextText, start: inserted1.nextCaret, end: inserted1.nextCaret }, { coalesce: false });

  // Insert second chip #2
  const inserted2 = insertImagePlaceholdersAtSelection(
    inserted1.nextText,
    inserted1.nextCaret,
    inserted1.nextCaret,
    [2],
  );
  stack.record({ text: inserted2.nextText, start: inserted2.nextCaret, end: inserted2.nextCaret }, { coalesce: false });
  assert.equal(stack.getCurrent().text, '请看 [图片 #1] [图片 #2] ');

  // Undo removes #2 cleanly
  const u1 = stack.undo();
  assert.equal(u1.text, '请看 [图片 #1] ');
  assert.equal(stack.canRedo(), true);

  // Redo restores #2 cleanly
  const r1 = stack.redo();
  assert.equal(r1.text, '请看 [图片 #1] [图片 #2] ');

  // User deletes attachment #1 from top attachment strip -> #2 stays #2 and Undo cannot resurrect #1!
  stack.purgeRemovedImageIndex(1);
  assert.equal(stack.getCurrent().text, '请看 [图片 #2] ');
  const uAfterPurge = stack.undo();
  assert.equal(uAfterPurge.text, '请看');
  assert.ok(!uAfterPurge.text.includes('[图片 #1]'));
  const uInitial = stack.undo();
  assert.equal(uInitial.text, '');
});

test('deleting attachment #1 removes all #1 chips while keeping #2/#3 indices untouched', () => {
  const initial = '[图片 #1] 顶部和 [图片 #2] 中部，再看 [图片 #1] 与 [图片 #3]';
  const removed = removeImagePlaceholderFromText(initial, 1, initial.length);
  assert.equal(removed.removedCount, 2);
  assert.equal(removed.nextText, '顶部和 [图片 #2] 中部，再看 与 [图片 #3]');

  const doc = createMockDocument();
  const root = doc.createElement('div');
  renderComposerDom(root, removed.nextText, new Set([2, 3]));
  const chips = root.childNodes.filter((n) => isAtomicChipNode(n)).map(getAtomicChipImageIndex);
  assert.deepEqual(chips, [2, 3]);
  assert.equal(serializeComposerDom(root), removed.nextText);
});

/* ============================================================================
   5. IME Composition Protection & Architectural Guardrails
   ============================================================================ */

test('IME composition guard protects WeChat WeType / macOS Apple Pinyin Enter commits and queues image ops safely', () => {
  const mkKey = (overrides = {}) => ({
    key: 'Enter',
    keyCode: 13,
    which: 13,
    isComposing: false,
    nativeEvent: { key: 'Enter', keyCode: 13, which: 13, isComposing: false },
    ...overrides,
  });

  // Active composition (isComposing=true / keyCode=229 / Process / composingActive=true)
  assert.equal(isImeComposingEvent(mkKey({ isComposing: true, nativeEvent: { isComposing: true, keyCode: 13 } })), true);
  assert.equal(isImeComposingEvent(mkKey({ keyCode: 229, nativeEvent: { isComposing: false, keyCode: 229 } })), true);
  assert.equal(isImeComposingEvent(mkKey({ key: 'Process' })), true);
  assert.equal(isImeComposingEvent(mkKey(), true), true);

  // Trailing ghost Enter right after compositionend (postLatch=true or within 280ms window)
  assert.equal(isImeComposingEvent(mkKey(), false, 0, true), true);
  assert.equal(isImeComposingEvent(mkKey(), false, performance.now(), false), true);

  // Normal physical Enter outside IME composition -> allowed to send
  assert.equal(isImeComposingEvent(mkKey(), false, 0, false), false);

  // Image insertion/removal queued during IME composition applies cleanly after compositionend
  const queued = applyImagePlaceholderOps('你好世界', 4, 4, [
    { kind: 'insert', indices: [1] },
    { kind: 'insert', indices: [2] },
    { kind: 'remove', imageIndex: 1 },
  ]);
  assert.equal(queued.changed, true);
  assert.equal(queued.nextText, '你好世界 [图片 #2] ');
});

test('AtomicComposerInput, Composer, MainContextMenu, and CSS preserve security, WKWebView, and IME guardrails', () => {
  const inputSrc = fs.readFileSync(
    new URL('../src/components/AtomicComposerInput.tsx', import.meta.url),
    'utf8',
  );
  const composerSrc = fs.readFileSync(
    new URL('../src/components/Composer.tsx', import.meta.url),
    'utf8',
  );
  const docSrc = fs.readFileSync(
    new URL('../src/lib/composerDocument.ts', import.meta.url),
    'utf8',
  );
  const ctxSrc = fs.readFileSync(
    new URL('../src/components/MainContextMenu.tsx', import.meta.url),
    'utf8',
  );
  const cssSrc = fs.readFileSync(
    new URL('../src/styles/composer-orca.css', import.meta.url),
    'utf8',
  );
  const pkgJson = JSON.parse(
    fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8'),
  );

  // Zero innerHTML / outerHTML / insertAdjacentHTML / dangerouslySetInnerHTML in editor & document model
  assert.equal(/\.(innerHTML|outerHTML)\s*=/.test(inputSrc), false);
  assert.equal(/\.(innerHTML|outerHTML)\s*=/.test(docSrc), false);
  assert.equal(/insertAdjacentHTML/.test(inputSrc), false);
  assert.equal(/insertAdjacentHTML/.test(docSrc), false);
  assert.equal(/dangerouslySetInnerHTML/.test(inputSrc), false);

  // IME guard runs before mentions and before Enter submit; ime.reset() protects unmount/disabled/switch/clear
  const imeGuardIdx = inputSrc.indexOf('ime.handleImeKeyDown(e)');
  const preKeyIdx = inputSrc.indexOf('onPreKeyDown?.(e)');
  const postKeyIdx = inputSrc.indexOf('onPostKeyDown?.(e)');
  assert.ok(imeGuardIdx > 0 && imeGuardIdx < preKeyIdx && preKeyIdx < postKeyIdx);
  assert.ok(inputSrc.includes('ime.reset()'), 'AtomicComposerInput must reset IME on unmount/disabled/resetSession');
  assert.ok(composerSrc.includes('composerIme.reset()'), 'Composer must reset IME on draftKey switch and clear');

  // WKWebView shortcuts: Cmd+A selectAll, Cmd+C/X on virtual or chip-only selections with safe rejection handling,
  // right-click/Ctrl+Click selection protection, insertFromPaste* & IME-guarded Cocoa delete
  assert.ok(inputSrc.includes("lowerKey === 'a'") && inputSrc.includes('selectAllContents()'));
  assert.ok(inputSrc.includes('ipc.writeClipboardText(selected).catch(() => {})'));
  assert.ok(inputSrc.includes('const isContextClick = e.button === 2 || (e.button === 0 && e.ctrlKey);'));
  assert.ok(inputSrc.includes("inputType.startsWith('insertFromPaste')"));
  assert.ok(inputSrc.includes("!ime.isComposingNow() &&\n        (inputType === 'deleteContentBackward' || inputType === 'deleteContentForward')"));
  assert.ok(inputSrc.includes('lastResolvedDomSelRef'));
  assert.ok(composerSrc.includes('const EMPTY_ATTACHMENTS: PromptAttachment[] = [];'));

  // Imperative-only data-empty ownership (no JSX data-empty prop that could race with IME compositionstart)
  assert.equal(/data-empty=/.test(inputSrc), false);
  assert.ok(inputSrc.includes('EMPTY_ATTACHMENTS'));

  // Composer syncs caretPos via sel.end on selectionchange/blur (avoids false @ / popups on chip click)
  assert.ok(composerSrc.includes('onSelectionChange={(sel) => {\n                selectionRef.current = sel;\n                setCaretPos(sel.end);'));
  assert.ok(composerSrc.includes('onBlur={(sel) => {\n                selectionRef.current = sel;\n                setCaretPos(sel.end);'));

  // readLiveSnapshot must stay pure (must NOT mutate selectionRef before notifySelectionIfChanged diffs it)
  const readLiveStart = inputSrc.indexOf('const readLiveSnapshot = useCallback(');
  const readLiveEnd = inputSrc.indexOf('const readLiveSelection = useCallback(', readLiveStart);
  assert.ok(readLiveStart > 0 && readLiveEnd > readLiveStart);
  const readLiveBody = inputSrc.slice(readLiveStart, readLiveEnd);
  assert.equal(readLiveBody.includes('selectionRef.current ='), false);

  // Virtual chip selection clears DOM selection cache & non-chip mousedown re-syncs collapsed selection
  assert.ok(inputSrc.includes('if (clearVirtualChipSelection()) {\n          notifySelectionIfChanged(readLiveSelection());'));
  assert.ok(inputSrc.includes('if (!attachedImageIndicesRef.current.has(idx)) {\n            pendingChipIndicesRef.current.add(idx);'));

  // Paste & drop both prevent default HTML insertion
  assert.ok(inputSrc.includes('extractSafeClipboardPlainText(e.clipboardData)'));
  assert.ok(inputSrc.includes('extractSafeClipboardPlainText(e.dataTransfer)'));

  // Atomic chip has contenteditable="false" and non-selectable CSS
  assert.ok(docSrc.includes("chip.setAttribute('contenteditable', 'false')"));
  assert.ok(cssSrc.includes('.orca-img-chip'));
  assert.ok(cssSrc.includes('user-select: none'));

  // MainContextMenu integrates canonical composer bridge
  assert.ok(ctxSrc.includes('__keelComposerBridge'));

  // Package version remains a valid semver string
  assert.match(pkgJson.version, /^\d+\.\d+\.\d+/);
});
