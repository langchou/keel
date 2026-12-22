import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {
  StreamingAssistantSanitizer,
  filterVisibleStreamItems,
  hasVisibleAssistantContent,
  isLeakedSystemWakeUserText,
  isLegacyEmptyTurnPlaceholder,
  sanitizeAssistantDisplayText,
  trimEdgeBlankLines,
} from '../src/lib/assistantSanitize.ts';

function streamInChunks(input, chunkSize) {
  const s = new StreamingAssistantSanitizer();
  let out = '';
  const chars = Array.from(input);
  for (let i = 0; i < chars.length; i += chunkSize) {
    out += s.push(chars.slice(i, i + chunkSize).join(''));
  }
  out += s.finish();
  return s.strippedAny ? trimEdgeBlankLines(out) : out;
}

test('strips exact v0.4.18 screenshot synthetic wake turn and XML wrapper tags (full + incremental)', () => {
  const leaked = [
    '一针见血！原因非常明确：',
    '- 完成后我会验收两项都在且无遗漏再向你汇报。',
    'user',
    '<USER_REQUEST>',
    '[Keel Bot Standalone Conversation: 研发主管 (@chief)]',
    'You are acting directly as the dedicated Bot 研发主管 (@chief).',
    '',
    '[User Request]',
    '[系统唤醒 · 子任务进展回报]',
    '以下受委派的子任务线程有新进展，请审阅并决定下一步行动：',
    '',
    '### @fix-sidebar-bot-scroll — childThreadId: sub-fbd6eb8d | status: 已完成 (done)',
    '结果摘要：',
    '- 修复完成，提交 `b7b415bd`。',
    '',
    '当前仍有 2 个子任务未完结：@polish-todo-panel-ui (running)、@keel-visual-taste (running)。',
    '如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。',
    '</USER_REQUEST>',
    '<ADDITIONAL_METADATA>',
    'The current local time is: 2026-12-16T17:13:34+08:00.',
    '</ADDITIONAL_METADATA>',
  ].join('\n');

  const expected =
    '一针见血！原因非常明确：\n- 完成后我会验收两项都在且无遗漏再向你汇报。';
  assert.equal(sanitizeAssistantDisplayText(leaked), expected);
  assert.equal(sanitizeAssistantDisplayText(expected), expected);
  for (const sz of [1, 2, 3, 7, 19]) {
    assert.equal(streamInChunks(leaked, sz), expected, `chunkSize=${sz}`);
  }
});

test('streaming reply ending with inline code backticks never duplicates trailing backticks (P0-1)', () => {
  for (const sample of ['修复完成，提交 `b7b415bd`', '请查看 ``foo``', '结果 `a` 与 `b`']) {
    for (const sz of [1, 2, 5, 64]) {
      assert.equal(streamInChunks(sample, sz), sample);
    }
  }
});

test('preserves inline code, fenced code blocks, and prose discussing XML tags at line-start or paired (P0-3)', () => {
  const samples = [
    '截图里的新 Bug（原始子任务回报与 `</USER_REQUEST>` / `<ADDITIONAL_METADATA>` 标签泄漏进主聊天）已建单。\n主对话隐藏原始 `[系统唤醒 · 子任务进展回报]` 刷屏气泡。',
    '本次修复了 </USER_REQUEST> 和 <ADDITIONAL_METADATA> 泄漏进主聊天的问题，单测已全绿。',
    '本次修复了 <USER_REQUEST> 和 </USER_REQUEST> 泄漏进主聊天的问题。',
    '<USER_REQUEST> 标签会在 AGY 异常续写时泄漏进主聊天，下面分三步说明：\n1. 流式清洗\n2. 落盘清洗',
    '<USER_REQUEST> 与 `</USER_REQUEST>` 泄漏已修。',
    '[系统唤醒 · 子任务进展回报] 与 [系统唤醒 · 事项评论] 均已受控。',
    [
      '复现片段：',
      '```xml',
      '当前仍有 2 个子任务未完结：@polish-todo-panel-ui (running)。',
      '如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。',
      '</USER_REQUEST>',
      '<ADDITIONAL_METADATA>',
      'The current local time is: 2026-12-16T17:13:34+08:00.',
      '</ADDITIONAL_METADATA>',
      '```',
      '以上仅用于复现说明。',
    ].join('\n'),
    ['```yaml', 'role:', 'user', '```'].join('\n'),
  ];

  for (const sample of samples) {
    assert.equal(sanitizeAssistantDisplayText(sample), sample);
    assert.equal(streamInChunks(sample, 3), sample);
  }
});

test('leaked wake summary quoting backticked closing tag never escapes suppression early (P0-4)', () => {
  const leaked = [
    '主回复已完成。',
    'user',
    '<USER_REQUEST>',
    '[系统唤醒 · 子任务进展回报]',
    '以下受委派的子任务线程有新进展，请审阅并决定下一步行动：',
    '',
    '### @fix-wake-xml-leak — status: 已完成 (done)',
    '结果摘要：',
    '- 修复了 `</USER_REQUEST>` 和 `<ADDITIONAL_METADATA>` 标签泄漏进主聊天的问题。',
    '```xml',
    '</USER_REQUEST>',
    '```',
    '',
    '当前仍有 1 个子任务未完结：@ui (running)。',
    '如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。',
    '</USER_REQUEST>',
    '<ADDITIONAL_METADATA>',
    'The current local time is: 2026-12-16T17:13:34+08:00.',
    '</ADDITIONAL_METADATA>',
  ].join('\n');

  assert.equal(sanitizeAssistantDisplayText(leaked), '主回复已完成。');
  assert.equal(streamInChunks(leaked, 3), '主回复已完成。');
});

test('single-child question wake without footer exits suppression cleanly before real reply (P0-4)', () => {
  const rawQuestionWake = [
    '[系统唤醒 · 子任务进展回报]',
    '以下受委派的子任务线程有新进展，请审阅并决定下一步行动：',
    '',
    '### @worker-q — childThreadId: sub-1 | status: 等待回复 (waiting_reply)',
    '待回复问题 (questionId: q-1)：是否使用方案 A？',
    '候选选项：方案 A / 方案 B',
    '→ 请调用 `reply_child(child_thread_id="sub-1", question_id="q-1", answer=...)` 回复该子任务；若需用户亲自拍板，可向用户说明并等待。',
    '',
    '已向子任务回复采用方案 A。',
  ].join('\n');

  assert.equal(sanitizeAssistantDisplayText(rawQuestionWake), '已向子任务回复采用方案 A。');
  assert.equal(streamInChunks(rawQuestionWake, 4), '已向子任务回复采用方案 A。');
});

test('incremental StreamingAssistantSanitizer holds partial markers without flashing and streams username immediately (P0-2 / P1-1 / P1-3)', () => {
  const s1 = new StreamingAssistantSanitizer();
  assert.equal(s1.push('回复完成。\n'), '回复完成。');
  assert.equal(s1.push('user'), '');
  assert.equal(s1.push('\n<USER_'), '');
  assert.equal(s1.push('REQUEST>\n内部唤醒未闭合'), '');
  assert.equal(s1.finish(), '');

  // `username = "alice"` must not stall waiting for newline
  const s2 = new StreamingAssistantSanitizer();
  assert.equal(s2.push('user'), '');
  assert.equal(s2.push('name = "alice"'), 'username = "alice"');
  assert.equal(s2.finish(), '');

  // Code block containing `user\n` must never strip `user`
  const s3 = new StreamingAssistantSanitizer();
  assert.equal(s3.push('```yaml\nrole:\nuser\n'), '```yaml\nrole:\nuser\n');
  assert.equal(s3.push('```') + s3.finish(), '```');
});

test('strips orphan EOF closing tags with trailing spaces and collapses middle blank lines (P1-2 / P1-5)', () => {
  assert.equal(sanitizeAssistantDisplayText('完成。</USER_REQUEST>   '), '完成。');
  assert.equal(streamInChunks('完成。</USER_REQUEST>   ', 3), '完成。');
  assert.equal(
    streamInChunks('第一段。\n\n<USER_REQUEST>\nsteer\n</USER_REQUEST>\n\n第二段。', 3),
    '第一段。\n\n第二段。',
  );
});

test('isLeakedSystemWakeUserText guards raw wake, CRLF, and XML/bot-wrapped wake user bubbles (P2-1)', () => {
  assert.equal(isLeakedSystemWakeUserText('[系统唤醒 · 子任务进展回报]\n内容'), true);
  assert.equal(isLeakedSystemWakeUserText('<USER_REQUEST>\r\n[系统唤醒 · 事项评论]\r\n内容'), true);
  assert.equal(isLeakedSystemWakeUserText('user\n<USER_REQUEST>\n[系统唤醒 · 事项评论]'), true);
  assert.equal(
    isLeakedSystemWakeUserText(
      '<USER_REQUEST>\n[Keel Bot Standalone Conversation: 研发主管 (@chief)]\n内容',
    ),
    true,
  );
  assert.equal(isLeakedSystemWakeUserText('请帮我排查主聊天泄漏问题'), false);
});

test('Round 2 P1 regressions: metadata/prose after reply_child, glued close tags, inline known payload, escaped tag after code', () => {
  // P1-2a: single-child question wake followed by `<ADDITIONAL_METADATA>` + real reply
  const afterMeta = [
    '[系统唤醒 · 子任务进展回报]',
    '以下受委派的子任务线程有新进展，请审阅并决定下一步行动：',
    '',
    '### @worker-q — childThreadId: sub-1 | status: 等待回复 (waiting_reply)',
    '待回复问题 (questionId: q-1)：继续吗？',
    '→ 请调用 `reply_child(child_thread_id="sub-1", question_id="q-1", answer=...)` 回复该子任务；若需用户亲自拍板，可向用户说明并等待。',
    '<ADDITIONAL_METADATA>',
    'The current local time is: 2026-12-16T17:13:34+08:00.',
    '</ADDITIONAL_METADATA>',
    '',
    '已向子任务回复采用方案 A。',
  ].join('\n');
  assert.equal(sanitizeAssistantDisplayText(afterMeta), '已向子任务回复采用方案 A。');
  assert.equal(streamInChunks(afterMeta, 4), '已向子任务回复采用方案 A。');

  // P1-2b: single-child question wake followed by prose starting with `<USER_REQUEST> 标签...`
  const afterProse = [
    '[系统唤醒 · 子任务进展回报]',
    '以下受委派的子任务线程有新进展，请审阅并决定下一步行动：',
    '→ 请调用 `reply_child(child_thread_id="sub-1", question_id="q-1", answer=...)` 回复该子任务；若需用户亲自拍板，可向用户说明并等待。',
    '',
    '<USER_REQUEST> 标签泄漏问题已回复给子任务处理。',
  ].join('\n');
  assert.equal(
    sanitizeAssistantDisplayText(afterProse),
    '<USER_REQUEST> 标签泄漏问题已回复给子任务处理。',
  );
  assert.equal(
    streamInChunks(afterProse, 5),
    '<USER_REQUEST> 标签泄漏问题已回复给子任务处理。',
  );

  // P1-3: glued `</USER_REQUEST><ADDITIONAL_METADATA>` inside raw wake block
  const gluedClose = [
    '已收到。',
    '[系统唤醒 · 子任务进展回报]',
    '以下受委派的子任务线程有新进展，请审阅并决定下一步行动：',
    '如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。</USER_REQUEST><ADDITIONAL_METADATA>',
    'The current local time is: 2026-12-16T17:13:34+08:00.',
    '</ADDITIONAL_METADATA>',
  ].join('\n');
  assert.equal(sanitizeAssistantDisplayText(gluedClose), '已收到。');
  assert.equal(streamInChunks(gluedClose, 3), '已收到。');

  // P1-5: mid-line glued `<TAG><known payload>` spanning lines or unclosed at EOF
  const gluedMulti = '任务已完成。<USER_REQUEST>[系统唤醒 · 子任务进展回报]\n内容\n</USER_REQUEST>';
  assert.equal(sanitizeAssistantDisplayText(gluedMulti), '任务已完成。');
  assert.equal(streamInChunks(gluedMulti, 4), '任务已完成。');

  const gluedEof = '任务已完成。<ADDITIONAL_METADATA>The current local time is: 2026-12-16';
  assert.equal(sanitizeAssistantDisplayText(gluedEof), '任务已完成。');
  assert.equal(streamInChunks(gluedEof, 4), '任务已完成。');

  // P2-1: escaped tag immediately after closing inline code backtick
  const escapedAfterCode = '示例 `code`\\</USER_REQUEST>';
  assert.equal(sanitizeAssistantDisplayText(escapedAfterCode), escapedAfterCode);
  assert.equal(streamInChunks(escapedAfterCode, 3), escapedAfterCode);
});

test('Round 3 P1 regressions: long >256B wake lines, backtick in inline metadata, glued comment footer', () => {
  const longTitle = '修复左侧栏列表截断并支持折叠收起与多路并发子任务状态同步的完整方案验证说明'.repeat(8);
  const longCommentFooter =
    `已处理完毕。\n请结合当前上下文处理此评论；如需更新事项状态或补充记录请调用 \`bot_todo(update)\`，并在主聊天给出简短回复（可引用 [${longTitle}](keel://todo/42)）。`;
  assert.ok(longCommentFooter.length > 260);
  assert.equal(sanitizeAssistantDisplayText(longCommentFooter), '已处理完毕。');
  assert.equal(streamInChunks(longCommentFooter, 7), '已处理完毕。');

  const longPath = '/Users/dev/keel/' + 'nested_dir/'.repeat(25) + 'shot.png';
  const gluedLong = `任务已完成。<USER_REQUEST>[Attached Local Paths & Images: ${longPath}]\n内部说明\n</USER_REQUEST>`;
  assert.equal(sanitizeAssistantDisplayText(gluedLong), '任务已完成。');
  assert.equal(streamInChunks(gluedLong, 9), '任务已完成。');

  const gluedMetaBacktick =
    '任务已完成。<ADDITIONAL_METADATA>The user has uploaded `a.png`.\n</ADDITIONAL_METADATA>';
  assert.equal(sanitizeAssistantDisplayText(gluedMetaBacktick), '任务已完成。');
  assert.equal(streamInChunks(gluedMetaBacktick, 5), '任务已完成。');

  const gluedCommentWake = [
    '已处理评论。',
    '[系统唤醒 · 事项评论]',
    '事项 #12（修复泄漏）收到主人新评论：',
    '请结合当前上下文处理此评论；如需更新事项状态或补充记录请调用 `bot_todo(update)`，并在主聊天给出简短回复（可引用 [修复泄漏](keel://todo/12)）。</USER_REQUEST><ADDITIONAL_METADATA>',
    'The current local time is: 2026-12-16T17:13:34+08:00.',
    '</ADDITIONAL_METADATA>',
  ].join('\n');
  assert.equal(sanitizeAssistantDisplayText(gluedCommentWake), '已处理评论。');
  assert.equal(streamInChunks(gluedCommentWake, 4), '已处理评论。');

  const replyChildGlued = [
    '[系统唤醒 · 子任务进展回报]',
    '以下受委派的子任务线程有新进展，请审阅并决定下一步行动：',
    '→ 请调用 `reply_child(child_thread_id="sub-1", question_id="q-1", answer=...)` 回复该子任务；若需用户亲自拍板，可向用户说明并等待。',
    '</USER_REQUEST><ADDITIONAL_METADATA>',
    'The current local time is: 2026-12-16T17:13:34+08:00.',
    '</ADDITIONAL_METADATA>',
    '已回复子任务。',
  ].join('\n');
  assert.equal(sanitizeAssistantDisplayText(replyChildGlued), '已回复子任务。');
  assert.equal(streamInChunks(replyChildGlued, 4), '已回复子任务。');

  // Final-gate P1-1: `reply_child` wake followed by prose starting with `</USER_REQUEST> 标签...`
  const replyChildProse = [
    '[系统唤醒 · 子任务进展回报]',
    '以下受委派的子任务线程有新进展，请审阅并决定下一步行动：',
    '→ 请调用 `reply_child(child_thread_id="sub-1", question_id="q-1", answer=...)` 回复该子任务；若需用户亲自拍板，可向用户说明并等待。',
    '',
    '</USER_REQUEST> 标签泄漏已回复子任务处理。',
    '后续正文完整保留。',
  ].join('\n');
  const expectedProse = '</USER_REQUEST> 标签泄漏已回复子任务处理。\n后续正文完整保留。';
  assert.equal(sanitizeAssistantDisplayText(replyChildProse), expectedProse);
  for (const sz of [1, 3, 5, 15]) {
    assert.equal(streamInChunks(replyChildProse, sz), expectedProse, `chunkSize=${sz}`);
  }

  // P2-1: orphan comment footer in Normal mode glued to `</USER_REQUEST><ADDITIONAL_METADATA>`
  const orphanGlued = [
    '已处理评论。',
    '请结合当前上下文处理此评论；如需更新事项状态或补充记录请调用 `bot_todo(update)`，并在主聊天给出简短回复（可引用 [修复](keel://todo/12)）。</USER_REQUEST><ADDITIONAL_METADATA>',
    'The current local time is: 2026-12-16T17:13:34+08:00.',
    '</ADDITIONAL_METADATA>',
  ].join('\n');
  assert.equal(sanitizeAssistantDisplayText(orphanGlued), '已处理评论。');
  assert.equal(streamInChunks(orphanGlued, 5), '已处理评论。');
});

test('#40 empty-turn legacy placeholder stripping preserves prose discussing the phrase', () => {
  // Exact fullwidth & ASCII legacy placeholders (including surrounding whitespace) -> stripped to ''
  for (const legacy of [
    '（本轮未返回文本内容）',
    '  （本轮未返回文本内容）\n',
    '\u3000（本轮未返回文本内容）\t',
    '(本轮未返回文本内容)',
    '\n (本轮未返回文本内容) \r\n',
  ]) {
    assert.equal(isLegacyEmptyTurnPlaceholder(legacy), true, `expected match: ${JSON.stringify(legacy)}`);
    assert.equal(sanitizeAssistantDisplayText(legacy), '');
  }

  // Real prose quoting or explaining the placeholder MUST stay 100% intact
  for (const prose of [
    '已移除「（本轮未返回文本内容）」占位文案。',
    '修复前 client.rs 会返回（本轮未返回文本内容）',
    '（本轮未返回文本内容）已在 #40 移除。',
    'Normal assistant reply',
  ]) {
    assert.equal(isLegacyEmptyTurnPlaceholder(prose), false, `must not match prose: ${prose}`);
    assert.equal(sanitizeAssistantDisplayText(prose), prose);
  }

  // Control characters must NOT be treated as trim whitespace (matches JS/Rust trim())
  assert.equal(isLegacyEmptyTurnPlaceholder('\x00（本轮未返回文本内容）'), false);
  assert.equal(isLegacyEmptyTurnPlaceholder('（本轮未返回文本内容）\x07'), false);

  // Wake leak followed by legacy placeholder -> strips both cleanly to ''
  const wakePlusLegacy = [
    '[系统唤醒 · 子任务进展回报]',
    '以下受委派的子任务线程有新进展，请审阅并决定下一步行动：',
    '如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。',
    '（本轮未返回文本内容）',
  ].join('\n');
  assert.equal(sanitizeAssistantDisplayText(wakePlusLegacy), '');
});

test('#40 assistant visibility & stream filtering across Scenarios A/B/C/D', () => {
  // Scenario A/B: thought-only or tool-only turns with empty text remain visible
  assert.equal(
    hasVisibleAssistantContent({ text: '', thought: '已分析改动范围' }),
    true,
  );
  assert.equal(
    hasVisibleAssistantContent({
      text: '',
      toolCalls: [{ id: 'tc-1', toolName: 'delegate_task', status: 'done' }],
    }),
    true,
  );

  // Scenario C: legacy DB row with placeholder + thought/tools remains visible (placeholder hidden)
  assert.equal(
    hasVisibleAssistantContent({
      text: '（本轮未返回文本内容）',
      thought: '思考了 20 秒',
      toolCalls: [{ id: 'tc-1', toolName: 'delegate_task', status: 'done' }],
    }),
    true,
  );

  // Scenario C/D: placeholder-only or completely empty assistant row (even with metrics) is hidden
  assert.equal(
    hasVisibleAssistantContent({ text: '（本轮未返回文本内容）' }),
    false,
  );
  assert.equal(
    hasVisibleAssistantContent({ text: '   \n  ', thought: '  ', toolCalls: [] }),
    false,
  );
  assert.equal(
    hasVisibleAssistantContent({
      text: '',
      memoryWrite: { undone: true },
    }),
    false,
  );
  assert.equal(
    hasVisibleAssistantContent({
      text: '',
      memoryWrite: { undone: false },
    }),
    true,
  );
  assert.equal(
    hasVisibleAssistantContent({
      text: '',
      artifactId: 'art-1',
    }),
    true,
  );

  // filterVisibleStreamItems returns original array reference when all items are visible
  const cleanStream = [
    { id: 'u1', type: 'user', text: 'hi' },
    { id: 'a1', type: 'assistant', text: '', thought: 'ok' },
  ];
  assert.equal(filterVisibleStreamItems(cleanStream), cleanStream);

  // Filters out Scenario C/D ghost rows while retaining user + valid tool/thought-only assistant rows
  const mixedStream = [
    { id: 'u1', type: 'user', text: '对比两个项目' },
    { id: 'u2', type: 'user', text: '另外，把原生 keel 砍了' },
    {
      id: 'a-tool-only',
      type: 'assistant',
      text: '（本轮未返回文本内容）',
      thought: '已思考 20s',
      toolCalls: [{ id: 'tc-1', toolName: 'delegate_task', status: 'done' }],
    },
    { id: 'a-ghost-legacy', type: 'assistant', text: '（本轮未返回文本内容）' },
    { id: 'a-ghost-empty', type: 'assistant', text: '   ' },
    { id: 'del-1', type: 'delegation_card', slug: 'release' },
  ];
  assert.deepEqual(
    filterVisibleStreamItems(mixedStream).map((it) => it.id),
    ['u1', 'u2', 'a-tool-only', 'del-1'],
  );
});

test('#40 UI renders no empty .msg-body wrapper and tightens disclosure spacing', () => {
  const root = path.resolve(import.meta.dirname, '..');
  const rowSrc = fs.readFileSync(path.join(root, 'src/components/StreamItemRow.tsx'), 'utf8');
  assert.ok(
    rowSrc.includes('{hasDisplayText && (\n          <div className="msg-body">'),
    'StreamItemRow must omit .msg-body completely when displayText is empty',
  );
  const subSrc = fs.readFileSync(path.join(root, 'src/components/ChildThreadStagePanel.tsx'), 'utf8');
  assert.ok(
    subSrc.includes('{hasDisplayText && (\n                          <div className="msg-body">'),
    'ChildThreadStagePanel must omit .msg-body completely when displayText is empty',
  );
  const compCss = fs.readFileSync(path.join(root, 'src/styles/components.css'), 'utf8');
  assert.ok(
    compCss.includes('.tool-disclosure + .turn-metrics-bar'),
    'components.css must tighten spacing between disclosure bar and metrics bar',
  );
  const actionCss = fs.readFileSync(path.join(root, 'src/styles/composer-chat-orca.css'), 'utf8');
  assert.ok(
    actionCss.includes('.tool-disclosure + .turn-action-bar.role-assistant'),
    'composer-chat-orca.css must tighten spacing between disclosure bar and assistant action bar',
  );

  // P0-1 regression: cancelled turns WITH real partial reply text must NOT be skipped in App.tsx
  const appSrc = fs.readFileSync(path.join(root, 'src/App.tsx'), 'utf8');
  assert.ok(
    appSrc.includes('isEmptyGhostAssistant || (isCancelledReply && !hasRealReplyText)'),
    'App.tsx must preserve cancelled turns that already produced partial reply text',
  );

  // P1-2 regression: VirtualizedStreamList defaultEstimateItemHeight uses O(1) isLegacyEmptyTurnPlaceholder
  const vslSrc = fs.readFileSync(path.join(root, 'src/components/VirtualizedStreamList.tsx'), 'utf8');
  assert.ok(
    vslSrc.includes('isLegacyEmptyTurnPlaceholder(rawText)'),
    'VirtualizedStreamList must use O(1) isLegacyEmptyTurnPlaceholder instead of full sanitizer',
  );
  assert.equal(
    vslSrc.includes('sanitizeAssistantDisplayText'),
    false,
    'VirtualizedStreamList must not run full sanitizeAssistantDisplayText on every prefix-offset recalc',
  );
});

test('#40 P1-1 context-aware visibility matches StreamItemRow firewall/artifact/memory rules', () => {
  const ctxWithFirewall = {
    artifacts: [{ id: 'art-live' }],
    globalAgents: [
      {
        handle: '@chief',
        memoryScope: 'global',
        memoryItems: [{ id: 'mem-live' }],
      },
    ],
    repoFirewall: true,
  };
  const ctxOpen = { ...ctxWithFirewall, repoFirewall: false };

  // Stale/deleted memory ref & deleted artifact must be hidden when runtime context is passed
  assert.equal(
    hasVisibleAssistantContent({ author: '@chief', text: '', memoryRefs: ['mem-deleted'] }, ctxOpen),
    false,
  );
  assert.equal(
    hasVisibleAssistantContent({ author: '@chief', text: '', artifactId: 'art-deleted' }, ctxOpen),
    false,
  );
  // Active memory ref visible when firewall is off, hidden when firewall is on
  assert.equal(
    hasVisibleAssistantContent({ author: '@chief', text: '', memoryRefs: ['mem-live'] }, ctxOpen),
    true,
  );
  assert.equal(
    hasVisibleAssistantContent(
      { author: '@chief', text: '', memoryRefs: ['mem-live'] },
      ctxWithFirewall,
    ),
    false,
  );
  // Active artifact still visible even under firewall
  assert.equal(
    hasVisibleAssistantContent({ author: '@chief', text: '', artifactId: 'art-live' }, ctxWithFirewall),
    true,
  );

  const items = [
    { id: 'u1', type: 'user', text: 'hi' },
    { id: 'a-mem-only', type: 'assistant', author: '@chief', text: '', memoryRefs: ['mem-live'] },
    { id: 'a-real', type: 'assistant', author: '@chief', text: 'ok' },
  ];
  assert.deepEqual(
    filterVisibleStreamItems(items, ctxWithFirewall).map((x) => x.id),
    ['u1', 'a-real'],
  );
  assert.equal(filterVisibleStreamItems(items, ctxOpen), items);
});
