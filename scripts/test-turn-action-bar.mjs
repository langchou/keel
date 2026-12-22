import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import ts from 'typescript';
import {
  TURN_COPY_FEEDBACK_MS,
  canCopyTurnText,
  copyTurnText,
  createTurnCopyController,
  getRestoreCheckpointMeta,
  getTurnCopyLabel,
  hasTurnActionFeedback,
  nextRestoreConfirmStep,
} from '../src/lib/turnActionBar.ts';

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

function collectNodes(root, predicate, acc = []) {
  const visit = (node) => {
    if (predicate(node)) acc.push(node);
    ts.forEachChild(node, visit);
  };
  visit(root);
  return acc;
}

function getJsxTagName(el) {
  const opening = ts.isJsxElement(el) ? el.openingElement : el;
  return opening.tagName.getText();
}

function getJsxAttr(el, attrName) {
  const opening = ts.isJsxElement(el) ? el.openingElement : el;
  for (const prop of opening.attributes.properties) {
    if (ts.isJsxAttribute(prop) && prop.name.getText() === attrName) {
      return prop;
    }
  }
  return null;
}

function getJsxAttrNames(el) {
  const opening = ts.isJsxElement(el) ? el.openingElement : el;
  return opening.attributes.properties
    .filter((prop) => ts.isJsxAttribute(prop))
    .map((prop) => prop.name.getText());
}

function getJsxStringAttr(el, attrName) {
  const attr = getJsxAttr(el, attrName);
  if (!attr?.initializer) return null;
  if (ts.isStringLiteral(attr.initializer)) return attr.initializer.text;
  if (
    ts.isJsxExpression(attr.initializer) &&
    attr.initializer.expression &&
    ts.isStringLiteral(attr.initializer.expression)
  ) {
    return attr.initializer.expression.text;
  }
  return null;
}

function getJsxExprText(el, attrName) {
  const attr = getJsxAttr(el, attrName);
  if (!attr?.initializer) return null;
  if (ts.isStringLiteral(attr.initializer)) return attr.initializer.text;
  if (ts.isJsxExpression(attr.initializer) && attr.initializer.expression) {
    return attr.initializer.expression.getText();
  }
  return null;
}

/**
 * Recursively finds any visible text content rendered inside a JSX button,
 * including raw JSX text, `<span>` labels, `<m.span>` text children, and
 * string/template/conditional JSX expressions, while ignoring pure icon components.
 */
function collectVisibleButtonText(btnEl) {
  if (!ts.isJsxElement(btnEl)) return [];
  const findings = [];

  const walkExpr = (expr) => {
    if (!expr) return;
    if (ts.isParenthesizedExpression(expr)) {
      walkExpr(expr.expression);
      return;
    }
    if (
      ts.isStringLiteral(expr) ||
      ts.isNoSubstitutionTemplateLiteral(expr) ||
      ts.isTemplateExpression(expr)
    ) {
      findings.push(expr.getText());
      return;
    }
    if (ts.isJsxElement(expr) || ts.isJsxFragment(expr)) {
      walkJsx(expr);
      return;
    }
    if (ts.isJsxSelfClosingElement(expr)) {
      return;
    }
    if (ts.isConditionalExpression(expr)) {
      walkExpr(expr.whenTrue);
      walkExpr(expr.whenFalse);
      return;
    }
    if (ts.isBinaryExpression(expr)) {
      const op = expr.operatorToken.kind;
      if (
        op === ts.SyntaxKind.AmpersandAmpersandToken ||
        op === ts.SyntaxKind.BarBarToken ||
        op === ts.SyntaxKind.QuestionQuestionToken
      ) {
        walkExpr(expr.right);
      }
      return;
    }
    if (ts.isIdentifier(expr) || ts.isPropertyAccessExpression(expr) || ts.isCallExpression(expr)) {
      findings.push(expr.getText());
    }
  };

  const walkJsx = (node) => {
    if (ts.isJsxText(node)) {
      const trimmed = node.getText().trim();
      if (trimmed.length > 0) findings.push(trimmed);
      return;
    }
    if (ts.isJsxExpression(node)) {
      walkExpr(node.expression);
      return;
    }
    if (ts.isJsxElement(node)) {
      for (const child of node.children) {
        walkJsx(child);
      }
      return;
    }
    if (ts.isJsxFragment(node)) {
      for (const child of node.children) {
        walkJsx(child);
      }
    }
  };

  for (const child of btnEl.children) {
    walkJsx(child);
  }
  return findings;
}

function createFakeTimers() {
  let nextId = 1;
  const scheduled = new Map();
  return {
    timers: {
      setTimeout(fn, ms) {
        const id = nextId++;
        scheduled.set(id, { fn, ms, cleared: false });
        return id;
      },
      clearTimeout(id) {
        const entry = scheduled.get(id);
        if (entry) entry.cleared = true;
        scheduled.delete(id);
      },
    },
    activeCount: () => scheduled.size,
    entries: () => Array.from(scheduled.entries()),
    flushAll() {
      for (const [id, entry] of Array.from(scheduled.entries())) {
        scheduled.delete(id);
        entry.fn();
      }
    },
  };
}

function createDeferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/**
 * Strip CSS comments and collect top-level & nested rule blocks (selector -> declarations map).
 */
function parseCssRules(rawCss) {
  const css = rawCss.replace(/\/\*[\s\S]*?\*\//g, '');
  const rules = [];

  const scan = (input, media = null) => {
    let i = 0;
    while (i < input.length) {
      while (i < input.length && /\s/.test(input[i])) i += 1;
      if (i >= input.length) break;
      const braceIdx = input.indexOf('{', i);
      if (braceIdx < 0) break;
      const header = input.slice(i, braceIdx).trim();
      let depth = 1;
      let j = braceIdx + 1;
      while (j < input.length && depth > 0) {
        if (input[j] === '{') depth += 1;
        else if (input[j] === '}') depth -= 1;
        j += 1;
      }
      const body = input.slice(braceIdx + 1, j - 1);
      if (header.startsWith('@layer')) {
        scan(body, media);
      } else if (header.startsWith('@media')) {
        scan(body, header);
      } else if (!header.startsWith('@')) {
        const selectors = header
          .split(',')
          .map((s) => s.trim().replace(/\s+/g, ' '))
          .filter(Boolean);
        const decls = new Map();
        for (const chunk of body.split(';')) {
          const colon = chunk.indexOf(':');
          if (colon < 0) continue;
          const prop = chunk.slice(0, colon).trim().toLowerCase();
          const val = chunk.slice(colon + 1).trim().replace(/\s+/g, ' ');
          if (prop) decls.set(prop, val);
        }
        rules.push({ media, selectors, decls });
      }
      i = j;
    }
  };

  scan(css);
  return { strippedCss: css, rules };
}

/* ============================================================================
   1. Runtime Behavioral Unit Tests (`src/lib/turnActionBar.ts`)
   ============================================================================ */

test('getTurnCopyLabel and getRestoreCheckpointMeta resolve exact tooltips and aria-labels', () => {
  assert.equal(getTurnCopyLabel('assistant', false), '复制 Markdown');
  assert.equal(getTurnCopyLabel('assistant', true), '已复制');
  assert.equal(getTurnCopyLabel('user', false), '复制');
  assert.equal(getTurnCopyLabel('user', true), '已复制');

  assert.deepEqual(getRestoreCheckpointMeta('abcdef1234567890', '重构前', false), {
    title: '回退代码到此轮前（检查点：重构前）',
    ariaLabel: '回退代码到此轮前',
  });
  assert.deepEqual(getRestoreCheckpointMeta('abcdef1234567890', null, false), {
    title: '回退代码到此轮前（检查点 abcdef12）',
    ariaLabel: '回退代码到此轮前',
  });
  assert.deepEqual(getRestoreCheckpointMeta('abcdef1234567890', '重构前', true), {
    title: '再次点击确认回退',
    ariaLabel: '再次点击确认回退',
  });
});

test('hasTurnActionFeedback and nextRestoreConfirmStep guard disabled and missing-checkpoint states', () => {
  assert.equal(
    hasTurnActionFeedback({
      copied: true,
      pendingRestoreConfirm: false,
      canRestore: false,
      disabled: true,
    }),
    true,
  );
  assert.equal(
    hasTurnActionFeedback({
      copied: false,
      pendingRestoreConfirm: true,
      canRestore: true,
      disabled: false,
    }),
    true,
  );
  assert.equal(
    hasTurnActionFeedback({
      copied: false,
      pendingRestoreConfirm: true,
      canRestore: false,
      disabled: false,
    }),
    false,
    'unmounted restore button must not pin toolbar visible via stale pendingRestoreConfirm',
  );
  assert.equal(
    hasTurnActionFeedback({
      copied: false,
      pendingRestoreConfirm: true,
      canRestore: true,
      disabled: true,
    }),
    false,
    'disabled toolbar must not keep restore confirm feedback pinned',
  );

  assert.equal(nextRestoreConfirmStep({ confirmRestore: false, pendingRestoreConfirm: false }), 'execute');
  assert.equal(nextRestoreConfirmStep({ confirmRestore: true, pendingRestoreConfirm: false }), 'arm');
  assert.equal(nextRestoreConfirmStep({ confirmRestore: true, pendingRestoreConfirm: true }), 'execute');
});

test('copyTurnText falls back cleanly from rejected primary writer to native fallback and reports failure honestly', async () => {
  const calls = [];
  const primaryOk = await copyTurnText('hello', {
    writePrimary: async (t) => {
      calls.push(`primary:${t}`);
    },
    writeFallback: async (t) => {
      calls.push(`fallback:${t}`);
    },
  });
  assert.equal(primaryOk, true);
  assert.deepEqual(calls, ['primary:hello']);

  const fallbackCalls = [];
  const fallbackOk = await copyTurnText('markdown', {
    writePrimary: async () => {
      throw new Error('NotAllowedError');
    },
    writeFallback: async (t) => {
      fallbackCalls.push(t);
    },
  });
  assert.equal(fallbackOk, true);
  assert.deepEqual(fallbackCalls, ['markdown']);

  const bothFailed = await copyTurnText('markdown', {
    writePrimary: async () => {
      throw new Error('NotAllowedError');
    },
    writeFallback: async () => {
      throw new Error('native clipboard error');
    },
  });
  assert.equal(bothFailed, false);

  const unavailable = await copyTurnText('markdown', {});
  assert.equal(unavailable, false);

  // Empty / whitespace-only turns must never write blank text to clipboard
  assert.equal(canCopyTurnText(''), false);
  assert.equal(canCopyTurnText('   \n\t  '), false);
  assert.equal(canCopyTurnText('正文'), true);
  let emptyWriteCalled = false;
  const emptyResult = await copyTurnText('   \n  ', {
    writePrimary: async () => {
      emptyWriteCalled = true;
    },
    writeFallback: async () => {
      emptyWriteCalled = true;
    },
  });
  assert.equal(emptyResult, false);
  assert.equal(emptyWriteCalled, false);
});

test('createTurnCopyController avoids false checkmark on failure, resets after 1600ms on success, and drops stale async writes', async () => {
  // 1) Rejection -> zero false feedback, zero onSuccess, zero timer
  {
    const fake = createFakeTimers();
    const ctrl = createTurnCopyController(fake.timers);
    const states = [];
    const successes = [];
    const ok = await ctrl.copy({
      text: 'reply-1',
      writers: {
        writePrimary: async () => {
          throw new Error('clipboard denied');
        },
      },
      onCopiedChange: (v) => states.push(v),
      onSuccess: (t) => successes.push(t),
    });
    assert.equal(ok, false);
    assert.deepEqual(states, []);
    assert.deepEqual(successes, []);
    assert.equal(fake.activeCount(), 0);
  }

  // 2) Success -> sets copied true, calls onSuccess, resets after TURN_COPY_FEEDBACK_MS
  {
    const fake = createFakeTimers();
    const ctrl = createTurnCopyController(fake.timers);
    const states = [];
    const successes = [];
    const ok = await ctrl.copy({
      text: 'reply-2',
      writers: { writePrimary: async () => {} },
      onCopiedChange: (v) => states.push(v),
      onSuccess: (t) => successes.push(t),
    });
    assert.equal(ok, true);
    assert.deepEqual(states, [true]);
    assert.deepEqual(successes, ['reply-2']);
    assert.equal(fake.activeCount(), 1);
    assert.equal(fake.entries()[0][1].ms, TURN_COPY_FEEDBACK_MS);

    fake.flushAll();
    assert.deepEqual(states, [true, false]);
    assert.equal(fake.activeCount(), 0);
  }

  // 3) Invalidation during in-flight write (turnId switch / unmount) drops late resolution
  {
    const fake = createFakeTimers();
    const ctrl = createTurnCopyController(fake.timers);
    const deferred = createDeferred();
    const states = [];
    const successes = [];

    const pending = ctrl.copy({
      text: 'stale-turn',
      writers: { writePrimary: () => deferred.promise },
      onCopiedChange: (v) => states.push(v),
      onSuccess: (t) => successes.push(t),
    });
    ctrl.invalidate();
    deferred.resolve();
    const ok = await pending;

    assert.equal(ok, false);
    assert.deepEqual(states, []);
    assert.deepEqual(successes, []);
    assert.equal(fake.activeCount(), 0);
  }

  // 4) Rapid double-click: fast #2 succeeds, slow #1 late resolution is ignored
  {
    const fake = createFakeTimers();
    const ctrl = createTurnCopyController(fake.timers);
    const d1 = createDeferred();
    const d2 = createDeferred();
    const states = [];
    const successes = [];

    const p1 = ctrl.copy({
      text: 'first',
      writers: { writePrimary: () => d1.promise },
      onCopiedChange: (v) => states.push(v),
      onSuccess: (t) => successes.push(t),
    });
    const p2 = ctrl.copy({
      text: 'second',
      writers: { writePrimary: () => d2.promise },
      onCopiedChange: (v) => states.push(v),
      onSuccess: (t) => successes.push(t),
    });

    d2.resolve();
    assert.equal(await p2, true);
    assert.deepEqual(successes, ['second']);
    assert.equal(fake.activeCount(), 1);

    d1.resolve();
    assert.equal(await p1, false);
    assert.deepEqual(successes, ['second']);
    assert.equal(fake.activeCount(), 1);
  }

  // 5) Copy #1 succeeds then Copy #2 fails: timer #1 still resets copied back to false
  {
    const fake = createFakeTimers();
    const ctrl = createTurnCopyController(fake.timers);
    const states = [];

    assert.equal(
      await ctrl.copy({
        text: 'ok',
        writers: { writePrimary: async () => {} },
        onCopiedChange: (v) => states.push(v),
      }),
      true,
    );
    assert.equal(
      await ctrl.copy({
        text: 'fail',
        writers: {
          writePrimary: async () => {
            throw new Error('denied');
          },
        },
        onCopiedChange: (v) => states.push(v),
      }),
      false,
    );
    assert.equal(fake.activeCount(), 1);
    fake.flushAll();
    assert.deepEqual(states, [true, false]);
  }
});

/* ============================================================================
   2. AST Structural & Regression Invariants (`TurnActionBar`, `StreamItemRow`, `App`)
   ============================================================================ */

test('TurnActionBar removes switch-engine retry entry, uses React.memo & ipc.writeClipboardText', () => {
  const { src, sf } = parseTsx('src/components/TurnActionBar.tsx');

  for (const forbidden of [
    '切换引擎重试',
    '切换引擎重新生成',
    'onRetryWithEngine',
    'engineMenuOpen',
    'sortedEngines',
    'showEngineSwitcher',
    'turn-engine-popover',
    'turn-act-anchor',
    'AnchoredPopover',
    'ArrowLeftRight',
    'ChevronDown',
    'EngineInfo',
    'menu-open',
  ]) {
    assert.equal(
      src.includes(forbidden),
      false,
      `TurnActionBar.tsx must not retain removed engine switcher symbol: ${forbidden}`,
    );
  }

  // TurnActionBarProps must not declare engine / engines / onRetryWithEngine
  const propsIface = sf.statements.find(
    (s) => ts.isInterfaceDeclaration(s) && s.name.text === 'TurnActionBarProps',
  );
  assert.ok(propsIface, 'TurnActionBarProps interface must exist');
  const propNames = propsIface.members
    .filter((m) => ts.isPropertySignature(m) && m.name)
    .map((m) => m.name.getText());
  for (const removedProp of ['engine', 'engines', 'onRetryWithEngine']) {
    assert.equal(
      propNames.includes(removedProp),
      false,
      `TurnActionBarProps must not expose removed prop: ${removedProp}`,
    );
  }

  // Exported TurnActionBar is memoized via React.memo and delegates clipboard to ipc.writeClipboardText
  const memoDecl = collectNodes(
    sf,
    (n) =>
      ts.isVariableDeclaration(n) &&
      ts.isIdentifier(n.name) &&
      n.name.text === 'TurnActionBar' &&
      n.initializer &&
      ts.isCallExpression(n.initializer) &&
      n.initializer.expression.getText() === 'React.memo',
  )[0];
  assert.ok(memoDecl, 'TurnActionBar must be wrapped in React.memo');
  assert.ok(
    src.includes('ipc.writeClipboardText'),
    'TurnActionBar must delegate clipboard writes through ipc.writeClipboardText (with Tauri fallback)',
  );
  assert.equal(
    src.includes('navigator.clipboard'),
    false,
    'TurnActionBar must not bypass ipc.writeClipboardText with fire-and-forget navigator.clipboard',
  );
});

test('TurnActionBar renders strictly 3 icon-only assistant buttons and consistent user buttons', () => {
  const { sf } = parseTsx('src/components/TurnActionBar.tsx');
  const fnExpr = collectNodes(
    sf,
    (n) => ts.isFunctionExpression(n) && n.name?.text === 'TurnActionBar',
  )[0];
  assert.ok(fnExpr, 'React.memo(function TurnActionBar ...) must exist');

  const buttons = collectNodes(
    fnExpr,
    (n) => ts.isJsxElement(n) && getJsxTagName(n) === 'button',
  );

  // Copy button (shared by assistant & user, hidden when turn has no copyable text)
  const copyBtn = buttons.find((b) => getJsxExprText(b, 'onClick') === 'handleCopy');
  assert.ok(copyBtn, 'Copy button must exist');
  const canCopyGuard = collectNodes(
    fnExpr,
    (n) =>
      ts.isBinaryExpression(n) &&
      n.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken &&
      n.left.getText() === 'canCopy' &&
      collectNodes(n.right, (child) => child === copyBtn).length > 0,
  );
  assert.equal(
    canCopyGuard.length,
    1,
    'Copy button must be conditionally gated behind canCopy so empty-text turns hide Copy Markdown',
  );
  assert.deepEqual(
    collectVisibleButtonText(copyBtn),
    [],
    'Copy button must have zero visible text nodes even inside motion wrappers',
  );
  assert.equal(getJsxExprText(copyBtn, 'title'), 'copyLabel');
  assert.equal(getJsxExprText(copyBtn, 'aria-label'), 'copyLabel');

  const copyBtnIcons = collectNodes(
    copyBtn,
    (n) =>
      ts.isJsxSelfClosingElement(n) &&
      (getJsxTagName(n) === 'Copy' || getJsxTagName(n) === 'Check'),
  );
  assert.deepEqual(
    copyBtnIcons.map((n) => getJsxTagName(n)).sort(),
    ['Check', 'Copy'],
  );
  for (const icon of copyBtnIcons) {
    assert.equal(getJsxExprText(icon, 'size'), '14');
  }

  // Assistant branch: strictly Retry + Fork (3 total with Copy Markdown)
  const assistantBranch = collectNodes(
    fnExpr,
    (n) =>
      ts.isJsxExpression(n.parent) &&
      ts.isBinaryExpression(n) &&
      n.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken &&
      n.left.getText().replace(/\s+/g, ' ') === "role === 'assistant'",
  )[0];
  assert.ok(assistantBranch, 'Assistant branch must exist');

  const assistantButtons = collectNodes(
    assistantBranch.right,
    (n) => ts.isJsxElement(n) && getJsxTagName(n) === 'button',
  );
  assert.equal(assistantButtons.length, 2, 'Assistant must have strictly Retry + Fork');

  const [retryBtn, forkBtn] = assistantButtons;
  assert.equal(getJsxStringAttr(retryBtn, 'title'), '重试');
  assert.equal(getJsxStringAttr(retryBtn, 'aria-label'), '重试');
  assert.deepEqual(collectVisibleButtonText(retryBtn), []);
  const retryIcons = collectNodes(
    retryBtn,
    (n) => ts.isJsxSelfClosingElement(n) && getJsxTagName(n) === 'RotateCcw',
  );
  assert.equal(retryIcons.length, 1);
  assert.equal(getJsxExprText(retryIcons[0], 'size'), '14');

  assert.equal(getJsxStringAttr(forkBtn, 'title'), '从此轮 Fork 分支');
  assert.equal(getJsxStringAttr(forkBtn, 'aria-label'), '从此轮 Fork 分支');
  assert.deepEqual(collectVisibleButtonText(forkBtn), []);
  const forkIcons = collectNodes(
    forkBtn,
    (n) => ts.isJsxSelfClosingElement(n) && getJsxTagName(n) === 'GitFork',
  );
  assert.equal(forkIcons.length, 1);
  assert.equal(getJsxExprText(forkIcons[0], 'size'), '14');

  // User branch: Edit (icon-only), RestoreCheckpoint (icon-only at rest, confirm text only when armed), Fork (icon-only)
  const userBranch = collectNodes(
    fnExpr,
    (n) =>
      ts.isJsxExpression(n.parent) &&
      ts.isBinaryExpression(n) &&
      n.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken &&
      n.left.getText().replace(/\s+/g, ' ') === "role === 'user'",
  )[0];
  assert.ok(userBranch, 'User branch must exist');

  const userButtons = collectNodes(
    userBranch.right,
    (n) => ts.isJsxElement(n) && getJsxTagName(n) === 'button',
  );
  assert.equal(userButtons.length, 3, 'User branch must have Edit, RestoreCheckpoint, Fork');

  const [userEditBtn, userRestoreBtn, userForkBtn] = userButtons;
  assert.deepEqual(collectVisibleButtonText(userEditBtn), []);
  assert.equal(getJsxStringAttr(userEditBtn, 'title'), '编辑并重发');
  assert.equal(getJsxStringAttr(userEditBtn, 'aria-label'), '编辑并重发');

  // RestoreCheckpoint button: History 14px icon, restoreMeta tooltips, text strictly gated behind pendingRestoreConfirm
  const restoreIcons = collectNodes(
    userRestoreBtn,
    (n) => ts.isJsxSelfClosingElement(n) && getJsxTagName(n) === 'History',
  );
  assert.equal(restoreIcons.length, 1);
  assert.equal(getJsxExprText(restoreIcons[0], 'size'), '14');
  assert.equal(getJsxExprText(userRestoreBtn, 'title'), 'restoreMeta.title');
  assert.equal(getJsxExprText(userRestoreBtn, 'aria-label'), 'restoreMeta.ariaLabel');
  assert.deepEqual(
    collectVisibleButtonText(userRestoreBtn),
    ['再次点击确认回退'],
    'Restore button must only contain the confirm-step label gated by pendingRestoreConfirm',
  );
  const restoreLabelExpr = collectNodes(
    userRestoreBtn,
    (n) =>
      ts.isBinaryExpression(n) &&
      n.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken &&
      n.left.getText() === 'pendingRestoreConfirm',
  );
  assert.equal(
    restoreLabelExpr.length,
    1,
    'Restore confirm text must be conditionally rendered only when pendingRestoreConfirm is true',
  );

  assert.deepEqual(collectVisibleButtonText(userForkBtn), []);
  assert.equal(getJsxStringAttr(userForkBtn, 'title'), '从此轮 Fork 分支');
  assert.equal(getJsxStringAttr(userForkBtn, 'aria-label'), '从此轮 Fork 分支');
});

test('StreamItemRow & App clean up engine-switch wiring via AST while keeping TurnErrorBanner fallback recovery', () => {
  const { sf: rowSf } = parseTsx('src/components/StreamItemRow.tsx');

  const actionsIface = rowSf.statements.find(
    (s) => ts.isInterfaceDeclaration(s) && s.name.text === 'StreamItemRowActions',
  );
  assert.ok(actionsIface);
  const actionMemberNames = actionsIface.members
    .filter((m) => ts.isPropertySignature(m) && m.name)
    .map((m) => m.name.getText());
  assert.equal(actionMemberNames.includes('onRetryWithEngine'), false);

  const rowPropsIface = rowSf.statements.find(
    (s) => ts.isInterfaceDeclaration(s) && s.name.text === 'StreamItemRowProps',
  );
  assert.ok(rowPropsIface);
  const rowPropNames = rowPropsIface.members
    .filter((m) => ts.isPropertySignature(m) && m.name)
    .map((m) => m.name.getText());
  assert.equal(rowPropNames.includes('engines'), false);

  const turnBarUsages = collectNodes(
    rowSf,
    (n) => ts.isJsxSelfClosingElement(n) && getJsxTagName(n) === 'TurnActionBar',
  );
  assert.equal(turnBarUsages.length, 2, 'StreamItemRow mounts TurnActionBar for user and assistant');
  for (const usage of turnBarUsages) {
    const attrs = getJsxAttrNames(usage);
    for (const forbiddenAttr of ['engine', 'engines', 'onRetryWithEngine']) {
      assert.equal(attrs.includes(forbiddenAttr), false);
    }
    for (const handlerAttr of ['onRetry', 'onFork', 'onEditResend', 'onRestoreCheckpoint']) {
      const attr = getJsxAttr(usage, handlerAttr);
      if (attr?.initializer && ts.isJsxExpression(attr.initializer) && attr.initializer.expression) {
        assert.equal(
          ts.isIdentifier(attr.initializer.expression),
          true,
          `TurnActionBar ${handlerAttr} must pass a stable useCallback identifier for React.memo`,
        );
      }
    }
  }

  // App.tsx AST checks
  const { sf: appSf } = parseTsx('src/App.tsx');
  const streamRowUsages = collectNodes(
    appSf,
    (n) => ts.isJsxSelfClosingElement(n) && getJsxTagName(n) === 'StreamItemRow',
  );
  assert.ok(streamRowUsages.length >= 1, 'App.tsx must render <StreamItemRow />');
  for (const rowEl of streamRowUsages) {
    assert.equal(
      getJsxAttrNames(rowEl).includes('engines'),
      false,
      '<StreamItemRow /> in App.tsx must not receive engines prop',
    );
  }

  const streamRowActionsRefNodes = collectNodes(
    appSf,
    (n) => ts.isVariableDeclaration(n) && ts.isIdentifier(n.name) && n.name.text === 'streamRowActionsRef',
  );
  assert.equal(streamRowActionsRefNodes.length, 1);
  const initProps = collectNodes(
    streamRowActionsRefNodes[0],
    (n) => ts.isPropertyAssignment(n) && n.name.getText() === 'onRetryWithEngine',
  );
  assert.equal(initProps.length, 0, 'streamRowActionsRef must not include onRetryWithEngine');

  const errorBannerUsages = collectNodes(
    appSf,
    (n) => ts.isJsxSelfClosingElement(n) && getJsxTagName(n) === 'TurnErrorBanner',
  );
  assert.ok(errorBannerUsages.length >= 1, 'App.tsx must keep <TurnErrorBanner />');
  assert.equal(
    getJsxAttrNames(errorBannerUsages[0]).includes('onRetryWithEngine'),
    true,
    'TurnErrorBanner fallback engine recovery must remain wired in App.tsx',
  );

  const errorBannerSrc = readRepoFile('src/components/TurnErrorBanner.tsx');
  assert.ok(errorBannerSrc.includes('换引擎续跑'));
});

/* ============================================================================
   3. Comment-Stripped CSS Rule-Block Invariants (`composer-chat-orca.css`)
   ============================================================================ */

test('composer-chat-orca.css defines square icon buttons, hover specificity, touch & reduced-motion support, and removes dead rules', () => {
  const { strippedCss, rules } = parseCssRules(readRepoFile('src/styles/composer-chat-orca.css'));

  const findRule = (selector, mediaFilter = null) =>
    rules.find(
      (r) =>
        r.selectors.includes(selector) &&
        (mediaFilter === null ? r.media === null : r.media === mediaFilter),
    );

  // Square hit target (26px or 28px), centered flex alignment, rounded corner
  const btnRule = findRule('.turn-act-btn');
  assert.ok(btnRule, '.turn-act-btn rule must exist');
  assert.match(btnRule.decls.get('width') ?? '', /^(26|28)px$/);
  assert.match(btnRule.decls.get('height') ?? '', /^(26|28)px$/);
  assert.equal(btnRule.decls.get('justify-content'), 'center');
  assert.equal(btnRule.decls.get('align-items'), 'center');
  assert.equal(btnRule.decls.get('border-radius'), 'var(--r-sm)');

  // Copied & restore-confirm hover specificity must beat `.turn-act-btn:hover:not(:disabled)`
  const copiedHoverRule = findRule('.turn-act-btn.copied:hover:not(:disabled)');
  assert.ok(copiedHoverRule, '.turn-act-btn.copied:hover:not(:disabled) must exist');
  assert.equal(copiedHoverRule.decls.get('color'), 'var(--ok-ink)');

  const restoreConfirmHoverRule = findRule('.turn-act-btn.restore-confirm:hover:not(:disabled)');
  assert.ok(
    restoreConfirmHoverRule,
    '.turn-act-btn.restore-confirm:hover:not(:disabled) must preserve warning styling on hover',
  );
  assert.equal(restoreConfirmHoverRule.decls.get('background'), 'var(--warn-bg)');
  assert.equal(restoreConfirmHoverRule.decls.get('color'), 'var(--warn-ink)');
  assert.equal(restoreConfirmHoverRule.decls.get('border-color'), 'var(--warn-border)');

  // Touch / no-hover discoverability
  const touchBarRule = findRule('.turn-action-bar', '@media (hover: none)');
  assert.ok(touchBarRule, '@media (hover: none) must keep .turn-action-bar accessible');
  assert.equal(touchBarRule.decls.get('pointer-events'), 'auto');

  // Reduced-motion transform suppression (both data attribute and OS media query)
  const attrReducedTransform = findRule('[data-reduced-motion="true"] .turn-act-btn:active:not(:disabled)');
  assert.ok(attrReducedTransform);
  assert.equal(attrReducedTransform.decls.get('transform'), 'none');

  const mediaReducedTransform = findRule(
    '.turn-act-btn:active:not(:disabled)',
    '@media (prefers-reduced-motion: reduce)',
  );
  assert.ok(mediaReducedTransform);
  assert.equal(mediaReducedTransform.decls.get('transform'), 'none');

  // Zero !important in any turn-action-bar / turn-act-* rules
  for (const r of rules) {
    if (r.selectors.some((s) => s.includes('.turn-action-bar') || s.includes('.turn-act-'))) {
      for (const [prop, val] of r.decls.entries()) {
        assert.equal(
          val.includes('!important'),
          false,
          `TurnActionBar CSS rule must not use !important (${prop}: ${val})`,
        );
      }
    }
  }

  // Dead popover & legacy classes removed
  for (const deadSelector of [
    '.turn-action-bar.menu-open',
    '.turn-act-btn.open',
    '.turn-act-btn.compact-icon',
    '.turn-act-anchor',
    '.turn-engine-popover',
    '.turn-engine-head',
    '.turn-engine-row',
    '.turn-engine-name',
    '.turn-engine-tag',
  ]) {
    assert.equal(
      strippedCss.includes(deadSelector),
      false,
      `Dead CSS selector should be removed: ${deadSelector}`,
    );
  }
});
