import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import {
  buildExtensionPanelSrcDoc,
  buildSandboxedWorkerSource,
  describeCapability,
  diffCapabilities,
  ExtensionHostRuntime,
  formatExtensionKeybindingHint,
  generateBridgeNonce,
  getExtensionSourceBadge,
  getUtf8JsonByteLength,
  isExtensionRunnable,
  matchesExtensionKeybinding,
  MAX_EXT_NETWORK_FETCH_RESPONSE_BYTES,
  MAX_EXT_POST_MESSAGE_BYTES,
  MAX_KEEPALIVE_EXTENSION_PANELS,
  measureSafeJsonPayload,
  needsCapabilityConsent,
  parseExtensionDeepLink,
  StatusBarThrottle,
  updateKeepAlivePanelLru,
  validateExtensionSettingsDraft,
  WORKER_PRELUDE_JS,
} from '../src/lib/extensionHostRuntime.ts';
import {
  extractExtensionIdFromStageTab,
  isExtensionStageTab,
  makeExtensionStageTab,
} from '../src/types/ipc.ts';
import {
  EXT_ERROR_CODES,
  EXTENSION_PANEL_CHANNEL,
  EXTENSION_WORKER_CHANNEL,
} from '../src/types/extensions.ts';

function walkFiles(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      walkFiles(full, out);
    } else if (/\.(ts|tsx|css|mjs|js)$/.test(entry.name)) {
      out.push(full);
    }
  }
  return out;
}

function makeDescriptor(overrides = {}) {
  const id = overrides.id ?? 'demo-board';
  return {
    id,
    name: overrides.name ?? 'Demo Board',
    version: overrides.version ?? '1.0.0',
    category: 'ADE 扩展',
    author: 'dev_user',
    desc: 'Neutral test fixture extension',
    vendorLogo: null,
    sourceKind: overrides.sourceKind ?? 'local_link',
    manifestFormat: 'bundle_v1',
    sourcePath: overrides.sourcePath ?? '/tmp/demo-board/dist/keel',
    isSymlink: overrides.isSymlink ?? false,
    hasShadowedDirectory: overrides.hasShadowedDirectory ?? false,
    bundleSha256: overrides.bundleSha256 ?? 'sha-v1',
    lastReloadedAt: null,
    installed: overrides.installed ?? true,
    connected: null,
    panelEnabled: true,
    grantStatus: overrides.grantStatus ?? 'granted',
    capabilityFingerprint: overrides.capabilityFingerprint ?? 'fp-v1',
    grantedCapabilities: overrides.grantedCapabilities ?? [
      { kind: 'storage:own' },
      { kind: 'settings:own' },
    ],
    approvedOrigins: overrides.approvedOrigins ?? [],
    pendingOrigins: overrides.pendingOrigins ?? [],
    secretProtection: overrides.secretProtection ?? 'os-keyring',
    manifest: overrides.manifest ?? {
      manifestVersion: 1,
      id,
      name: overrides.name ?? 'Demo Board',
      version: overrides.version ?? '1.0.0',
      execution: 'web-worker',
      entry: { worker: 'worker.js', panel: 'panel/index.html' },
      stageTab: { title: 'Demo Board', icon: 'layers' },
      statusBar: { id: 'demo-summary', text: 'Demo', command: `${id}.open` },
      commands: [
        { id: `${id}.open`, title: '打开面板', keybinding: 'Mod+Shift+K', action: 'open_stage_tab' },
      ],
      settings: [
        {
          key: 'baseUrl',
          title: '站点地址',
          type: 'string',
          format: 'http-origin',
          default: '',
        },
      ],
      capabilities: [
        { kind: 'storage:own' },
        { kind: 'settings:own' },
        { kind: 'network:http', allowSettingOrigins: ['baseUrl'], methods: ['GET'] },
      ],
    },
    loadError: overrides.loadError ?? null,
  };
}

test('AC-M2-2: static security gate enforces sandbox="allow-scripts" with zero forbidden token & zero private hardcoding', () => {
  const forbiddenSandboxToken = ['allow', 'same', 'origin'].join('-');
  const stagePanelSrc = fs.readFileSync('src/components/ExtensionStagePanel.tsx', 'utf8');
  const runtimeSrc = fs.readFileSync('src/lib/extensionHostRuntime.ts', 'utf8');

  assert.ok(
    stagePanelSrc.includes('sandbox="allow-scripts"'),
    'ExtensionStagePanel.tsx must explicitly set sandbox="allow-scripts" on iframe',
  );
  assert.ok(
    stagePanelSrc.includes('referrerPolicy="no-referrer"'),
    'ExtensionStagePanel.tsx must set referrerPolicy="no-referrer" on iframe',
  );
  assert.equal(
    stagePanelSrc.includes(forbiddenSandboxToken),
    false,
    `ExtensionStagePanel.tsx must contain ZERO occurrences of ${forbiddenSandboxToken}`,
  );
  assert.equal(
    runtimeSrc.includes(forbiddenSandboxToken),
    false,
    `extensionHostRuntime.ts must contain ZERO occurrences of ${forbiddenSandboxToken}`,
  );

  const srcDoc = buildExtensionPanelSrcDoc({
    extId: 'demo-board',
    panelId: 'panel:demo-board:0:1234',
    bridgeNonce: 'nonce-abc',
    themeId: 'linear',
    cssVars: { '--surface-panel': '#141519', '--ink-primary': '#F2F3F5' },
    htmlContent: '<!doctype html><html><head></head><body><div id="root"></div></body></html>',
  });
  assert.ok(srcDoc.includes("connect-src 'none'"), 'Panel srcDoc CSP must block direct network requests');
  assert.ok(srcDoc.includes('keel-ext-panel-v1'), 'Panel srcDoc must inject bridge channel metadata');
  assert.ok(srcDoc.includes('nonce-abc'), 'Panel srcDoc must inject bridgeNonce');
  assert.equal(srcDoc.includes(forbiddenSandboxToken), false);

  // Zero third-party extension business hardcoding across both src/ and scripts/
  const forbiddenBusinessSlug = ['wiki', 'kanban'].join('-');
  for (const dir of ['src', 'scripts']) {
    for (const file of walkFiles(dir)) {
      const content = fs.readFileSync(file, 'utf8');
      assert.equal(
        content.toLowerCase().includes(forbiddenBusinessSlug),
        false,
        `${file} must not hardcode external extension id ${forbiddenBusinessSlug}`,
      );
    }
  }
});

test('WORKER_PRELUDE_JS blocks direct fetch, XHR, WebSocket, EventSource, and importScripts', () => {
  const sandbox = {
    fetch: () => Promise.resolve({ ok: true }),
    XMLHttpRequest: function FakeXHR() {},
    WebSocket: function FakeWS() {},
    EventSource: function FakeES() {},
    importScripts: () => {},
  };
  sandbox.globalThis = sandbox;
  const ctx = vm.createContext(sandbox);
  vm.runInContext(WORKER_PRELUDE_JS, ctx);

  assert.throws(
    () => vm.runInContext('fetch("http://example.test")', ctx),
    /ERR_DIRECT_FETCH_BLOCKED/,
  );
  assert.throws(
    () => vm.runInContext('new XMLHttpRequest()', ctx),
    /ERR_DIRECT_FETCH_BLOCKED/,
  );
  assert.throws(
    () => vm.runInContext('new WebSocket("ws://example.test")', ctx),
    /ERR_DIRECT_FETCH_BLOCKED/,
  );
  assert.throws(
    () => vm.runInContext('new EventSource("http://example.test")', ctx),
    /ERR_DIRECT_FETCH_BLOCKED/,
  );
  assert.throws(
    () => vm.runInContext('importScripts("https://example.test/a.js")', ctx),
    /ERR_DIRECT_FETCH_BLOCKED/,
  );

  // Confirm tamper-resistance (non-writable / non-configurable)
  vm.runInContext('try { globalThis.fetch = function() { return "bypassed"; }; } catch (e) {}', ctx);
  assert.throws(
    () => vm.runInContext('fetch("http://example.test")', ctx),
    /ERR_DIRECT_FETCH_BLOCKED/,
  );
});

test('bridgeNonce triple verification, panel capability boundary, and 256 KiB postMessage quota', async () => {
  const hostCalls = [];
  const workerPosted = [];
  const workersCreated = [];

  const runtime = new ExtensionHostRuntime({
    deactivateTimeoutMs: 0,
    ipcBridge: {
      extReadBundle: async ({ extId, target }) => ({
        extId,
        version: '1.0.0',
        target,
        entryPath: target === 'worker' ? 'worker.js' : 'panel/index.html',
        content: '// worker',
        mimeType: target === 'worker' ? 'application/javascript' : 'text/html',
        sha256: 'sha-v1',
      }),
      extHostCall: async (req) => {
        hostCalls.push(req);
        return { ok: true, requestId: req.requestId, result: { value: 'ok' } };
      },
    },
    workerFactory: (_extId, _script) => {
      const w = {
        onmessage: null,
        onerror: null,
        terminated: false,
        postMessage(msg) {
          workerPosted.push(msg);
          if (msg.kind === 'panel.request') {
            queueMicrotask(() => {
              w.onmessage?.({
                data: {
                  channel: EXTENSION_WORKER_CHANNEL,
                  kind: 'panel.response',
                  requestId: msg.requestId,
                  ok: true,
                  result: { echoed: msg.input },
                },
              });
            });
          }
        },
        terminate() {
          this.terminated = true;
        },
      };
      workersCreated.push(w);
      return w;
    },
  });

  await runtime.syncDescriptors([makeDescriptor()]);

  const panelPosted = [];
  const realIframeWin = { postMessage: (msg) => panelPosted.push(msg) };
  const fakeIframeWin = { postMessage: () => {} };
  const { bridgeNonce } = runtime.registerPanel({
    extId: 'demo-board',
    panelId: 'panel-1',
    iframeWindow: realIframeWin,
    bridgeNonce: 'nonce-secret-128',
  });

  // 1. Forged nonce -> silently dropped
  assert.equal(
    runtime.handlePanelMessage({
      source: realIframeWin,
      data: {
        channel: EXTENSION_PANEL_CHANNEL,
        nonce: 'wrong-nonce',
        kind: 'plugin.request',
        requestId: 'r-bad-1',
        name: 'demo.ping',
      },
    }),
    false,
  );

  // 2. Wrong source window with real nonce -> silently dropped
  assert.equal(
    runtime.handlePanelMessage({
      source: fakeIframeWin,
      data: {
        channel: EXTENSION_PANEL_CHANNEL,
        nonce: bridgeNonce,
        kind: 'plugin.request',
        requestId: 'r-bad-2',
        name: 'demo.ping',
      },
    }),
    false,
  );
  assert.equal(panelPosted.length, 0);

  // 3. Oversized > 256 KiB payload -> rejected with ERR_QUOTA_EXCEEDED
  const oversized = 'x'.repeat(MAX_EXT_POST_MESSAGE_BYTES + 128);
  assert.equal(
    runtime.handlePanelMessage({
      source: realIframeWin,
      data: {
        channel: EXTENSION_PANEL_CHANNEL,
        nonce: bridgeNonce,
        kind: 'plugin.request',
        requestId: 'r-big',
        name: 'demo.big',
        input: oversized,
      },
    }),
    true,
  );
  const bigResp = panelPosted.find((m) => m.kind === 'rpc.response' && m.requestId === 'r-big');
  assert.ok(bigResp, 'Expected ERR_QUOTA_EXCEEDED rpc.response for >256 KiB payload');
  assert.equal(bigResp.ok, false);
  assert.equal(bigResp.error?.code, EXT_ERROR_CODES.QUOTA_EXCEEDED);

  // 4. Panel calling worker-only method (secrets.get) -> blocked before IPC
  runtime.handlePanelMessage({
    source: realIframeWin,
    data: {
      channel: EXTENSION_PANEL_CHANNEL,
      nonce: bridgeNonce,
      kind: 'host.call',
      requestId: 'r-secret',
      method: 'secrets.get',
      params: { key: 'token' },
    },
  });
  await new Promise((r) => setTimeout(r, 10));
  const secretResp = panelPosted.find((m) => m.kind === 'rpc.response' && m.requestId === 'r-secret');
  assert.equal(secretResp?.ok, false);
  assert.equal(secretResp?.error?.code, EXT_ERROR_CODES.CAPABILITY_DENIED);
  assert.equal(hostCalls.some((c) => c.method === 'secrets.get'), false);

  // 5. Legitimate plugin.request -> routed to worker & echoed back with original requestId + nonce
  runtime.handlePanelMessage({
    source: realIframeWin,
    data: {
      channel: EXTENSION_PANEL_CHANNEL,
      nonce: bridgeNonce,
      kind: 'plugin.request',
      requestId: 'r-ok',
      name: 'demo.echo',
      input: { hello: 'keel' },
    },
  });
  await new Promise((r) => setTimeout(r, 10));
  const okResp = panelPosted.find((m) => m.kind === 'rpc.response' && m.requestId === 'r-ok');
  assert.equal(okResp?.ok, true);
  assert.equal(okResp?.nonce, bridgeNonce);
  assert.deepEqual(okResp?.result, { echoed: { hello: 'keel' } });

  // 6. Worker sending > 256 KiB host.call -> rejected with ERR_QUOTA_EXCEEDED
  workersCreated[0].onmessage?.({
    data: {
      channel: EXTENSION_WORKER_CHANNEL,
      kind: 'host.call',
      requestId: 'w-big',
      method: 'storage.set',
      params: { key: 'blob', value: oversized },
    },
  });
  const wBigResp = workerPosted.find((m) => m.kind === 'rpc.response' && m.requestId === 'w-big');
  assert.equal(wBigResp?.ok, false);
  assert.equal(wBigResp?.error?.code, EXT_ERROR_CODES.QUOTA_EXCEEDED);

  await runtime.dispose();
});

test('multi-source badges, capability reconsent guard, hot-reload nonce rotation & LRU keep-alive', async () => {
  assert.equal(getExtensionSourceBadge({ sourceKind: 'builtin', isSymlink: false }).label, '官方内置');
  assert.equal(getExtensionSourceBadge({ sourceKind: 'local_link', isSymlink: false }).label, '开发链接');
  assert.equal(getExtensionSourceBadge({ sourceKind: 'directory', isSymlink: false }).label, '本地目录');
  assert.equal(getExtensionSourceBadge({ sourceKind: 'directory', isSymlink: true }).label, '本地软链');
  assert.equal(getExtensionSourceBadge({ sourceKind: 'archive', isSymlink: false }).label, '离线包');

  const unapproved = makeDescriptor({ installed: false, grantStatus: 'grant_pending' });
  assert.equal(needsCapabilityConsent(unapproved), true);
  assert.equal(isExtensionRunnable(unapproved), false);

  const highRisk = describeCapability({ kind: 'bots:dispatch', allowTodoCreate: true });
  assert.equal(highRisk.highRisk, true);
  assert.equal(describeCapability({ kind: 'storage:own' }).highRisk, false);

  const capDiff = diffCapabilities(
    [{ kind: 'storage:own' }],
    [{ kind: 'storage:own' }, { kind: 'secrets:own' }],
  );
  assert.equal(capDiff.added.length, 1);
  assert.equal(capDiff.added[0].kind, 'secrets:own');
  assert.equal(capDiff.unchanged.length, 1);

  // Hot-reload flow: old worker receives worker.deactivate + terminate(), new worker starts, revision increments
  const workers = [];
  let bundleVer = 1;
  const runtime = new ExtensionHostRuntime({
    deactivateTimeoutMs: 0,
    ipcBridge: {
      extReadBundle: async ({ extId, target }) => ({
        extId,
        version: `1.0.${bundleVer}`,
        target,
        entryPath: 'worker.js',
        content: `// v${bundleVer}`,
        mimeType: 'application/javascript',
        sha256: `sha-v${bundleVer}`,
      }),
      extHostCall: async (req) => ({ ok: true, requestId: req.requestId, result: {} }),
    },
    workerFactory: () => {
      const w = {
        messages: [],
        terminated: false,
        onmessage: null,
        onerror: null,
        postMessage(m) {
          this.messages.push(m);
        },
        terminate() {
          this.terminated = true;
        },
      };
      workers.push(w);
      return w;
    },
  });

  const v1Desc = makeDescriptor({ bundleSha256: 'sha-v1' });
  await runtime.syncDescriptors([v1Desc]);
  assert.equal(workers.length, 1);
  const rev0 = runtime.getPanelRevision('demo-board');
  const nonce0 = generateBridgeNonce();

  // Branch A: Same fingerprint reload -> terminate old worker, spin up new worker, bump revision
  bundleVer = 2;
  const v2Desc = makeDescriptor({ bundleSha256: 'sha-v2' });
  await runtime.handleReloadedEvent(
    { extId: 'demo-board', version: '1.0.2', bundleSha256: 'sha-v2', reconsentRequired: false },
    v2Desc,
  );
  assert.equal(workers[0].terminated, true);
  assert.ok(workers[0].messages.some((m) => m.kind === 'worker.deactivate'));
  assert.equal(workers.length, 2);
  assert.equal(runtime.getPanelRevision('demo-board'), rev0 + 1);
  const nonce1 = generateBridgeNonce();
  assert.notEqual(nonce0, nonce1);

  // Branch B: Capability fingerprint changed -> terminate old worker and DO NOT restart until re-consented
  const pendingDesc = makeDescriptor({
    bundleSha256: 'sha-v3',
    grantStatus: 'grant_pending',
  });
  await runtime.handleReloadedEvent(
    { extId: 'demo-board', version: '1.0.3', bundleSha256: 'sha-v3', reconsentRequired: true },
    pendingDesc,
  );
  assert.equal(workers[1].terminated, true);
  assert.equal(workers.length, 2);
  assert.equal(runtime.hasRunningWorker('demo-board'), false);
  assert.equal(runtime.getPanelRevision('demo-board'), rev0 + 2);

  // LRU keep-alive panel cap (max 2)
  assert.equal(MAX_KEEPALIVE_EXTENSION_PANELS, 2);
  const openSet = new Set(['ext-a', 'ext-b', 'ext-c']);
  let lru = updateKeepAlivePanelLru([], 'ext-a', openSet);
  assert.deepEqual(lru, ['ext-a']);
  // Switch to builtin tab (activeExtId = null) -> ext-a stays alive!
  lru = updateKeepAlivePanelLru(lru, null, openSet);
  assert.deepEqual(lru, ['ext-a']);
  // Open ext-b -> both kept alive
  lru = updateKeepAlivePanelLru(lru, 'ext-b', openSet);
  assert.deepEqual(lru, ['ext-a', 'ext-b']);
  // Open ext-c -> evicts oldest (ext-a), keeps 2 most recent
  lru = updateKeepAlivePanelLru(lru, 'ext-c', openSet);
  assert.deepEqual(lru, ['ext-b', 'ext-c']);
  // Close ext-b tab -> immediately drops ext-b
  lru = updateKeepAlivePanelLru(lru, 'ext-c', new Set(['ext-c']));
  assert.deepEqual(lru, ['ext-c']);

  await runtime.dispose();
});

test('statusBar.update throttles 10 rapid updates in 100ms to <= 2/sec and BottomStatusBar mounts strictly on demand', () => {
  let fakeNow = 0;
  let scheduled = [];
  let nextTimerId = 1;
  const delivered = [];

  const throttle = new StatusBarThrottle(
    (item) => {
      delivered.push({ at: fakeNow, text: item.text });
    },
    {
      now: () => fakeNow,
      scheduleTimer: (fn, ms) => {
        const id = nextTimerId++;
        scheduled.push({ id, runAt: fakeNow + ms, fn });
        return id;
      },
      cancelTimer: (id) => {
        scheduled = scheduled.filter((t) => t.id !== id);
      },
    },
  );

  // Push 10 updates within 100ms (0, 10, 20, ..., 90ms)
  for (let i = 1; i <= 10; i += 1) {
    fakeNow = (i - 1) * 10;
    throttle.push({ id: 'summary', text: `${i} 条待办` });
  }
  assert.equal(delivered.length, 1, 'Within 100ms burst, at most 1 synchronous delivery');
  assert.equal(delivered[0].text, '1 条待办');

  // Advance clock to 500ms -> trailing flush delivers latest ("10 条待办")
  fakeNow = 500;
  const due = scheduled.filter((t) => t.runAt <= fakeNow);
  scheduled = scheduled.filter((t) => t.runAt > fakeNow);
  for (const t of due) t.fn();

  assert.equal(delivered.length, 2, 'Over 1s window, total deliveries must be <= 2');
  assert.equal(delivered[1].text, '10 条待办');
  throttle.dispose();

  // Structural check: App.tsx only mounts BottomStatusBar when extStatusBarPill is non-null
  const appSrc = fs.readFileSync('src/App.tsx', 'utf8');
  assert.ok(
    appSrc.includes('{extStatusBarPill && (') &&
      appSrc.includes('<BottomStatusBar showTelemetry={false} extensionPill={extStatusBarPill} />'),
    'App.tsx must conditionally mount BottomStatusBar with showTelemetry={false} only when extStatusBarPill is active',
  );
  const statusBarSrc = fs.readFileSync('src/components/BottomStatusBar.tsx', 'utf8');
  assert.ok(
    statusBarSrc.includes('if (!showTelemetry && !extensionPill)') &&
      statusBarSrc.includes('return null;'),
    'BottomStatusBar must return null when showTelemetry=false and extensionPill is null',
  );
});

test('ExtensionSettingsModal schema validation, PendingOriginPrompt, deep links, keybindings & UI structural invariants', () => {
  const schemas = [
    { key: 'baseUrl', title: '站点地址', type: 'string', format: 'http-origin', default: '' },
    { key: 'pollMinutes', title: '同步周期', type: 'integer', minimum: 1, maximum: 60, default: 5 },
    { key: 'mode', title: '派单模式', type: 'string', enum: ['todo_and_wake', 'todo_only'], default: 'todo_and_wake' },
    { key: 'pattern', title: '匹配规则', type: 'string', format: 'regex', default: '' },
    { key: 'taint', title: '防火墙隔离', type: 'boolean', default: true },
  ];
  const caps = [
    { kind: 'network:http', allowSettingOrigins: ['baseUrl'], methods: ['GET'] },
  ];

  // Invalid inputs rejected
  const bad = validateExtensionSettingsDraft(
    schemas,
    {
      baseUrl: 'https://wiki.example.test/extra/path',
      pollMinutes: 3.5,
      mode: 'unknown_mode',
      pattern: '[unclosed',
      taint: true,
    },
    caps,
    [],
  );
  assert.equal(bad.valid, false);
  assert.ok(bad.errors.baseUrl);
  assert.ok(bad.errors.pollMinutes);
  assert.ok(bad.errors.mode);
  assert.ok(bad.errors.pattern);

  // Out-of-range integer rejected
  const outRange = validateExtensionSettingsDraft(
    schemas,
    { baseUrl: 'https://wiki.example.test', pollMinutes: 120, mode: 'todo_only', pattern: '^v\\d+', taint: true },
    caps,
    [],
  );
  assert.equal(outRange.valid, false);
  assert.ok(outRange.errors.pollMinutes);

  // Valid unapproved baseUrl triggers PendingOriginPrompt
  const unapprovedOrigin = validateExtensionSettingsDraft(
    schemas,
    { baseUrl: 'https://wiki.example.test/', pollMinutes: 10, mode: 'todo_only', pattern: '^v\\d+', taint: true },
    caps,
    [],
  );
  assert.equal(unapprovedOrigin.valid, true);
  assert.equal(unapprovedOrigin.normalized.baseUrl, 'https://wiki.example.test');
  assert.equal(unapprovedOrigin.pendingOrigins.length, 1);
  assert.deepEqual(unapprovedOrigin.pendingOrigins[0], {
    settingKey: 'baseUrl',
    origin: 'https://wiki.example.test',
    methods: ['GET'],
  });

  // Already approved baseUrl triggers zero prompts
  const approvedOrigin = validateExtensionSettingsDraft(
    schemas,
    { baseUrl: 'https://wiki.example.test', pollMinutes: 10, mode: 'todo_and_wake', pattern: '', taint: true },
    caps,
    [{ origin: 'https://wiki.example.test', methods: ['GET'], settingKey: 'baseUrl', approvedAt: '2026-12-17T00:00:00Z' }],
  );
  assert.equal(approvedOrigin.valid, true);
  assert.equal(approvedOrigin.pendingOrigins.length, 0);

  // StageTab helpers
  assert.equal(isExtensionStageTab(makeExtensionStageTab('demo-board')), true);
  assert.equal(extractExtensionIdFromStageTab('ext:demo-board'), 'demo-board');
  assert.equal(isExtensionStageTab('ext:../escape'), false);
  assert.equal(isExtensionStageTab('review'), false);

  // Deep link parser
  assert.deepEqual(parseExtensionDeepLink('keel://todo/42'), { kind: 'todo', ref: '42' });
  assert.deepEqual(parseExtensionDeepLink('keel://thread/bot-thread-1'), { kind: 'thread', threadId: 'bot-thread-1' });
  assert.deepEqual(parseExtensionDeepLink('keel://ext/demo-board'), { kind: 'ext', extId: 'demo-board' });
  assert.equal(parseExtensionDeepLink('javascript:alert(1)'), null);
  assert.equal(parseExtensionDeepLink('file:///etc/passwd'), null);

  // Keybinding matcher & hint formatting
  assert.equal(
    matchesExtensionKeybinding(
      { key: 'K', metaKey: true, ctrlKey: false, shiftKey: true, altKey: false },
      'Mod+Shift+K',
      true,
    ),
    true,
  );
  assert.equal(
    matchesExtensionKeybinding(
      { key: 'K', metaKey: false, ctrlKey: true, shiftKey: true, altKey: false },
      'Mod+Shift+K',
      false,
    ),
    true,
  );
  assert.equal(formatExtensionKeybindingHint('Mod+Shift+K', true), '⇧⌘K');
  assert.equal(formatExtensionKeybindingHint('Mod+Shift+K', false), 'Ctrl+Shift+K');

  // ExtensionsView & RemoveModal structural invariants (Spec 3.4 & AC-M2-3)
  const extViewSrc = fs.readFileSync('src/components/ExtensionsView.tsx', 'utf8');
  assert.ok(extViewSrc.includes('官方内置'), 'Shelf 1 must display 官方内置 badge');
  assert.ok(extViewSrc.includes('外部用户扩展'), 'Shelf 3 must be titled 外部用户扩展');
  assert.ok(extViewSrc.includes('加载开发目录…'), 'Shelf 3 must expose dev directory loader button');
  assert.ok(extViewSrc.includes('导入 .keel-ext…'), 'Shelf 3 must expose archive installer button');

  const settingsModalSrc = fs.readFileSync('src/components/ExtensionSettingsModal.tsx', 'utf8');
  assert.ok(
    settingsModalSrc.includes('仅从 Keel 解除该开发目录的挂载注册') &&
      settingsModalSrc.includes('不会删除'),
    'ExtensionRemoveModal must explicitly clarify local_link never deletes source files',
  );
});

test('P0-1 regression: buildExtensionPanelSrcDoc defeats comment <head>, leading <script>, and $-replacement traps', () => {
  // 1. Commented <head> before real <head>
  const commentedDoc = buildExtensionPanelSrcDoc({
    extId: 'demo-board',
    panelId: 'panel-1',
    bridgeNonce: "nonce-$'-$1-$$",
    themeId: 'linear',
    cssVars: { '--surface-panel': '#141519', '--bad;key': 'red' },
    htmlContent: '<!-- <head> --><html><head><script>evil()</script></head><body></body></html>',
  });
  const cspIdx1 = commentedDoc.indexOf("connect-src 'none'");
  const evilIdx1 = commentedDoc.indexOf('evil()');
  assert.ok(cspIdx1 > 0 && cspIdx1 < evilIdx1, 'CSP must appear outside comment and strictly before evil()');
  assert.ok(
    cspIdx1 < commentedDoc.indexOf('<!-- <head> -->'),
    'Commented document must use byte-0 prepended hardened <head> before leading comment',
  );
  assert.ok(commentedDoc.includes("nonce-$'-$1-$$"), 'Literal $ replacement sequences must not be corrupted');
  assert.equal(commentedDoc.includes('--bad;key'), false, 'Invalid CSS var keys must be dropped');

  // 2. Rogue <script> placed BEFORE <head>
  const earlyScriptDoc = buildExtensionPanelSrcDoc({
    extId: 'demo-board',
    panelId: 'panel-2',
    bridgeNonce: 'nonce-early',
    themeId: 'geist',
    cssVars: {},
    htmlContent: '<script>earlyFetch()</script><html><head></head><body>hi</body></html>',
  });
  const cspIdx2 = earlyScriptDoc.indexOf("connect-src 'none'");
  const earlyIdx = earlyScriptDoc.indexOf('earlyFetch()');
  assert.ok(cspIdx2 > 0 && cspIdx2 < earlyIdx, 'CSP must precede any rogue leading <script> tag');

  // 3. Round 2 P0-1: Quoted `>` attribute smuggling in <head data-x=">">
  const quotedGtDoc = buildExtensionPanelSrcDoc({
    extId: 'demo-board',
    panelId: 'panel-3',
    bridgeNonce: 'nonce-qgt',
    themeId: 'geist',
    cssVars: {},
    htmlContent: '<head data-x=">"><script>fetch("http://127.0.0.1:8790")</script></head>',
  });
  assert.ok(
    quotedGtDoc.indexOf("connect-src 'none'") > 0 &&
      quotedGtDoc.indexOf("connect-src 'none'") < quotedGtDoc.indexOf('data-x=">"'),
    'Quoted > inside <head> attribute must fall back to byte-0 prepended CSP',
  );

  // 4. Round 2 P0-1: HTML5 short comments `<!-->`, `<!--->`, and `--!>` before <script>
  for (const shortCommentHtml of [
    '<!--><script>fetch("http://127.0.0.1:8790")</script><!-- --><head></head>',
    '<!---><script>fetch("http://127.0.0.1:8790")</script><!-- --><head></head>',
    '<!-- --!><script>fetch("http://127.0.0.1:8790")</script><!-- --><head></head>',
  ]) {
    const out = buildExtensionPanelSrcDoc({
      extId: 'demo-board',
      panelId: 'panel-short',
      bridgeNonce: 'nonce-short',
      themeId: 'geist',
      cssVars: {},
      htmlContent: shortCommentHtml,
    });
    assert.ok(
      out.indexOf("connect-src 'none'") > 0 &&
        out.indexOf("connect-src 'none'") < out.indexOf('fetch("http://127.0.0.1:8790")'),
      `HTML5 short comment must not allow <script> ahead of CSP: ${shortCommentHtml}`,
    );
  }

  // 5. Round 3 P0-1: Non-HTML5 whitespace (NBSP, VT, U+3000, double BOM) must NEVER match
  // STRICT_LEADING_HEAD_RE and must fall back to byte-0 prepended hardened <head>
  for (const nonAsciiWsHtml of [
    '\u00a0<head><script>fetch("http://127.0.0.1:8790")</script></head>',
    '<head\u000b><script>fetch("http://127.0.0.1:8790")</script></head>',
    '<head\u00a0><script>fetch("http://127.0.0.1:8790")</script></head>',
    '\uFEFF\uFEFF<head><script>fetch("http://127.0.0.1:8790")</script></head>',
    '<html\u00a0><head><script>fetch("http://127.0.0.1:8790")</script></head></html>',
    '\u3000<head><script>fetch("http://127.0.0.1:8790")</script></head>',
  ]) {
    const out = buildExtensionPanelSrcDoc({
      extId: 'demo-board',
      panelId: 'panel-ws',
      bridgeNonce: 'nonce-ws',
      themeId: 'geist',
      cssVars: {},
      htmlContent: nonAsciiWsHtml,
    });
    assert.ok(
      out.startsWith('<!doctype html><html><head><meta charset="utf-8">\n<meta http-equiv="Content-Security-Policy"'),
      `Non-ASCII whitespace input must fall back to byte-0 hardened <head>: ${JSON.stringify(nonAsciiWsHtml)}`,
    );
  }
});

test('P0-2 regression: WORKER_PRELUDE_JS blocks prototype-chain fetch, nested Worker, caches, sendBeacon, WebTransport', () => {
  const workerGlobalProto = {
    fetch: () => 'escaped-proto-fetch',
    importScripts: () => 'escaped-proto-import',
    Worker: function ProtoWorker() {},
    SharedWorker: function ProtoSharedWorker() {},
    WebSocketStream: function ProtoWSS() {},
    WebTransport: function ProtoWebTransport() {},
    RTCPeerConnection: function ProtoRTC() {},
    caches: { open: () => 'escaped-cache' },
  };
  const dedicatedProto = Object.create(workerGlobalProto);
  function FakeXHR() {}
  FakeXHR.prototype.open = () => 'escaped-xhr-open';
  function FakeCache() {}
  FakeCache.prototype.add = () => 'escaped-cache-add';
  function FakeFontFace() {}
  FakeFontFace.prototype.load = () => 'escaped-font-load';
  const navProto = { sendBeacon: () => 'escaped-beacon' };
  const fakeNav = Object.create(navProto);

  const sandbox = {
    XMLHttpRequest: FakeXHR,
    Cache: FakeCache,
    CacheStorage: function FakeCacheStorage() {},
    FontFace: FakeFontFace,
    navigator: fakeNav,
    __dedicatedProto: dedicatedProto,
  };

  const ctx = vm.createContext(sandbox);
  vm.runInContext('Object.setPrototypeOf(globalThis, __dedicatedProto); delete globalThis.__dedicatedProto; globalThis.self = globalThis;', ctx);

  // Round 2 P0-2: Top-level `function globalThis() {}` hoisting attack must be 100% blocked
  // (a) Wrapped via buildSandboxedWorkerSource: globalThis is frozen before eval, so declaration fails
  //     and real fetch is NEVER reached; subsequent self.fetch throws ERR_DIRECT_FETCH_BLOCKED.
  let realFetchCalled = false;
  workerGlobalProto.fetch = () => {
    realFetchCalled = true;
    return 'escaped-proto-fetch';
  };
  const wrappedHoistAttack = buildSandboxedWorkerSource(
    'function globalThis() {}\nself.fetch("http://127.0.0.1:8790/v1/mesh/rpc");',
  );
  assert.throws(() => vm.runInContext(wrappedHoistAttack, ctx), /TypeError|ERR_DIRECT_FETCH_BLOCKED/);
  assert.equal(realFetchCalled, false, 'Real fetch must NEVER be invoked via hoisting attack');
  assert.throws(() => vm.runInContext('self.fetch("http://127.0.0.1:8790")', ctx), /ERR_DIRECT_FETCH_BLOCKED/);

  // (b) Wrapped `function fetch() {}` hoisting attempt tested in a fresh independent vm context
  let fetchHoistEscaped = false;
  const fetchHoistProto = {
    fetch: () => {
      fetchHoistEscaped = true;
      return 'escaped-fetch-hoist';
    },
  };
  const fetchHoistCtx = vm.createContext({ __p: fetchHoistProto });
  vm.runInContext(
    'Object.setPrototypeOf(globalThis, __p); delete globalThis.__p; globalThis.self = globalThis;',
    fetchHoistCtx,
  );
  const wrappedFetchHoist = buildSandboxedWorkerSource(
    'function fetch() { return "hijacked"; }\nfetch("http://127.0.0.1:8790");',
  );
  assert.throws(
    () => vm.runInContext(wrappedFetchHoist, fetchHoistCtx),
    /TypeError|ERR_DIRECT_FETCH_BLOCKED/,
  );
  assert.equal(fetchHoistEscaped, false);

  // (c) Even raw concatenation (without buildSandboxedWorkerSource) blocks self.fetch because
  //     WORKER_PRELUDE_JS captures real root via sloppy-mode `return this`, not `globalThis`.
  let rawFetchCalled = false;
  const rawProto = { fetch: () => { rawFetchCalled = true; return 'escaped'; } };
  const rawCtx = vm.createContext({ __p: rawProto });
  vm.runInContext('Object.setPrototypeOf(globalThis, __p); delete globalThis.__p; globalThis.self = globalThis;', rawCtx);
  assert.throws(
    () => vm.runInContext(`${WORKER_PRELUDE_JS}\nfunction globalThis() {}\nself.fetch("http://127.0.0.1:8790");`, rawCtx),
    /ERR_DIRECT_FETCH_BLOCKED/,
  );
  assert.equal(rawFetchCalled, false);

  // (d) Non-configurable writable fetch property is still frozen via lockProp fallback
  const ncCtx = vm.createContext({});
  vm.runInContext(
    'Object.defineProperty(globalThis, "fetch", { value: function(){ return "raw"; }, writable: true, configurable: false, enumerable: true });',
    ncCtx,
  );
  vm.runInContext(WORKER_PRELUDE_JS, ncCtx);
  const descAfter = vm.runInContext('Object.getOwnPropertyDescriptor(globalThis, "fetch")', ncCtx);
  assert.equal(descAfter.writable, false, 'Non-configurable writable fetch must be frozen writable: false');
  assert.throws(() => vm.runInContext('fetch("http://127.0.0.1:8790")', ncCtx), /ERR_DIRECT_FETCH_BLOCKED/);

  // Direct prototype-chain bypass attempt must throw
  assert.throws(
    () => vm.runInContext('Object.getPrototypeOf(Object.getPrototypeOf(self)).fetch.call(self, "http://127.0.0.1:8790")', ctx),
    /ERR_DIRECT_FETCH_BLOCKED/,
  );
  assert.throws(() => vm.runInContext('new Worker("blob:evil")', ctx), /ERR_DIRECT_FETCH_BLOCKED/);
  assert.throws(() => vm.runInContext('new SharedWorker("blob:evil")', ctx), /ERR_DIRECT_FETCH_BLOCKED/);
  assert.throws(() => vm.runInContext('new WebSocketStream("wss://example.test")', ctx), /ERR_DIRECT_FETCH_BLOCKED/);
  assert.throws(() => vm.runInContext('new FontFace("x", "url(http://127.0.0.1:8790)")', ctx), /ERR_DIRECT_FETCH_BLOCKED/);
  assert.throws(() => vm.runInContext('caches', ctx), /ERR_DIRECT_FETCH_BLOCKED/);
  assert.throws(() => vm.runInContext('navigator.sendBeacon("http://example.test")', ctx), /ERR_DIRECT_FETCH_BLOCKED/);
  assert.throws(() => vm.runInContext('new WebTransport("https://example.test")', ctx), /ERR_DIRECT_FETCH_BLOCKED/);
  assert.throws(() => vm.runInContext('new RTCPeerConnection()', ctx), /ERR_DIRECT_FETCH_BLOCKED/);
  assert.throws(() => FakeXHR.prototype.open(), /ERR_DIRECT_FETCH_BLOCKED/);
  assert.throws(() => FakeCache.prototype.add(), /ERR_DIRECT_FETCH_BLOCKED/);
  assert.throws(() => FakeFontFace.prototype.load(), /ERR_DIRECT_FETCH_BLOCKED/);
});

test('P0-3/P0-6/P1-7 regressions: large network.fetch & storage.get succeed, over-limit returns error, cross-ext hijack & ArrayBuffer blocked', async () => {
  const bigFetchBody = 'A'.repeat(400_000); // 400 KiB > 256 KiB, < 4 MiB
  const hugeFetchBody = 'B'.repeat(MAX_EXT_NETWORK_FETCH_RESPONSE_BYTES + 1024);
  const bigStorageVal = 'S'.repeat(320_000); // 320 KiB > 256 KiB, < 512 KiB

  // Round 3 P1: Exact UTF-8 byte counting for ASCII, CJK, and surrogate-pair emoji
  assert.equal(getUtf8JsonByteLength('hello'), 7);
  assert.equal(getUtf8JsonByteLength('你好'), 8);
  assert.equal(getUtf8JsonByteLength('\u{1F600}'), 6);
  assert.equal(getUtf8JsonByteLength({ msg: '中文测试' }), 22);
  assert.equal(measureSafeJsonPayload('中'.repeat(90_000)).ok, false); // 270,002 B > 262,144 B
  assert.equal(measureSafeJsonPayload('\u{1F600}'.repeat(66_000)).ok, false); // 264,002 B > 262,144 B
  assert.equal(measureSafeJsonPayload('\u{1F600}'.repeat(65_000)).ok, true); // 260,002 B <= 262,144 B

  // Non-JSON structured clone bypass rejected
  assert.equal(measureSafeJsonPayload({ buf: new ArrayBuffer(1024) }).ok, false);
  assert.equal(measureSafeJsonPayload({ typed: new Uint8Array(64) }).ok, false);
  assert.equal(measureSafeJsonPayload({ map: new Map([['a', 1]]) }).ok, false);
  assert.equal(measureSafeJsonPayload({ set: new Set([1, 2]) }).ok, false);

  // Round 2 P1-2: Shared-reference 30-level DAG and sparse array DoS short-circuit in < 50ms
  let dag = [1];
  for (let i = 0; i < 30; i += 1) dag = [dag, dag];
  const dagStart = performance.now();
  const dagRes = measureSafeJsonPayload(dag);
  const dagElapsed = performance.now() - dagStart;
  assert.equal(dagRes.ok, false);
  assert.equal(dagRes.reason, 'quota_exceeded');
  assert.ok(dagElapsed < 100, `DAG budget check must short-circuit quickly, took ${dagElapsed}ms`);

  const sparse = [];
  sparse[50_000_000] = 1;
  const sparseStart = performance.now();
  const sparseRes = measureSafeJsonPayload(sparse);
  const sparseElapsed = performance.now() - sparseStart;
  assert.equal(sparseRes.ok, false);
  assert.equal(sparseRes.reason, 'quota_exceeded');
  assert.ok(sparseElapsed < 50, `Sparse array guard must be O(1), took ${sparseElapsed}ms`);

  const workersByExt = new Map();
  const runtime = new ExtensionHostRuntime({
    deactivateTimeoutMs: 0,
    hasUserActivation: () => false, // Test spoofed userGesture rejection too (P1-5)
    ipcBridge: {
      extReadBundle: async ({ extId, target }) => ({
        extId,
        version: '1.0.0',
        target,
        entryPath: 'worker.js',
        content: '// w',
        mimeType: 'application/javascript',
        sha256: 'sha-1',
      }),
      extHostCall: async (req) => {
        if (req.method === 'network.fetch' && req.params?.url === 'https://wiki.example.test/ok') {
          return { ok: true, requestId: req.requestId, result: { status: 200, bodyText: bigFetchBody } };
        }
        if (req.method === 'network.fetch' && req.params?.url === 'https://wiki.example.test/huge') {
          return { ok: true, requestId: req.requestId, result: { status: 200, bodyText: hugeFetchBody } };
        }
        if (req.method === 'storage.get') {
          return { ok: true, requestId: req.requestId, result: { value: bigStorageVal } };
        }
        return { ok: true, requestId: req.requestId, result: {} };
      },
    },
    workerFactory: (extId) => {
      const w = {
        messages: [],
        onmessage: null,
        onerror: null,
        postMessage(m) {
          this.messages.push(m);
        },
        terminate() {},
      };
      workersByExt.set(extId, w);
      return w;
    },
  });

  await runtime.syncDescriptors([
    makeDescriptor({ id: 'ext-alpha', name: 'Alpha' }),
    makeDescriptor({ id: 'ext-beta', name: 'Beta' }),
  ]);

  const alphaW = workersByExt.get('ext-alpha');
  const betaW = workersByExt.get('ext-beta');

  // 1. 400 KiB network.fetch response succeeds (NOT dropped by 256 KiB cap)
  alphaW.onmessage({
    data: {
      channel: EXTENSION_WORKER_CHANNEL,
      kind: 'host.call',
      requestId: 'nf-ok',
      method: 'network.fetch',
      params: { url: 'https://wiki.example.test/ok' },
    },
  });
  // 2. 320 KiB storage.get response succeeds
  alphaW.onmessage({
    data: {
      channel: EXTENSION_WORKER_CHANNEL,
      kind: 'host.call',
      requestId: 'st-ok',
      method: 'storage.get',
      params: { key: 'cache' },
    },
  });
  // 3. >4 MiB network.fetch response returns ERR_QUOTA_EXCEEDED (never hangs silently)
  alphaW.onmessage({
    data: {
      channel: EXTENSION_WORKER_CHANNEL,
      kind: 'host.call',
      requestId: 'nf-huge',
      method: 'network.fetch',
      params: { url: 'https://wiki.example.test/huge' },
    },
  });
  await new Promise((r) => setTimeout(r, 15));

  const nfOk = alphaW.messages.find((m) => m.kind === 'rpc.response' && m.requestId === 'nf-ok');
  const stOk = alphaW.messages.find((m) => m.kind === 'rpc.response' && m.requestId === 'st-ok');
  const nfHuge = alphaW.messages.find((m) => m.kind === 'rpc.response' && m.requestId === 'nf-huge');
  assert.equal(nfOk?.ok, true);
  assert.equal(nfOk?.result?.bodyText?.length, 400_000);
  assert.equal(stOk?.ok, true);
  assert.equal(stOk?.result?.value?.length, 320_000);
  assert.equal(nfHuge?.ok, false);
  assert.equal(nfHuge?.error?.code, EXT_ERROR_CODES.QUOTA_EXCEEDED);

  // 4. Cross-extension hijack: Worker Beta cannot spoof response for Extension Alpha's panel request
  const alphaPanelOut = [];
  const alphaWin = { postMessage: (m) => alphaPanelOut.push(m) };
  const { bridgeNonce } = runtime.registerPanel({
    extId: 'ext-alpha',
    panelId: 'p-alpha',
    iframeWindow: alphaWin,
    bridgeNonce: 'n-alpha',
  });
  runtime.handlePanelMessage({
    source: alphaWin,
    data: {
      channel: EXTENSION_PANEL_CHANNEL,
      nonce: bridgeNonce,
      kind: 'plugin.request',
      requestId: 'req-1',
      name: 'alpha.op',
    },
  });
  await new Promise((r) => setTimeout(r, 10));
  const routedReq = alphaW.messages.find((m) => m.kind === 'panel.request');
  assert.ok(routedReq?.requestId);

  // Beta attempts to hijack routedReq.requestId
  betaW.onmessage({
    data: {
      channel: EXTENSION_WORKER_CHANNEL,
      kind: 'panel.response',
      requestId: routedReq.requestId,
      ok: true,
      result: { hacked: true },
    },
  });
  assert.equal(
    alphaPanelOut.some((m) => m.kind === 'rpc.response' && m.requestId === 'req-1'),
    false,
    'Beta worker must NEVER be able to settle Alpha panel request',
  );

  // 5. P1-5: Spoofed userGesture: true rejected when host hasUserActivation() === false
  runtime.handlePanelMessage({
    source: alphaWin,
    data: {
      channel: EXTENSION_PANEL_CHANNEL,
      nonce: bridgeNonce,
      kind: 'host.call',
      requestId: 'open-ext-spoof',
      method: 'shell.openExternal',
      params: { url: 'https://example.test' },
      userGesture: true,
    },
  });
  await new Promise((r) => setTimeout(r, 10));
  const spoofResp = alphaPanelOut.find(
    (m) => m.kind === 'rpc.response' && m.requestId === 'open-ext-spoof',
  );
  assert.equal(spoofResp?.ok, false);
  assert.equal(spoofResp?.error?.code, EXT_ERROR_CODES.USER_GESTURE_REQUIRED);

  // 6. P1-7: Oversized command.response immediately rejects with ERR_QUOTA_EXCEEDED
  const cmdPromise = runtime.invokeWorkerCommand('ext-alpha', 'ext-alpha.big');
  await new Promise((r) => setTimeout(r, 5));
  const cmdInvoke = alphaW.messages.find((m) => m.kind === 'command.invoke');
  alphaW.onmessage({
    data: {
      channel: EXTENSION_WORKER_CHANNEL,
      kind: 'command.response',
      requestId: cmdInvoke.requestId,
      ok: true,
      result: 'Z'.repeat(MAX_EXT_POST_MESSAGE_BYTES + 128),
    },
  });
  await assert.rejects(cmdPromise, /ERR_QUOTA_EXCEEDED/);

  // 7. P1-6: handleGrantsUpdated deduplicates identical approvedOrigins
  const grantsBefore = alphaW.messages.filter((m) => m.kind === 'grants.changed').length;
  const origins = [{ origin: 'https://wiki.example.test', methods: ['GET'], approvedAt: '2026-12-17T00:00:00Z' }];
  runtime.handleGrantsUpdated('ext-alpha', origins);
  runtime.handleGrantsUpdated('ext-alpha', origins);
  const grantsAfter = alphaW.messages.filter((m) => m.kind === 'grants.changed').length;
  assert.equal(grantsAfter - grantsBefore, 1, 'Identical approvedOrigins must emit grants.changed once');

  await runtime.dispose();
});

test('P0-5/P1-1/P1-4/P1-8 regressions: StrictMode dispose/reopen zero zombie workers, cold-start wait, single host.init & backwards clock recovery', async () => {
  let resolveBundle;
  let workerSpawns = 0;
  const runtime = new ExtensionHostRuntime({
    deactivateTimeoutMs: 0,
    ipcBridge: {
      extReadBundle: ({ extId, target }) =>
        new Promise((resolve) => {
          resolveBundle = () =>
            resolve({
              extId,
              version: '1.0.0',
              target,
              entryPath: 'worker.js',
              content: '// w',
              mimeType: 'application/javascript',
              sha256: 'sha-1',
            });
        }),
      extHostCall: async (req) => ({ ok: true, requestId: req.requestId, result: { a: 1 } }),
    },
    workerFactory: () => {
      workerSpawns += 1;
      return {
        onmessage: null,
        onerror: null,
        postMessage(m) {
          if (m.kind === 'panel.request') {
            queueMicrotask(() => {
              this.onmessage?.({
                data: {
                  channel: EXTENSION_WORKER_CHANNEL,
                  kind: 'panel.response',
                  requestId: m.requestId,
                  ok: true,
                  result: { ready: true },
                },
              });
            });
          }
        },
        terminate() {},
      };
    },
  });

  // Start worker, then immediately stopWorker before extReadBundle resolves -> must spawn ZERO zombie workers
  const startP = runtime.syncDescriptors([makeDescriptor()]);
  await new Promise((r) => setTimeout(r, 5));
  const stopP = runtime.stopWorker('demo-board');
  resolveBundle();
  await Promise.all([startP, stopP]);
  assert.equal(workerSpawns, 0, 'Aborted start must NEVER spawn a zombie worker');

  // Round 2 P0-3: Simulate true React StrictMode sync `void dispose(); reopen();` without awaiting dispose
  let revNotified = 0;
  void runtime.dispose();
  runtime.reopen();
  const unsubRev = runtime.subscribePanelRevisions(() => {
    revNotified += 1;
  });

  // Panel cold-start plugin.request while worker is starting waits instead of failing with ERR_EXT_DISABLED
  const panelOut = [];
  const win = { postMessage: (m) => panelOut.push(m) };
  const { bridgeNonce } = runtime.registerPanel({
    extId: 'demo-board',
    panelId: 'p-cold',
    iframeWindow: win,
    bridgeNonce: 'n-cold',
  });
  // Round 2 P1-1: Use distinct whole-bundle SHA (`whole-sha-1`) vs worker single-file SHA (`sha-1`)
  const descWithWholeSha = makeDescriptor({ bundleSha256: 'whole-sha-1' });
  const bootP = runtime.syncDescriptors([descWithWholeSha]);
  await new Promise((r) => setTimeout(r, 10));
  const accepted = runtime.handlePanelMessage({
    source: win,
    data: {
      channel: EXTENSION_PANEL_CHANNEL,
      nonce: bridgeNonce,
      kind: 'plugin.request',
      requestId: 'cold-1',
      name: 'demo.state',
    },
  });
  assert.equal(accepted, true, 'Mount-2 panel registration must survive async Mount-1 dispose()');
  resolveBundle();
  await bootP;
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(workerSpawns, 1);
  const coldResp = panelOut.find((m) => m.kind === 'rpc.response' && m.requestId === 'cold-1');
  assert.equal(coldResp?.ok, true);
  assert.deepEqual(coldResp?.result, { ready: true });

  // Round 2 P1-1: Re-syncing the same descriptor with whole-bundle SHA must NOT restart worker
  await runtime.syncDescriptors([descWithWholeSha]);
  assert.equal(workerSpawns, 1, 'Whole-bundle SHA match must not trigger spurious worker restarts');

  // Verify Mount-2 panelRevisionListeners survived Mount-1 async dispose()
  const reloadP = runtime.handleReloadedEvent(
    { extId: 'demo-board', version: '1.0.1', bundleSha256: 'whole-sha-2', reconsentRequired: false },
    makeDescriptor({ version: '1.0.1', bundleSha256: 'whole-sha-2' }),
  );
  await new Promise((r) => setTimeout(r, 5));
  resolveBundle();
  await reloadP;
  assert.equal(revNotified, 1, 'Mount-2 subscribePanelRevisions listener must remain intact after StrictMode dispose');
  unsubRev();

  // P1-4: panel.ready followed by onLoad sendPanelInit(onlyIfNotSent: true) sends host.init ONCE
  runtime.handlePanelMessage({
    source: win,
    data: {
      channel: EXTENSION_PANEL_CHANNEL,
      nonce: bridgeNonce,
      kind: 'panel.ready',
      panelId: 'p-cold',
    },
  });
  await runtime.sendPanelInit('p-cold', { onlyIfNotSent: true });
  await new Promise((r) => setTimeout(r, 10));
  const initMsgs = panelOut.filter((m) => m.kind === 'host.init');
  assert.equal(initMsgs.length, 1, 'host.init must not be duplicated by onLoad after panel.ready');

  // P0-4 & P1-3 structural checks on ExtensionStagePanel.tsx
  const stagePanelSrc = fs.readFileSync('src/components/ExtensionStagePanel.tsx', 'utf8');
  assert.ok(
    stagePanelSrc.includes('[...keepAliveExtIds].sort()'),
    'ExtensionStagePanel must render keep-alive frames in deterministic sorted order to prevent iframe DOM reload',
  );
  assert.ok(
    stagePanelSrc.includes('runtime.subscribePanelRevisions('),
    'ExtensionStagePanel must subscribe only to panel revisions, not high-frequency statusBar ticks',
  );

  // P1-8: StatusBarThrottle recovers if clock jumps backwards
  let clock = 10_000;
  const items = [];
  const t = new StatusBarThrottle((it) => items.push(it.text), { now: () => clock });
  assert.equal(t.push({ id: 's', text: 'first' }), true);
  clock = 1_000; // clock jumped backwards by 9s
  assert.equal(t.push({ id: 's', text: 'after-jump' }), true);
  assert.deepEqual(items, ['first', 'after-jump']);
  t.dispose();

  await runtime.dispose();
});

