import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import ts from 'typescript';
import * as lucideIcons from 'lucide-react';
import {
  computeEntityMonogramFontSize,
  deriveEntityMonogram,
  ENTITY_MONOGRAM_TONES,
  hashEntitySeed,
  resolveEntityTone,
} from '../src/lib/entityMonogram.ts';

/**
 * Compile and load `src/components/EntityMonogram.tsx` in-memory via TypeScript so
 * tests render the real React component without leaving build artifacts on disk.
 */
function loadEntityMonogramComponent() {
  const source = fs.readFileSync('src/components/EntityMonogram.tsx', 'utf8');
  const transpiled = ts.transpileModule(source, {
    compilerOptions: {
      module: ts.ModuleKind.CommonJS,
      jsx: ts.JsxEmit.React,
      target: ts.ScriptTarget.ES2022,
      esModuleInterop: true,
    },
  }).outputText;

  const mod = { exports: {} };
  const entityMonogramLib = {
    computeEntityMonogramFontSize,
    deriveEntityMonogram,
    ENTITY_MONOGRAM_TONES,
    hashEntitySeed,
    resolveEntityTone,
  };
  const customRequire = (spec) => {
    if (spec === 'react') return React;
    if (spec === 'lucide-react') return lucideIcons;
    if (spec === '../lib/entityMonogram') return entityMonogramLib;
    throw new Error(`Unexpected import in EntityMonogram.tsx: ${spec}`);
  };
  const fn = new Function('require', 'module', 'exports', transpiled);
  fn(customRequire, mod, mod.exports);
  return mod.exports;
}

function hexToRgb(hex) {
  const n = parseInt(hex.slice(1), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

function mixRgb(fg, bg, alpha) {
  return [0, 1, 2].map((i) => fg[i] * alpha + bg[i] * (1 - alpha));
}

function relativeLuminance([r, g, b]) {
  const channel = (c) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  };
  return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
}

function contrastRatio(rgb1, rgb2) {
  const l1 = relativeLuminance(rgb1);
  const l2 = relativeLuminance(rgb2);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

test('deriveEntityMonogram produces deterministic 1-2 char abbreviations across handles, workers, and CJK names', () => {
  // Canonical Spec examples
  assert.equal(deriveEntityMonogram('@chief'), 'CH');
  assert.equal(deriveEntityMonogram('@dev-lead'), 'DL');
  assert.equal(deriveEntityMonogram('@prd'), 'PR');
  assert.equal(deriveEntityMonogram('@ops-hk'), 'OH');
  assert.equal(deriveEntityMonogram('worker-1'), 'W1');
  assert.equal(deriveEntityMonogram('总管'), '总');

  // Additional realistic handles, camelCase, numeric suffixes, delimiters & fallbacks
  assert.equal(deriveEntityMonogram('@rancher'), 'RA');
  assert.equal(deriveEntityMonogram('@ds'), 'DS');
  assert.equal(deriveEntityMonogram('coordinator'), 'CO');
  assert.equal(deriveEntityMonogram('code_reviewer'), 'CR');
  assert.equal(deriveEntityMonogram('devLead'), 'DL');
  assert.equal(deriveEntityMonogram('worker2'), 'W2');
  assert.equal(deriveEntityMonogram('研发调度官'), '研');
  assert.equal(deriveEntityMonogram('ds苦力'), 'DS');
  assert.equal(deriveEntityMonogram('  ', '@ops-hk'), 'OH');
  assert.equal(deriveEntityMonogram('', ''), 'BT');
  assert.equal(deriveEntityMonogram('x'), 'X');

  // Punctuation-only, symbol-only, leading symbol/pictograph & fallback recovery (P1-4)
  assert.equal(deriveEntityMonogram('@@@', 'bot-chief-1'), 'BC');
  assert.equal(deriveEntityMonogram('---', 'worker-1'), 'W1');
  assert.equal(deriveEntityMonogram('...'), 'BT');
  assert.equal(deriveEntityMonogram('!!!'), 'BT');
  assert.equal(deriveEntityMonogram('___'), 'BT');
  assert.equal(deriveEntityMonogram('\u2014 dev-lead'), 'DL');
  assert.equal(deriveEntityMonogram('\u{1F680} rocket'), 'RO');
  assert.equal(deriveEntityMonogram('\u{1F680}', '@prd'), 'PR');
  assert.equal(deriveEntityMonogram('\u{1F680}', '!!!'), 'BT');
});

test('hashEntitySeed & resolveEntityTone are deterministic and cover all 8 engineering tones', () => {
  assert.equal(ENTITY_MONOGRAM_TONES.length, 8);
  assert.equal(hashEntitySeed('bot-chief-1'), hashEntitySeed('BOT-CHIEF-1'));
  assert.equal(hashEntitySeed('   '), hashEntitySeed(''));
  assert.equal(resolveEntityTone('bot-chief-1'), resolveEntityTone('bot-chief-1'));

  const seen = new Set();
  for (let i = 0; i < 64; i += 1) {
    const tone = resolveEntityTone(`entity-seed-${i}`);
    assert.ok(ENTITY_MONOGRAM_TONES.includes(tone));
    seen.add(tone);
  }
  assert.equal(seen.size, 8, 'Hash distribution should cover all 8 engineering palettes');
});

test('EntityMonogram & EntityMonogramStack render real static markup with supervisor plate and stack overflow', () => {
  const { EntityMonogram, EntityMonogramStack } = loadEntityMonogramComponent();

  // Standard Bot monogram
  const standardHtml = renderToStaticMarkup(
    React.createElement(EntityMonogram, {
      seed: 'bot-dev-lead',
      label: '@dev-lead',
      size: 24,
      title: '研发调度官 (@dev-lead)',
    }),
  );
  assert.match(standardHtml, /class="em-badge"/);
  assert.match(standardHtml, /data-tone="(slate|cobalt|teal|emerald|amber|orange|rose|violet)"/);
  assert.match(standardHtml, /width:24px;height:24px/);
  assert.match(standardHtml, /<span class="em-glyph">DL<\/span>/);
  assert.equal(standardHtml.includes('is-supervisor'), false);

  // Supervisor Bot monogram with high-contrast inverted plate & optional static tag
  const supervisorHtml = renderToStaticMarkup(
    React.createElement(EntityMonogram, {
      seed: 'bot-chief',
      label: '@chief',
      size: 28,
      isSupervisor: true,
      showSupervisorTag: true,
    }),
  );
  assert.match(supervisorHtml, /class="em-group"/);
  assert.match(supervisorHtml, /class="em-badge is-supervisor"/);
  assert.match(supervisorHtml, /data-tone="supervisor"/);
  assert.match(supervisorHtml, /<span class="em-glyph">CH<\/span>/);
  assert.match(supervisorHtml, /<span class="em-supervisor-tag">主管<\/span>/);

  // Coordinator done status with static completion checkmark
  const coordDoneHtml = renderToStaticMarkup(
    React.createElement(EntityMonogram, {
      seed: 'coordinator',
      label: 'coordinator',
      size: 24,
      variant: 'coordinator',
      status: 'done',
      showDoneCheck: true,
    }),
  );
  assert.match(coordDoneHtml, /is-coordinator/);
  assert.match(coordDoneHtml, /status-done/);
  assert.match(coordDoneHtml, /class="em-done-badge"/);
  assert.match(coordDoneHtml, /lucide-check/);

  // Overlapping stack with radial-gradient cutout class and overflow count
  const stackHtml = renderToStaticMarkup(
    React.createElement(EntityMonogramStack, {
      size: 16,
      maxVisible: 3,
      items: [
        { id: 'w1', seed: 'worker-1', label: 'worker-1' },
        { id: 'w2', seed: 'worker-2', label: 'worker-2' },
        { id: 'w3', seed: 'worker-3', label: 'worker-3' },
        { id: 'w4', seed: 'worker-4', label: 'worker-4' },
        { id: 'w5', seed: 'worker-5', label: 'worker-5' },
      ],
    }),
  );
  assert.match(stackHtml, /class="em-stack"/);
  assert.match(stackHtml, /--em-stack-size:16px/);
  assert.equal((stackHtml.match(/class="em-stack-item(?:\s+has-cutout)?"/g) || []).length, 3);
  assert.equal(
    (stackHtml.match(/class="em-stack-item has-cutout"/g) || []).length,
    2,
    'Only the first N-1 visible badges may carry has-cutout even when overflow > 0',
  );
  assert.match(
    stackHtml,
    /<span class="em-stack-item"><span class="em-badge"[^>]*><span class="em-glyph">W3<\/span><\/span><\/span><span class="em-stack-overflow">\+2<\/span>/,
    'Last visible badge before +N overflow must remain unclipped',
  );
});

test('entity-monogram.css maintains WCAG AA >= 4.5:1 across all 8 palettes in light & dark themes and uses radial cutout', () => {
  const css = fs.readFileSync('src/styles/entity-monogram.css', 'utf8');
  assert.ok(css.includes('border-radius: 25%;'), 'Badge must use rounded-[25%]');
  assert.ok(css.includes('13%, var(--surface-panel)'), 'Badge must use 13% low-saturation tinted fill');
  assert.ok(css.includes('22%, transparent'), 'Badge must use 22% hairline inner border');
  assert.ok(css.includes('.em-stack-item .em-badge'), 'Stacked items must use concentric circular geometry');
  assert.ok(css.includes('.em-stack-item.has-cutout'), 'Cutout must target explicit .has-cutout class');
  assert.ok(css.includes('radial-gradient('), 'EntityMonogramStack must use radial-gradient cutout');
  assert.ok(css.includes('.em-done-badge svg.lucide'), 'Done badge must explicitly restore stroke-width: 2.8');
  assert.equal(css.includes('@keyframes'), false, 'EntityMonogram CSS must contain zero animations');
  assert.equal(css.includes('animation:'), false, 'EntityMonogram CSS must contain zero animations');

  const [lightBlock, darkBlock] = css.split('[data-theme="linear"]');
  assert.ok(lightBlock && darkBlock, 'Must define both light (geist) and dark themes');

  const extractVars = (block) => {
    const vars = {};
    for (const m of block.matchAll(/--em-([a-z]+)-(tint|ink):\s*(#[0-9A-Fa-f]{6})/g)) {
      vars[`${m[1]}:${m[2]}`] = m[3];
    }
    return vars;
  };
  const lightVars = extractVars(lightBlock);
  const darkVars = extractVars(darkBlock);

  const lightSurfaces = ['#FFFFFF', '#F5F6F8', '#F3F4F6'];
  const darkSurfaces = ['#141519', '#0E0F12', '#171615'];

  for (const tone of ENTITY_MONOGRAM_TONES) {
    const lTint = lightVars[`${tone}:tint`];
    const lInk = lightVars[`${tone}:ink`];
    const dTint = darkVars[`${tone}:tint`];
    const dInk = darkVars[`${tone}:ink`];
    assert.ok(lTint && lInk && dTint && dInk, `Missing light/dark tokens for tone ${tone}`);

    for (const bg of lightSurfaces) {
      const ratio = contrastRatio(hexToRgb(lInk), mixRgb(hexToRgb(lTint), hexToRgb(bg), 0.13));
      assert.ok(
        ratio >= 4.5,
        `Light tone ${tone} on ${bg} contrast ${ratio.toFixed(2)} must be >= 4.5`,
      );
    }
    for (const bg of darkSurfaces) {
      const ratio = contrastRatio(hexToRgb(dInk), mixRgb(hexToRgb(dTint), hexToRgb(bg), 0.13));
      assert.ok(
        ratio >= 4.5,
        `Dark tone ${tone} on ${bg} contrast ${ratio.toFixed(2)} must be >= 4.5`,
      );
    }
  }
});

test('Wave 1 invariants: zero kubai-icons, zero dino avatar artifacts, zero idle infinite pulse animations, single keel-spin', () => {
  const pkg = JSON.parse(fs.readFileSync('package.json', 'utf8'));
  assert.equal(pkg.dependencies['kubai-icons-react'], undefined);
  assert.ok(pkg.dependencies['lucide-react'], 'lucide-react must be installed');

  assert.equal(fs.existsSync('src/components/KeelDinoAvatar.tsx'), false);
  assert.equal(fs.existsSync('src/styles/dino-avatar.css'), false);

  const baseCss = fs.readFileSync('src/styles/base.css', 'utf8');
  assert.match(baseCss, /:where\(svg\.lucide\)\s*\{[^}]*stroke-width:\s*1\.75;/);

  const indexCss = fs.readFileSync('src/styles/index.css', 'utf8');
  assert.ok(indexCss.includes('./entity-monogram.css'));

  // Walk src/ to enforce zero residual symbols
  const walk = (dir, out = []) => {
    for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
      const p = path.join(dir, ent.name);
      if (ent.isDirectory()) walk(p, out);
      else out.push(p);
    }
    return out;
  };
  const srcFiles = walk('src');
  const forbiddenPatterns = [
    /kubai-icons/,
    /\btrigger=/,
    /KeelDinoAvatar/,
    /describeDinoTraits/,
    /dino-avatar/,
    /\bkda-/,
    /ThinkingSpark/,
    /sb-bot-halo|bots-plate-halo|sb-bot-live-pulse|sb-decision-pulse|bt-live-pulse|bt-decision-pulse|bt-badge-breathe|aqc-live-pulse|keel-subtle-breathe/,
  ];

  for (const file of srcFiles) {
    if (!/\.(ts|tsx|css)$/.test(file)) continue;
    const text = fs.readFileSync(file, 'utf8');
    for (const re of forbiddenPatterns) {
      assert.equal(
        re.test(text),
        false,
        `Forbidden Wave 1 residual ${re} found in ${file}`,
      );
    }
  }

  // Verify only a single spin @keyframes exists across all CSS files (`keel-spin` in motion.css)
  const spinKeyframes = [];
  for (const file of srcFiles) {
    if (!file.endsWith('.css')) continue;
    const text = fs.readFileSync(file, 'utf8');
    for (const m of text.matchAll(/@keyframes\s+([a-zA-Z0-9_-]*(?:spin|rotate)[a-zA-Z0-9_-]*)/g)) {
      spinKeyframes.push(`${file}:${m[1]}`);
    }
  }
  assert.deepEqual(spinKeyframes, ['src/styles/motion.css:keel-spin']);
});
