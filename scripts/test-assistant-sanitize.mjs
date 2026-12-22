import test from 'node:test';
import assert from 'node:assert/strict';
import {
  StreamingAssistantSanitizer,
  isLeakedSystemWakeUserText,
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
