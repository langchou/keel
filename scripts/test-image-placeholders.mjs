import test from 'node:test';
import assert from 'node:assert/strict';
import {
  applyImagePlaceholderOps,
  assignImageIndices,
  formatImagePlaceholder,
  insertImagePlaceholdersAtSelection,
  isValidImageIndex,
  MAX_IMAGE_INDEX,
  normalizeAttachmentsWithImageIndices,
  removeAttachmentAndSyncSeq,
  removeImagePlaceholderFromText,
  resolveImageIndexList,
  tokenizeUserTextWithImageRefs,
} from '../src/lib/imagePlaceholders.ts';

function mkImg(id, path, imageIndex = undefined) {
  return {
    id,
    kind: 'image',
    path,
    name: path.split('/').pop() || `${id}.png`,
    mimeType: 'image/png',
    isDirectory: false,
    ...(imageIndex !== undefined ? { imageIndex } : {}),
  };
}

function mkFile(id, path, isDirectory = false) {
  return {
    id,
    kind: 'file',
    path,
    name: path.split('/').pop() || id,
    mimeType: null,
    isDirectory,
  };
}

test('assignImageIndices assigns monotonic 1-based numbers and keeps remaining indices stable on delete', () => {
  // Add first image -> #1
  const r1 = assignImageIndices([], [mkImg('a', '/tmp/a.png')], 0);
  assert.equal(r1.nextSeq, 1);
  assert.deepEqual(
    r1.addedImages.map((i) => i.imageIndex),
    [1],
  );
  assert.equal(r1.nextAttachments[0].imageIndex, 1);

  // Add file + second image -> file stays unnumbered, image gets #2
  const r2 = assignImageIndices(
    r1.nextAttachments,
    [mkFile('f1', '/repo/src/main.ts'), mkImg('b', '/tmp/b.png')],
    r1.nextSeq,
  );
  assert.equal(r2.nextSeq, 2);
  assert.equal(r2.nextAttachments.length, 3);
  assert.equal(r2.nextAttachments[1].imageIndex, undefined);
  assert.equal(r2.nextAttachments[2].imageIndex, 2);

  // Delete #1 -> #2 MUST remain #2 (never shift to #1!), nextSeq stays 2
  const del1 = removeAttachmentAndSyncSeq(r2.nextAttachments, 'a', r2.nextSeq);
  assert.equal(del1.removedImageIndex, 1);
  assert.equal(del1.nextSeq, 2);
  assert.deepEqual(
    del1.nextAttachments.filter((a) => a.kind === 'image').map((a) => [a.id, a.imageIndex]),
    [['b', 2]],
  );

  // Add third image -> gets #3 monotonically (does not reuse deleted #1)
  const r3 = assignImageIndices(del1.nextAttachments, [mkImg('c', '/tmp/c.png')], del1.nextSeq);
  assert.equal(r3.nextSeq, 3);
  assert.deepEqual(
    r3.nextAttachments.filter((a) => a.kind === 'image').map((a) => [a.id, a.imageIndex]),
    [
      ['b', 2],
      ['c', 3],
    ],
  );

  // Delete #3 (last image) -> #2 remains #2, nextSeq stays 3 so next image is #4 (monotonic)
  const del3 = removeAttachmentAndSyncSeq(r3.nextAttachments, 'c', r3.nextSeq);
  assert.equal(del3.removedImageIndex, 3);
  assert.equal(del3.nextSeq, 3);
  const r4 = assignImageIndices(del3.nextAttachments, [mkImg('d', '/tmp/d.png')], del3.nextSeq);
  assert.equal(r4.nextSeq, 4);
  assert.deepEqual(
    r4.addedImages.map((i) => i.imageIndex),
    [4],
  );

  // Remove ALL remaining images (file still attached) -> sequence resets to 0
  const del2 = removeAttachmentAndSyncSeq(r4.nextAttachments, 'b', r4.nextSeq);
  const del4 = removeAttachmentAndSyncSeq(del2.nextAttachments, 'd', del2.nextSeq);
  assert.equal(del4.nextSeq, 0);
  assert.equal(del4.nextAttachments.length, 1);
  assert.equal(del4.nextAttachments[0].id, 'f1');

  // Adding a fresh image after all images removed (or after send) restarts at #1
  const rFresh = assignImageIndices(del4.nextAttachments, [mkImg('e', '/tmp/e.png')], del4.nextSeq);
  assert.equal(rFresh.nextSeq, 1);
  assert.deepEqual(
    rFresh.addedImages.map((i) => i.imageIndex),
    [1],
  );
});

test('assignImageIndices deduplicates existing paths without advancing image sequence', () => {
  const r1 = assignImageIndices([], [mkImg('a', '/tmp/same.png')], 0);
  const r2 = assignImageIndices(
    r1.nextAttachments,
    [mkImg('a-dup', '/tmp/same.png'), mkImg('b', '/tmp/other.png')],
    r1.nextSeq,
  );
  assert.equal(r2.nextAttachments.length, 2);
  assert.deepEqual(
    r2.addedImages.map((i) => [i.id, i.imageIndex]),
    [['b', 2]],
  );
  assert.equal(r2.nextSeq, 2);
});

test('resolveImageIndexList matches backend 2-pass rule for legacy, sparse, and colliding indices', () => {
  // Legacy unnumbered images get 1, 2
  const legacy = [mkFile('f1', '/a.ts'), mkImg('i1', '/1.png'), mkImg('i2', '/2.png')];
  assert.deepEqual(resolveImageIndexList(legacy), [null, 1, 2]);

  // Sparse explicit indices (#2, #5) preserved
  const sparse = [mkImg('i2', '/2.png', 2), mkImg('i5', '/5.png', 5)];
  assert.deepEqual(resolveImageIndexList(sparse), [2, 5]);

  // Mixed legacy + explicit #2 -> legacy gets unused #1, explicit keeps #2
  const mixed = [mkImg('leg', '/leg.png'), mkImg('exp', '/exp.png', 2)];
  assert.deepEqual(resolveImageIndexList(mixed), [1, 2]);

  // Defensive duplicate explicit #1 + #1 -> first keeps #1, second gets #2
  const dup = [mkImg('d1', '/d1.png', 1), mkImg('d2', '/d2.png', 1)];
  assert.deepEqual(resolveImageIndexList(dup), [1, 2]);

  // Upper bound matches Rust u32 (rejects > 0xffffffff, 0, negatives, floats)
  assert.equal(isValidImageIndex(1), true);
  assert.equal(isValidImageIndex(MAX_IMAGE_INDEX), true);
  assert.equal(isValidImageIndex(MAX_IMAGE_INDEX + 1), false);
  assert.equal(isValidImageIndex(0), false);
  assert.equal(isValidImageIndex(-1), false);
  assert.equal(isValidImageIndex(1.5), false);

  const normalized = normalizeAttachmentsWithImageIndices(dup, 1);
  assert.equal(normalized.nextSeq, 2);
  assert.deepEqual(
    normalized.attachments.map((a) => a.imageIndex),
    [1, 2],
  );
});

test('insertImagePlaceholdersAtSelection inserts cleanly with smart single spacing and caret placement', () => {
  // Empty input -> "[图片 #1] ", caret after trailing space so user can type immediately
  const empty = insertImagePlaceholdersAtSelection('', 0, 0, [1]);
  assert.equal(empty.nextText, '[图片 #1] ');
  assert.equal(empty.nextCaret, empty.nextText.length);

  // Consecutive paste right after first -> "[图片 #1] [图片 #2] " (no double space)
  const second = insertImagePlaceholdersAtSelection(
    empty.nextText,
    empty.nextCaret,
    empty.nextCaret,
    [2],
  );
  assert.equal(second.nextText, '[图片 #1] [图片 #2] ');
  assert.equal(second.nextCaret, second.nextText.length);

  // Multi-image drop at once
  const multi = insertImagePlaceholdersAtSelection('请对比', 3, 3, [1, 2]);
  assert.equal(multi.nextText, '请对比 [图片 #1] [图片 #2] ');
  assert.equal(multi.nextCaret, multi.nextText.length);

  // Mid-sentence insertion without surrounding spaces
  const mid = insertImagePlaceholdersAtSelection('请看这里弹窗被裁切了', 2, 2, [1]);
  assert.equal(mid.nextText, '请看 [图片 #1] 这里弹窗被裁切了');
  assert.equal(mid.nextText.slice(0, mid.nextCaret), '请看 [图片 #1] ');

  // Mid-sentence insertion with existing space before cursor -> no double leading space
  const afterSpace = insertImagePlaceholdersAtSelection('请看 这里', 3, 3, [2]);
  assert.equal(afterSpace.nextText, '请看 [图片 #2] 这里');
  assert.equal(afterSpace.nextText.slice(0, afterSpace.nextCaret), '请看 [图片 #2] ');

  // Mid-sentence insertion right before existing space -> no double trailing space
  const beforeSpace = insertImagePlaceholdersAtSelection('请看 这里', 2, 2, [2]);
  assert.equal(beforeSpace.nextText, '请看 [图片 #2] 这里');
  assert.equal(beforeSpace.nextText.slice(0, beforeSpace.nextCaret), '请看 [图片 #2]');

  // Selection replacement
  const replace = insertImagePlaceholdersAtSelection('对比这张图和下一张', 2, 5, [3]);
  assert.equal(replace.nextText, '对比 [图片 #3] 和下一张');
  assert.equal(replace.nextText.slice(0, replace.nextCaret), '对比 [图片 #3] ');

  // Start of new line preserves newline without extra leading space
  const newline = insertImagePlaceholdersAtSelection('第一行\n', 4, 4, [1]);
  assert.equal(newline.nextText, '第一行\n[图片 #1] ');
  assert.equal(newline.nextCaret, newline.nextText.length);
});

test('removeImagePlaceholderFromText cleans deleted placeholders tidily without harming neighbors or newlines', () => {
  // Only token + trailing space -> empty string
  assert.deepEqual(removeImagePlaceholderFromText('[图片 #1] ', 1, 8), {
    nextText: '',
    nextCaret: 0,
    removedCount: 1,
  });

  // Leading token before text -> no leftover leading space
  assert.deepEqual(removeImagePlaceholderFromText('[图片 #1] 这里弹窗被裁切了', 1, 16), {
    nextText: '这里弹窗被裁切了',
    nextCaret: 8,
    removedCount: 1,
  });

  // Trailing token after text -> no leftover trailing space
  assert.deepEqual(removeImagePlaceholderFromText('这里弹窗被裁切了 [图片 #2]', 2, 16), {
    nextText: '这里弹窗被裁切了',
    nextCaret: 8,
    removedCount: 1,
  });

  // Middle token between two others -> keeps exactly one space
  assert.deepEqual(
    removeImagePlaceholderFromText('[图片 #1] [图片 #2] [图片 #3] 对比', 2, 26),
    {
      nextText: '[图片 #1] [图片 #3] 对比',
      nextCaret: 18,
      removedCount: 1,
    },
  );

  // Adjacent duplicate references to the same deleted image -> collapsed cleanly
  assert.deepEqual(
    removeImagePlaceholderFromText('请看 [图片 #2] [图片 #2] 这里', 2, 21),
    {
      nextText: '请看 这里',
      nextCaret: 5,
      removedCount: 1,
    },
  );

  // Non-adjacent duplicate references to the same deleted image -> all removed
  const multiRef = removeImagePlaceholderFromText(
    '[图片 #1] 顶部和 [图片 #1] 底部都有问题，参考 [图片 #10] 和 [图片 #12]',
    1,
    10,
  );
  assert.equal(multiRef.nextText, '顶部和 底部都有问题，参考 [图片 #10] 和 [图片 #12]');
  assert.equal(multiRef.removedCount, 2);

  // Preserves explicit multiline layout
  const multiline = removeImagePlaceholderFromText('第一行\n[图片 #2] 报错位置\n第三行', 2, 20);
  assert.equal(multiline.nextText, '第一行\n报错位置\n第三行');

  // Caret inside deleted token lands cleanly at deletion boundary
  const caretInside = removeImagePlaceholderFromText('请看 [图片 #1] 这里', 5, 5);
  assert.equal(caretInside.nextText, '请看 [图片 #1] 这里'); // #5 not present
  const caretInsideHit = removeImagePlaceholderFromText('请看 [图片 #1] 这里', 1, 6);
  assert.equal(caretInsideHit.nextText, '请看 这里');
  assert.equal(caretInsideHit.nextCaret, 3);
});

test('tokenizeUserTextWithImageRefs highlights placeholders losslessly without breaking inline code or mentions', () => {
  const sample =
    '@dev-lead 请看 [图片 #1] 这里，但 `[图片 #2]` 是字面量代码，再对照 [图片 #3] 和 test@example.com';
  const tokens = tokenizeUserTextWithImageRefs(sample);

  // Lossless plain-text roundtrip invariant
  assert.equal(
    tokens.map((t) => t.raw).join(''),
    sample,
  );

  assert.deepEqual(
    tokens.filter((t) => t.kind !== 'text'),
    [
      { kind: 'mention', raw: '@dev-lead' },
      { kind: 'imageRef', raw: formatImagePlaceholder(1), imageIndex: 1 },
      { kind: 'code', raw: '`[图片 #2]`', value: '[图片 #2]' },
      { kind: 'imageRef', raw: formatImagePlaceholder(3), imageIndex: 3 },
    ],
  );
});

test('applyImagePlaceholderOps chains queued IME insert/remove ops without tearing selected text or reversing order', () => {
  // Selected range "请看这里" (0..4) followed by two queued inserts (#1 then #2)
  const replaced = applyImagePlaceholderOps('请看这里', 0, 4, [
    { kind: 'insert', indices: [1] },
    { kind: 'insert', indices: [2] },
  ]);
  assert.equal(replaced.changed, true);
  assert.equal(replaced.nextText, '[图片 #1] [图片 #2] ');
  assert.equal(replaced.nextCaret, replaced.nextText.length);

  // Mid-sentence caret with queued insert #1, insert #2, then remove #1
  const midChain = applyImagePlaceholderOps('请看这里', 2, 2, [
    { kind: 'insert', indices: [1] },
    { kind: 'insert', indices: [2] },
    { kind: 'remove', imageIndex: 1 },
  ]);
  assert.equal(midChain.changed, true);
  assert.equal(midChain.nextText, '请看 [图片 #2] 这里');
  assert.equal(midChain.nextText.slice(0, midChain.nextCaret), '请看 [图片 #2] ');
});

test('removeImagePlaceholderFromText runs in linear O(N) time on adversarial whitespace (no polynomial ReDoS)', () => {
  const hugePadding = ' '.repeat(50_000);
  const input = `${hugePadding}x ${hugePadding}[图片 #1] 末尾`;
  const t0 = performance.now();
  const res = removeImagePlaceholderFromText(input, 1, input.length);
  const elapsedMs = performance.now() - t0;
  assert.equal(res.removedCount, 1);
  assert.equal(res.nextText, `${hugePadding}x 末尾`);
  assert.ok(elapsedMs < 100, `Expected linear O(N) removal (<100ms), took ${elapsedMs.toFixed(2)}ms`);
});
