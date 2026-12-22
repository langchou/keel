import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import {
  ARTIFACT_DESKTOP_BASE_WIDTH,
  ARTIFACT_MAX_INTRINSIC_WIDTH,
  ARTIFACT_MIN_SCALE,
  ARTIFACT_MOBILE_BASE_WIDTH,
  ARTIFACT_SVG_PREVIEW_CSP,
  MAX_ARTIFACT_PREVIEW_BYTES,
  buildBrowserPreviewShellDoc,
  buildSandboxedHtmlDoc,
  buildSandboxedSvgDoc,
  computeArtifactViewportScale,
  detectSvgIntrinsicWidth,
  escapeHtmlText,
  extractSvgMarkup,
  injectArtifactStageBridge,
  isFullHtmlDocument,
  isSvgArtifactSource,
  parseArtifactStageBridgeMessage,
} from '../src/lib/artifactPreview.ts';

const ROOT = path.resolve(import.meta.dirname, '..');

test('escapeHtmlText escapes all HTML metacharacters in a single pass', () => {
  const raw = `</title><script>alert("x" & 'y')</script>`;
  assert.equal(
    escapeHtmlText(raw),
    '&lt;/title&gt;&lt;script&gt;alert(&quot;x&quot; &amp; &#39;y&#39;)&lt;/script&gt;',
  );
  assert.equal(escapeHtmlText('中文标题 · Keel 100%'), '中文标题 · Keel 100%');
});

test('extractSvgMarkup accepts valid SVGs with prolog, DTD, metadata, and nested svg', () => {
  const svgWithProlog = [
    '\uFEFF<?xml version="1.0" encoding="UTF-8"?>',
    '<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd" [<!ENTITY brand "Keel\'s > Lab">]>',
    '<svg viewBox="0 0 120 80"><metadata><rdf>ok</rdf></metadata><text>Alice\'s Lab</text><svg x="0" y="0"/><circle cx="60" cy="40" r="24"/></svg>',
    '<!-- trailing comment -->',
  ].join('\n');

  const extracted = extractSvgMarkup(svgWithProlog);
  assert.ok(extracted);
  assert.ok(extracted.startsWith('<svg viewBox="0 0 120 80">'));
  assert.ok(extracted.endsWith('</svg>'));
  assert.ok(!extracted.includes('<?xml'));
  assert.ok(!extracted.includes('<!DOCTYPE'));
  assert.ok(extracted.includes('<metadata>'));
  assert.equal(isSvgArtifactSource('<svg viewBox="0 0 10 10"/>'), true);
});

test('extractSvgMarkup rejects malformed tags and embedded/trailing meta-refresh escapes', () => {
  const hostileInputs = [
    '',
    '   ',
    '<script>alert(1)</script>',
    '<svg/onload=alert(1)></svg>',
    '<svg><circle r="5"/>',
    '<svg></svg><meta http-equiv="refresh" content="0;url=https://evil.example">',
    '<svg><meta http-equiv="refresh" content="0;url=https://evil.example"></svg>',
    '<svg><META/http-equiv="refresh" content="0;url=https://evil.example"></svg>',
    '<svg><foreignObject><![CDATA[ ><meta http-equiv="refresh" content="0;url=https://evil.example"> ]]></foreignObject></svg>',
    '<svg><?x ><meta http-equiv="refresh" content="0;url=https://evil.example"> ?></svg>',
    '<svg></svg><script>alert(1)</script>',
  ];

  for (const payload of hostileInputs) {
    assert.equal(
      extractSvgMarkup(payload),
      null,
      `expected hostile SVG payload to be rejected: ${payload}`,
    );
    assert.equal(isSvgArtifactSource(payload), false);
  }
});

test('isFullHtmlDocument recognizes full HTML docs including leading comments and BOM', () => {
  assert.equal(isFullHtmlDocument('<!DOCTYPE html><html><body>ok</body></html>'), true);
  assert.equal(
    isFullHtmlDocument('\uFEFF<!-- generated -->\n<!doctype html>\n<html><body>ok</body></html>'),
    true,
  );
  assert.equal(isFullHtmlDocument('<!-- c --><html lang="en"><body>ok</body></html>'), true);
  assert.equal(isFullHtmlDocument('<div class="card">fragment</div>'), false);
  assert.equal(isFullHtmlDocument('<svg viewBox="0 0 10 10"></svg>'), false);
});

test('buildSandboxedHtmlDoc and buildSandboxedSvgDoc enforce theme, title escaping, and CSP', () => {
  const fullHtml = '<!DOCTYPE html><html><body><h1>Full</h1></body></html>';
  const builtFullHtml = buildSandboxedHtmlDoc(fullHtml, true, 'Demo');
  assert.equal(builtFullHtml, fullHtml);
  assert.ok(!builtFullHtml.includes('data-keel-artifact-bridge'));

  const fragDoc = buildSandboxedHtmlDoc(
    '<section>Card</section>',
    false,
    '</title><script>alert(1)</script>',
  );
  assert.ok(fragDoc.includes('&lt;/title&gt;&lt;script&gt;alert(1)&lt;/script&gt;'));
  assert.ok(!fragDoc.includes('</title><script>alert(1)</script>'));
  assert.ok(fragDoc.includes('background:#14141A'));
  assert.ok(!fragDoc.includes('data-keel-artifact-bridge'));

  const svgDoc = buildSandboxedSvgDoc('<svg viewBox="0 0 10 10"></svg>', true, 'Arch');
  assert.ok(svgDoc);
  assert.ok(svgDoc.includes(`content="${ARTIFACT_SVG_PREVIEW_CSP}"`));
  assert.ok(svgDoc.includes('<main class="keel-svg-stage"><svg viewBox="0 0 10 10"></svg></main>'));
  assert.equal(buildSandboxedSvgDoc('<svg><meta http-equiv="refresh"></svg>', true, 'Bad'), null);
});

test('buildBrowserPreviewShellDoc isolates HTML & SVG in sandboxed srcdoc shells and enforces limits', () => {
  const htmlShell = buildBrowserPreviewShellDoc({
    title: 'Preview "Demo" <1>',
    format: 'html',
    source: '<!doctype html><html><body><h1>Hi</h1></body></html>',
    isLightTheme: true,
  });
  assert.ok(htmlShell.includes('sandbox="allow-scripts"'));
  assert.ok(!htmlShell.includes('allow-same-origin'));
  assert.ok(!htmlShell.includes('data-keel-artifact-bridge'));
  assert.ok(htmlShell.includes('referrerpolicy="no-referrer"'));
  assert.ok(htmlShell.includes('Preview &quot;Demo&quot; &lt;1&gt;'));

  const svgShell = buildBrowserPreviewShellDoc({
    title: 'Diagram',
    format: 'svg',
    source: '<svg viewBox="0 0 20 20"><rect width="20" height="20"/></svg>',
    isLightTheme: false,
  });
  assert.ok(svgShell.includes('sandbox=""'));
  assert.ok(svgShell.includes('default-src &#39;none&#39;'));

  assert.throws(
    () =>
      buildBrowserPreviewShellDoc({
        title: 'Empty',
        format: 'html',
        source: '   \n\t  ',
        isLightTheme: true,
      }),
    /内容为空/,
  );

  assert.throws(
    () =>
      buildBrowserPreviewShellDoc({
        title: 'BadSvg',
        format: 'svg',
        source: '<svg><meta http-equiv="refresh" content="0;url=https://evil.example"></svg>',
        isLightTheme: true,
      }),
    /有效的 SVG/,
  );

  assert.throws(
    () =>
      buildBrowserPreviewShellDoc({
        title: 'Oversized',
        format: 'html',
        source: 'x'.repeat(MAX_ARTIFACT_PREVIEW_BYTES + 1),
        isLightTheme: true,
      }),
    /上限/,
  );
});

test('desktop full-width layout CSS and RightStage/ArtifactPreview/IPC wiring invariants hold', () => {
  const css = fs.readFileSync(path.join(ROOT, 'src/styles/components.css'), 'utf8');
  const rightStage = fs.readFileSync(path.join(ROOT, 'src/components/RightStage.tsx'), 'utf8');
  const artifactPreview = fs.readFileSync(
    path.join(ROOT, 'src/components/ArtifactPreview.tsx'),
    'utf8',
  );
  const ipc = fs.readFileSync(path.join(ROOT, 'src/lib/ipc.ts'), 'utf8');

  assert.match(css, /\.stage-body\.artifact-live-mode\s*\{[^}]*padding:\s*0;/s);
  assert.match(css, /\.artifact-stage\.is-desktop\s*\{[^}]*padding:\s*0;[^}]*border-radius:\s*0;/s);
  assert.match(css, /\.ui-mockup-frame\.live\.desktop\s*\{[^}]*max-width:\s*none;/s);
  assert.match(css, /\.ui-mockup-frame\.live\.mobile\s*\{[^}]*max-width:\s*390px;/s);

  assert.match(rightStage, /isArtifactTabActive/);
  assert.match(rightStage, /<ArtifactStageWorkbench/);
  assert.match(artifactPreview, /referrerPolicy="no-referrer"/);
  assert.match(artifactPreview, /aria-label="在浏览器打开"/);
  assert.match(ipc, /'open_artifact_in_browser'/);
});

test('computeArtifactViewportScale computes exact reverse-height desktop auto-fit geometry', () => {
  const halfStandard = computeArtifactViewportScale({
    containerWidth: 640,
    containerHeight: 720,
    scaleMode: 'fit',
    device: 'desktop',
    intrinsicWidth: ARTIFACT_DESKTOP_BASE_WIDTH,
  });
  assert.equal(halfStandard.scale, 0.5);
  assert.equal(halfStandard.scalePercent, 50);
  assert.equal(halfStandard.isScaled, true);
  assert.equal(halfStandard.logicalWidthPx, 1280);
  assert.equal(halfStandard.logicalHeightPx, 1440);
  assert.equal(halfStandard.needsHorizontalScrollFallback, false);
  assert.equal(halfStandard.logicalWidthPx * halfStandard.scale, 640);
  assert.equal(halfStandard.logicalHeightPx * halfStandard.scale, 720);

  const halfWide = computeArtifactViewportScale({
    containerWidth: 640,
    containerHeight: 720,
    scaleMode: 'fit',
    device: 'desktop',
    intrinsicWidth: 1480,
  });
  const expectedWideScale = 640 / 1480;
  assert.ok(Math.abs(halfWide.scale - expectedWideScale) < 1e-12);
  assert.equal(halfWide.scalePercent, 43);
  assert.equal(halfWide.isScaled, true);
  assert.equal(halfWide.logicalWidthPx, 1480);
  assert.equal(halfWide.logicalHeightPx, Math.ceil(720 / expectedWideScale));
  assert.ok(halfWide.logicalHeightPx * halfWide.scale >= 720);
  assert.ok(halfWide.logicalHeightPx * halfWide.scale < 721);
});

test('computeArtifactViewportScale never upscales past 100% and snaps >= 0.995 to 1', () => {
  const fullscreen = computeArtifactViewportScale({
    containerWidth: 1440,
    containerHeight: 860,
    scaleMode: 'fit',
    device: 'desktop',
    intrinsicWidth: 1280,
  });
  assert.deepEqual(fullscreen, {
    scale: 1,
    scalePercent: 100,
    isScaled: false,
    logicalWidthPx: null,
    logicalHeightPx: null,
    needsHorizontalScrollFallback: false,
  });

  // 1274 / 1280 = 0.9953125 >= 0.995 -> snaps to 1 for crisp WebKit text rendering
  const nearOne = computeArtifactViewportScale({
    containerWidth: 1274,
    containerHeight: 800,
    scaleMode: 'fit',
    device: 'desktop',
    intrinsicWidth: 1280,
  });
  assert.equal(nearOne.scale, 1);
  assert.equal(nearOne.isScaled, false);

  // 1273 / 1280 = 0.99453125 < 0.995 -> remains scaled
  const belowSnap = computeArtifactViewportScale({
    containerWidth: 1273,
    containerHeight: 800,
    scaleMode: 'fit',
    device: 'desktop',
    intrinsicWidth: 1280,
  });
  assert.equal(belowSnap.isScaled, true);
  assert.equal(belowSnap.logicalWidthPx, 1280);
});

test('computeArtifactViewportScale handles actual mode, viewBox SVG null, min-scale clamp, invalid sizes, and mobile', () => {
  const actual = computeArtifactViewportScale({
    containerWidth: 640,
    containerHeight: 720,
    scaleMode: 'actual',
    device: 'desktop',
    intrinsicWidth: 1600,
  });
  assert.equal(actual.scale, 1);
  assert.equal(actual.isScaled, false);
  assert.equal(actual.logicalWidthPx, null);

  const vectorSvg = computeArtifactViewportScale({
    containerWidth: 520,
    containerHeight: 700,
    scaleMode: 'fit',
    device: 'desktop',
    intrinsicWidth: null,
  });
  assert.equal(vectorSvg.scale, 1);
  assert.equal(vectorSvg.isScaled, false);

  const ultraNarrow = computeArtifactViewportScale({
    containerWidth: 280,
    containerHeight: 720,
    scaleMode: 'fit',
    device: 'desktop',
    intrinsicWidth: 1280,
  });
  assert.equal(ultraNarrow.scale, ARTIFACT_MIN_SCALE);
  assert.equal(ultraNarrow.scalePercent, 25);
  assert.equal(ultraNarrow.isScaled, true);
  assert.equal(ultraNarrow.logicalWidthPx, 1280);
  assert.equal(ultraNarrow.logicalHeightPx, 2880);
  assert.equal(ultraNarrow.needsHorizontalScrollFallback, true);

  for (const invalid of [
    { containerWidth: 0, containerHeight: 720 },
    { containerWidth: -10, containerHeight: 720 },
    { containerWidth: Number.NaN, containerHeight: 720 },
    { containerWidth: 640, containerHeight: Number.POSITIVE_INFINITY },
  ]) {
    const res = computeArtifactViewportScale({
      ...invalid,
      scaleMode: 'fit',
      device: 'desktop',
      intrinsicWidth: 1280,
    });
    assert.equal(res.scale, 1);
    assert.equal(res.isScaled, false);
  }

  const mobileWide = computeArtifactViewportScale({
    containerWidth: 500,
    containerHeight: 800,
    scaleMode: 'fit',
    device: 'mobile',
    intrinsicWidth: 1280,
  });
  assert.equal(mobileWide.scale, 1);
  assert.equal(mobileWide.isScaled, false);
  assert.equal(mobileWide.logicalWidthPx, ARTIFACT_MOBILE_BASE_WIDTH);
  assert.equal(mobileWide.needsHorizontalScrollFallback, false);

  const mobileNarrowFit = computeArtifactViewportScale({
    containerWidth: 360,
    containerHeight: 720,
    scaleMode: 'fit',
    device: 'mobile',
    intrinsicWidth: 1280,
  });
  const expectedMobileScale = (360 - 32) / 390;
  assert.ok(Math.abs(mobileNarrowFit.scale - expectedMobileScale) < 1e-12);
  assert.equal(mobileNarrowFit.isScaled, true);
  assert.equal(mobileNarrowFit.logicalWidthPx, 390);
  assert.equal(mobileNarrowFit.logicalHeightPx, Math.ceil((720 - 32) / expectedMobileScale));

  const mobileNarrowActual = computeArtifactViewportScale({
    containerWidth: 360,
    containerHeight: 720,
    scaleMode: 'actual',
    device: 'mobile',
    intrinsicWidth: 1280,
  });
  assert.equal(mobileNarrowActual.scale, 1);
  assert.equal(mobileNarrowActual.isScaled, false);
  assert.equal(mobileNarrowActual.logicalWidthPx, 390);
  assert.equal(mobileNarrowActual.needsHorizontalScrollFallback, true);
});

test('detectSvgIntrinsicWidth distinguishes viewBox SVGs from fixed-pixel and responsive SVGs', () => {
  assert.equal(
    detectSvgIntrinsicWidth('<svg viewBox="0 0 1400 800" width="1400" height="800"></svg>'),
    null,
  );
  assert.equal(
    detectSvgIntrinsicWidth('<svg width="1400" height="800"><rect width="1400" height="800"/></svg>'),
    1400,
  );
  assert.equal(
    detectSvgIntrinsicWidth('<svg viewBox="   " width="1440px" height="900px"></svg>'),
    1440,
  );
  assert.equal(
    detectSvgIntrinsicWidth('<svg width="4096" height="800"></svg>'),
    ARTIFACT_MAX_INTRINSIC_WIDTH,
  );
  assert.equal(detectSvgIntrinsicWidth('<svg width="120" height="80"></svg>'), 320);
  assert.equal(
    detectSvgIntrinsicWidth('<svg width="100%" height="100%"></svg>'),
    ARTIFACT_DESKTOP_BASE_WIDTH,
  );
  assert.equal(
    detectSvgIntrinsicWidth('<svg width="80vw"></svg>'),
    ARTIFACT_DESKTOP_BASE_WIDTH,
  );
  assert.equal(detectSvgIntrinsicWidth('<svg></svg>'), ARTIFACT_DESKTOP_BASE_WIDTH);
  assert.equal(detectSvgIntrinsicWidth('<div width="1400">not svg</div>'), null);
});

test('injectArtifactStageBridge injects safely without truncating inline script/textarea/comment literals', () => {
  const nonce = 'keel_nonce_12345678';

  const normalDoc = '<!doctype html><html><body><h1>Hello</h1></body></html>';
  const injectedNormal = injectArtifactStageBridge(normalDoc, nonce);
  assert.ok(injectedNormal.includes('<script data-keel-artifact-bridge="1">'));
  assert.ok(injectedNormal.indexOf('data-keel-artifact-bridge="1"') < injectedNormal.lastIndexOf('</body>'));
  assert.ok(injectedNormal.includes(`"${nonce}"`));

  // Inline script containing "</body>" WITH a real closing </body> later
  const scriptWithBodyLiteralAndClose =
    '<!doctype html><html><body><script>const tag = "</body>";</script></body></html>';
  const injectedWithClose = injectArtifactStageBridge(scriptWithBodyLiteralAndClose, nonce);
  assert.ok(injectedWithClose.includes('const tag = "</body>";</script>'));
  assert.ok(
    injectedWithClose.indexOf('</script>') <
      injectedWithClose.indexOf('<script data-keel-artifact-bridge="1">'),
  );
  assert.ok(
    injectedWithClose.indexOf('<script data-keel-artifact-bridge="1">') <
      injectedWithClose.lastIndexOf('</body>'),
  );

  // Inline script containing "</body>" WITHOUT a real closing </body>
  const scriptOnlyBodyLiteral =
    '<!doctype html><html><body><script>const tag = "</body>";</script>';
  const injectedScriptOnly = injectArtifactStageBridge(scriptOnlyBodyLiteral, nonce);
  assert.ok(injectedScriptOnly.startsWith(scriptOnlyBodyLiteral));
  assert.ok(injectedScriptOnly.endsWith('</script>'));

  // Textarea / style / template / comment / attribute / title / noscript / iframe srcdoc containing </body>
  for (const trickyDoc of [
    '<div><textarea></body></textarea></div>',
    '<div><style>/* </body> */</style></div>',
    '<div><template></body></template></div>',
    '<div>hi</div><!-- </body> -->',
    '<div data-tpl="</body>">Hi</div>',
    '<iframe srcdoc="<html><body>Inner</body></html>"></iframe>',
    '<title></body></title><main>Content</main>',
    '<noscript></body></noscript><main>Content</main>',
  ]) {
    const out = injectArtifactStageBridge(trickyDoc, nonce);
    assert.ok(out.startsWith(trickyDoc), `expected append at end for: ${trickyDoc}`);
    assert.ok(out.includes('data-keel-artifact-bridge="1"'));
  }

  // Valid trailing comments + single </html> after real </body> still injects right before </body>
  const withTrailingComments =
    '<!doctype html><html><body><h1>Ok</h1></body><!-- after body -->\n</html><!-- eof -->';
  const injectedWithTrailing = injectArtifactStageBridge(withTrailingComments, nonce);
  assert.ok(
    injectedWithTrailing.indexOf('<script data-keel-artifact-bridge="1">') <
      injectedWithTrailing.indexOf('</body><!-- after body -->'),
  );

  // Bridge measure() must only report true horizontal overflow (scrollWidth > clientWidth + 1)
  // so fullscreen / wide panes (>1280px) never pollute probedWidthState on fluid HTML pages
  assert.ok(injectedNormal.includes('sw>cw+1'));
  assert.ok(injectedNormal.includes('metaWidth()'));

  // Reject malformed / injection-prone nonces
  for (const badNonce of ['', 'short', 'bad"nonce123', 'bad<script>1', 'has space 1234']) {
    assert.throws(() => injectArtifactStageBridge(normalDoc, badNonce), /nonce/i);
  }
});

test('parseArtifactStageBridgeMessage enforces nonce validation and clamps scrollWidth to [1280, 2560]', () => {
  const nonce = 'validNonce_987654321';

  assert.deepEqual(
    parseArtifactStageBridgeMessage(
      { type: 'keel:artifact-metrics', nonce, scrollWidth: 800 },
      nonce,
    ),
    { type: 'metrics', scrollWidth: 1280 },
  );
  assert.deepEqual(
    parseArtifactStageBridgeMessage(
      { type: 'keel:artifact-metrics', nonce, scrollWidth: 1480.2 },
      nonce,
    ),
    { type: 'metrics', scrollWidth: 1481 },
  );
  assert.deepEqual(
    parseArtifactStageBridgeMessage(
      { type: 'keel:artifact-metrics', nonce, scrollWidth: 99999 },
      nonce,
    ),
    { type: 'metrics', scrollWidth: 2560 },
  );
  assert.deepEqual(
    parseArtifactStageBridgeMessage({ type: 'keel:artifact-escape', nonce }, nonce),
    { type: 'escape' },
  );

  for (const hostile of [
    null,
    undefined,
    'keel:artifact-escape',
    { type: 'keel:artifact-escape', nonce: 'wrongNonce_123456' },
    { type: 'keel:artifact-metrics', nonce, scrollWidth: -500 },
    { type: 'keel:artifact-metrics', nonce, scrollWidth: 0 },
    { type: 'keel:artifact-metrics', nonce, scrollWidth: Number.NaN },
    { type: 'keel:artifact-metrics', nonce, scrollWidth: Number.POSITIVE_INFINITY },
    { type: 'keel:artifact-metrics', nonce, scrollWidth: '1600' },
    { type: 'keel:exec', nonce, cmd: 'rm -rf /' },
  ]) {
    assert.equal(parseArtifactStageBridgeMessage(hostile, nonce), null);
  }
});

test('sandbox security redline, monotonic latch, and in-place fullscreen DOM preservation invariants hold', () => {
  const artifactPreview = fs.readFileSync(
    path.join(ROOT, 'src/components/ArtifactPreview.tsx'),
    'utf8',
  );
  const rightStage = fs.readFileSync(path.join(ROOT, 'src/components/RightStage.tsx'), 'utf8');

  // Strict sandbox redline: never allow-same-origin anywhere in Artifact preview files
  assert.doesNotMatch(artifactPreview, /allow-same-origin/);
  assert.doesNotMatch(rightStage, /allow-same-origin/);
  assert.match(artifactPreview, /sandbox=\{activeArtifactIsSvg \? '' : 'allow-scripts'\}/);

  // Strict postMessage source verification, desktop-only metrics guard, and monotonic upward width latch
  assert.match(artifactPreview, /event\.source !== iframeWindow/);
  assert.match(artifactPreview, /if \(effectiveDeviceRef\.current !== 'desktop'\) return;/);
  assert.match(artifactPreview, /if \(next <= current \+ 2\) return prev;/);
  assert.match(artifactPreview, /window\.addEventListener\('blur', onBlur, true\)/);
  assert.match(artifactPreview, /if \(escapeIme\.isComposingNow\(\)\)/);

  // In-place fullscreen DOM preservation: zero createPortal, single <iframe node
  assert.doesNotMatch(artifactPreview, /createPortal/);
  const iframeCount = (artifactPreview.match(/<iframe\b/g) ?? []).length;
  assert.equal(iframeCount, 1, 'expected exactly one mounted <iframe /> for zero-unmount fullscreen');
  assert.match(artifactPreview, /className=\{`artifact-workbench \$\{isFullscreen \? 'is-fullscreen' : ''\}`\}/);
  assert.match(rightStage, /has-artifact-fullscreen/);
});

test('fullscreen stacking context, IME Escape priority, and single-row 38px toolbar invariants hold', () => {
  const css = fs.readFileSync(path.join(ROOT, 'src/styles/artifact-preview.css'), 'utf8');
  const artifactPreview = fs.readFileSync(
    path.join(ROOT, 'src/components/ArtifactPreview.tsx'),
    'utf8',
  );
  const rightStage = fs.readFileSync(path.join(ROOT, 'src/components/RightStage.tsx'), 'utf8');
  const annotator = fs.readFileSync(
    path.join(ROOT, 'src/components/PlanArtifactAnnotator.tsx'),
    'utf8',
  );

  // Explicit cascade layer order + Fullscreen stacking context & resize pointer protection
  assert.match(css, /^@layer tokens, themes, base, layout, components, motion;/);
  assert.match(css, /\.stage-panel\.has-artifact-fullscreen\s*\{[^}]*z-index:\s*85;/s);
  assert.match(
    css,
    /@layer motion\s*\{[^}]*\.stage-panel\.has-artifact-fullscreen \.stage-tab-fade\s*\{[^}]*animation:\s*none;/s,
  );
  assert.match(
    css,
    /\.artifact-workbench\.is-fullscreen\s*\{[^}]*position:\s*fixed;[^}]*top:\s*var\(--titlebar-h,\s*38px\);[^}]*z-index:\s*85;/s,
  );
  assert.match(css, /\.artifact-popover\s*\{[^}]*z-index:\s*calc\(var\(--z-modal\) - 5\);/s);
  assert.match(
    css,
    /\.artifact-canvas-host\s*\{[^}]*z-index:\s*1;[^}]*isolation:\s*isolate;/s,
  );
  assert.match(
    css,
    /\.artifact-workbench \.icon-btn\.artifact-toolbar-icon-btn\s*\{[^}]*width:\s*28px;[^}]*height:\s*28px;/s,
  );
  assert.match(
    css,
    /\.keel-workspace\[data-resizing="true"\] \.artifact-iframe\s*\{[^}]*pointer-events:\s*none;/s,
  );

  // Single-row 38px toolbar + no-wrap + compact controls + zero duplicate title
  assert.match(
    css,
    /\.artifact-workbench \.artifact-toolbar\s*\{[^}]*height:\s*38px;[^}]*flex-wrap:\s*nowrap;/s,
  );
  assert.match(artifactPreview, /artifact-scale-pill/);
  assert.match(artifactPreview, /aria-label="更多产物操作"/);
  assert.match(artifactPreview, /切换至移动视口 \(390px\)/);
  assert.match(artifactPreview, /isFullscreen \? '退出全屏' : '全屏预览'/);
  assert.match(artifactPreview, /useImeGuard/);
  assert.match(artifactPreview, /isImeComposingEvent/);
  assert.match(artifactPreview, /e\.defaultPrevented \|\| hasOpenGlobalModal\(\)/);
  assert.match(artifactPreview, /fullscreenBtnRef\.current\?\.focus/);

  // RightStage removes legacy artifact .file-pill-row & deduplicates PlanArtifactAnnotator header
  assert.doesNotMatch(rightStage, /aria-label="Artifact 与方案列表"/);
  assert.match(rightStage, /isArtifactLivePreview\s*=\s*isArtifactTabActive && Boolean\(activeArtifact \|\| virtualPlanDoc\)/);
  assert.match(rightStage, /hideHeaderTitle=\{true\}/);
  assert.match(rightStage, /className="paa-in-workbench"/);
  assert.match(annotator, /hideHeaderTitle\?: boolean;/);
  assert.match(annotator, /\{!hideHeaderTitle && \(/);
});

test('injected bridge script runtime guards fullscreen overflow pollution and IME Escape in vm', () => {
  const nonce = 'vmBridgeNonce_012345';
  const injected = injectArtifactStageBridge('<!doctype html><html><body>Hi</body></html>', nonce);
  const scriptMatch = injected.match(
    /<script data-keel-artifact-bridge="1">([\s\S]*?)<\/script>/,
  );
  assert.ok(scriptMatch, 'expected injected bridge script tag');
  const scriptCode = scriptMatch[1];

  function runBridgeScenario({
    clientWidth,
    scrollWidth,
    metaContent = null,
    nowValue = 1000,
  }) {
    const posted = [];
    const listeners = new Map();
    const roCallbacks = [];
    let currentNow = nowValue;
    let currentClientWidth = clientWidth;
    let currentScrollWidth = scrollWidth;

    const addListener = (type, fn) => {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    };
    const emit = (type, event) => {
      for (const fn of listeners.get(type) ?? []) {
        fn(event);
      }
    };

    const mockParent = {
      postMessage(msg, targetOrigin) {
        posted.push({ msg: { ...msg }, targetOrigin });
      },
    };
    const mockDoc = {
      readyState: 'complete',
      documentElement: {
        get clientWidth() {
          return currentClientWidth;
        },
        get scrollWidth() {
          return currentScrollWidth;
        },
      },
      body: {
        get scrollWidth() {
          return currentScrollWidth;
        },
      },
      querySelectorAll() {
        if (!metaContent) return [];
        return [
          {
            getAttribute(name) {
              if (name === 'name') return 'viewport';
              if (name === 'content') return metaContent;
              return null;
            },
          },
        ];
      },
      addEventListener: addListener,
    };
    const mockWin = {
      parent: mockParent,
      get innerWidth() {
        return currentClientWidth;
      },
      performance: { now: () => currentNow },
      addEventListener: addListener,
    };
    class MockResizeObserver {
      constructor(cb) {
        roCallbacks.push(cb);
      }
      observe() {}
      disconnect() {}
    }

    vm.runInNewContext(scriptCode, {
      window: mockWin,
      document: mockDoc,
      ResizeObserver: MockResizeObserver,
      isFinite,
      parseFloat,
      Math,
      Date,
    });

    return {
      posted,
      emit,
      resize(nextClientWidth, nextScrollWidth = currentScrollWidth) {
        currentClientWidth = nextClientWidth;
        currentScrollWidth = nextScrollWidth;
        for (const cb of roCallbacks) cb();
      },
      advanceNow(ms) {
        currentNow += ms;
      },
    };
  }

  // 1. Fluid page in 1920px fullscreen: scrollWidth === clientWidth -> 0 metrics posted
  const fluidFullscreen = runBridgeScenario({ clientWidth: 1920, scrollWidth: 1920 });
  assert.equal(fluidFullscreen.posted.length, 0);

  // 2. Wide 1480px page in 1280px logical viewport: real overflow -> posts 1480
  const wideOverflow = runBridgeScenario({ clientWidth: 1280, scrollWidth: 1480 });
  assert.equal(wideOverflow.posted.length, 1);
  assert.deepEqual(wideOverflow.posted[0].msg, {
    type: 'keel:artifact-metrics',
    nonce,
    scrollWidth: 1480,
  });

  // 2b. Mobile (390px) -> Desktop (1280px) viewport resize re-reports wide 1480px overflow,
  //     and once parent resizes iframe to 1480px, stops posting (zero loop)
  const mobileToDesktop = runBridgeScenario({ clientWidth: 390, scrollWidth: 1480 });
  assert.equal(mobileToDesktop.posted.length, 1);
  mobileToDesktop.resize(1280, 1480);
  assert.equal(mobileToDesktop.posted.length, 2);
  assert.equal(mobileToDesktop.posted[1].msg.scrollWidth, 1480);
  mobileToDesktop.resize(1480, 1480);
  assert.equal(mobileToDesktop.posted.length, 2);

  // 3. Explicit numeric viewport meta in 1920px fullscreen -> posts 1440
  const metaDeclared = runBridgeScenario({
    clientWidth: 1920,
    scrollWidth: 1920,
    metaContent: 'width=1440, initial-scale=1',
  });
  assert.equal(metaDeclared.posted.length, 1);
  assert.deepEqual(metaDeclared.posted[0].msg, {
    type: 'keel:artifact-metrics',
    nonce,
    scrollWidth: 1440,
  });

  // 4. Escape forwarding honors IME composition, 280ms post-composition latch, blur reset, and defaultPrevented
  const escCtx = runBridgeScenario({ clientWidth: 1280, scrollWidth: 1280 });
  escCtx.emit('keydown', { key: 'Escape', defaultPrevented: true });
  escCtx.emit('keydown', { key: 'Escape', isComposing: true });
  escCtx.emit('keydown', { key: 'Escape', keyCode: 229 });
  escCtx.emit('compositionstart', {});
  escCtx.emit('keydown', { key: 'Escape' });
  escCtx.emit('compositionend', {});
  escCtx.advanceNow(100);
  escCtx.emit('keydown', { key: 'Escape' }); // within 280ms latch -> ignored
  assert.equal(escCtx.posted.length, 0);

  escCtx.advanceNow(200); // now 300ms after compositionend -> allowed
  escCtx.emit('keydown', { key: 'Escape' });
  assert.equal(escCtx.posted.length, 1);
  assert.deepEqual(escCtx.posted[0].msg, { type: 'keel:artifact-escape', nonce });

  // Active composition cleared by blur -> subsequent Escape works
  escCtx.emit('compositionstart', {});
  escCtx.emit('blur', {});
  escCtx.emit('keydown', { key: 'Escape' });
  assert.equal(escCtx.posted.length, 2);
});
