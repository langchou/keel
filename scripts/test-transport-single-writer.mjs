import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

import {
  applyThreadUiMetaPatchToProject,
  buildPatchThreadUiMetaArgs,
  buildWorkspaceWriteFileArgs,
  dedupeAppendStreamItem,
  hasStreamOverlap,
  isConfirmedEmptyThread,
  mergeHydratedThreadStream,
  mergeLightweightThreadMeta,
  sanitizeThreadUiMetaPatch,
} from '../src/lib/streamHydration.ts';
import {
  HOST_ONLY_COMMANDS,
  HOST_ONLY_COMMAND_LIST,
  HostCapabilityUnavailableError,
  MAX_HOST_ONLY_COMMANDS,
  createHostShellBridge,
  isHostOnlyCommand,
} from '../src/lib/transport/hostCapabilities.ts';
import { createTauriInProcessTransport } from '../src/lib/transport/tauriInProcessTransport.ts';
import {
  createDaemonHttpWsTransport,
  generateIdempotencyKey,
  isWriteRpcMethod,
} from '../src/lib/transport/daemonHttpWsTransport.ts';
import {
  getActiveTransport,
  getHostShellBridge,
  hasCustomActiveTransport,
  isUsingDaemonTransport,
  resetActiveTransport,
  resetHostShellBridge,
  setActiveTransport,
  setHostShellBridge,
} from '../src/lib/transport/index.ts';
import { runContractCheck } from './check-control-plane-contract.mjs';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/* ── Deterministic Fake Clock & Timers for Zero-Flake Transport Tests ── */
function createFakeScheduler(initialNow = 1_000_000) {
  let currentNow = initialNow;
  let nextId = 1;
  const tasks = new Map();

  const setTimeoutImpl = (fn, delay = 0) => {
    const id = nextId++;
    tasks.set(id, {
      id,
      fn,
      at: currentNow + Math.max(0, Number(delay) || 0),
      interval: null,
      delay: Math.max(0, Number(delay) || 0),
    });
    return id;
  };

  const clearTimeoutImpl = (id) => {
    tasks.delete(id);
  };

  const setIntervalImpl = (fn, delay = 0) => {
    const id = nextId++;
    const step = Math.max(1, Number(delay) || 1);
    tasks.set(id, {
      id,
      fn,
      at: currentNow + step,
      interval: step,
      delay: step,
    });
    return id;
  };

  const clearIntervalImpl = (id) => {
    tasks.delete(id);
  };

  const flushMicrotasks = async () => {
    for (let i = 0; i < 8; i += 1) {
      await Promise.resolve();
    }
  };

  const advance = async (ms) => {
    const target = currentNow + ms;
    while (true) {
      let nextTask = null;
      for (const task of tasks.values()) {
        if (task.at <= target && (!nextTask || task.at < nextTask.at)) {
          nextTask = task;
        }
      }
      if (!nextTask) break;
      currentNow = nextTask.at;
      if (nextTask.interval !== null) {
        nextTask.at = currentNow + nextTask.interval;
      } else {
        tasks.delete(nextTask.id);
      }
      nextTask.fn();
      await flushMicrotasks();
    }
    currentNow = target;
  };

  /** Simulates OS lid-sleep wall-clock jump WITHOUT firing skipped intervals in between. */
  const jumpWallClockAndFireNextInterval = async (jumpMs) => {
    currentNow += jumpMs;
    const intervals = [...tasks.values()].filter((t) => t.interval !== null);
    for (const task of intervals) {
      task.at = currentNow + task.interval;
      task.fn();
      await flushMicrotasks();
    }
  };

  return {
    now: () => currentNow,
    setTimeoutImpl,
    clearTimeoutImpl,
    setIntervalImpl,
    clearIntervalImpl,
    advance,
    flushMicrotasks,
    jumpWallClockAndFireNextInterval,
    pendingTimers: () => [...tasks.values()],
  };
}

function createMockWebSocketHarness() {
  const instances = [];

  class MockWebSocket {
    constructor(url) {
      this.url = url;
      this.readyState = 0; // CONNECTING
      this.sent = [];
      this.closedWith = null;
      this.onopen = null;
      this.onmessage = null;
      this.onerror = null;
      this.onclose = null;
      instances.push(this);
    }

    send(data) {
      if (this.readyState !== 1) throw new Error('socket not open');
      this.sent.push(JSON.parse(data));
    }

    close(code = 1000, reason = '') {
      if (this.readyState === 3) return;
      this.readyState = 3;
      this.closedWith = { code, reason };
      this.onclose?.({ code, reason });
    }

    triggerOpen() {
      this.readyState = 1;
      this.onopen?.({});
    }

    triggerMessage(frame) {
      this.onmessage?.({ data: JSON.stringify(frame) });
    }

    triggerServerClose(code = 1006, reason = 'network_drop') {
      this.readyState = 3;
      this.closedWith = { code, reason };
      this.onclose?.({ code, reason });
    }
  }

  return { MockWebSocket, instances };
}

function makeSampleThread(overrides = {}) {
  return {
    id: 'chat-1',
    slug: 'Initial title',
    titleSource: 'default',
    repo: 'repo-1',
    projectState: 'chat',
    ambient: 'emerald',
    selectedWorkerId: 'w-1',
    activeFileIdx: 2,
    prNumber: 42,
    prUrl: 'https://github.com/example/repo/pull/42',
    testsLabel: 'pass',
    testsLog: 'all green',
    artifacts: [],
    workers: [],
    ptyMounted: {},
    ptyLogs: { 'chat-1:main': ['line 1'] },
    files: [{ path: 'src/a.ts', short: 'a.ts', summary: '', workerId: '', add: 1, del: 0, lines: [] }],
    notes: [],
    stream: [{ id: 'u-1', type: 'user', time: '10:00', text: 'hello' }],
    ...overrides,
  };
}

/* ============================================================================
 * 1. AC-0.3 Static Guard & Control-Plane Contract Checker
 * ============================================================================ */

test('AC-0.3: production src/ has strictly 0 ipc.saveThread() calls and contract script passes', () => {
  const report = runContractCheck(REPO_ROOT);
  assert.equal(report.ok, true, `Contract errors: ${report.errors.join('; ')}`);
  assert.equal(report.stats.saveThreadProductionCalls, 0);
  assert.ok(report.stats.hostOnlyCommands <= MAX_HOST_ONLY_COMMANDS);
  assert.ok(report.stats.controlPlaneCoveragePct >= 90);

  // Execute the CLI script directly as a subprocess to verify exit code 0
  const stdout = execFileSync(
    process.execPath,
    [path.join(REPO_ROOT, 'scripts/check-control-plane-contract.mjs')],
    { cwd: REPO_ROOT, encoding: 'utf8' },
  );
  assert.match(stdout, /\[control-plane-contract\] PASS/);
});

/* ============================================================================
 * 2. ThreadUiMetaPatch Tri-State Serialization, Validation & ETag Passthrough
 * ============================================================================ */

test('patchThreadUiMeta enforces tri-state semantics, rejects bulk fields, and forwards wire payload', async () => {
  // Tri-state sanitization: omitted/undefined dropped, null preserved, value preserved
  const clean = sanitizeThreadUiMetaPatch({
    selectedWorkerId: null,
    activeFileIdx: 3.8,
    ambient: undefined,
    prNumber: 128,
    prUrl: null,
    testsLabel: '12 passed',
  });
  assert.deepEqual(clean, {
    selectedWorkerId: null,
    activeFileIdx: 3,
    prNumber: 128,
    prUrl: null,
    testsLabel: '12 passed',
  });
  assert.equal('ambient' in clean, false);
  assert.equal('selectedWorkerId' in clean, true);
  assert.equal(clean.selectedWorkerId, null);

  // Forbidden bulk fields throw loudly
  for (const forbidden of ['stream', 'files', 'ptyLogs', 'workers', 'notes', 'artifacts', 'projectState']) {
    assert.throws(
      () => sanitizeThreadUiMetaPatch({ [forbidden]: [] }),
      /forbids bulk\/kernel-owned field/,
      `Expected ${forbidden} to be rejected`,
    );
  }

  // Unknown field throws loudly
  assert.throws(
    () => sanitizeThreadUiMetaPatch({ arbitraryUnknown: 123 }),
    /unknown field/,
  );

  // In-memory browser patch application preserves stream/files/ptyLogs strictly
  const base = makeSampleThread();
  const updated = applyThreadUiMetaPatchToProject(base, {
    selectedWorkerId: null,
    activeFileIdx: 0,
    prNumber: null,
    prUrl: null,
    testsLabel: null,
    ambient: 'amber',
  });
  assert.equal(updated.selectedWorkerId, '');
  assert.equal(updated.activeFileIdx, 0);
  assert.equal(updated.prNumber, null);
  assert.equal(updated.prUrl, null);
  assert.equal(updated.testsLabel, '—');
  assert.equal(updated.ambient, 'amber');
  assert.deepEqual(updated.stream, base.stream);
  assert.deepEqual(updated.files, base.files);
  assert.deepEqual(updated.ptyLogs, base.ptyLogs);

  // Wire payload builders + runtime transport registry passthrough
  assert.equal(buildPatchThreadUiMetaArgs('chat-1', { ambient: undefined }), null);
  const wireArgs = buildPatchThreadUiMetaArgs('chat-1', {
    selectedWorkerId: null,
    activeFileIdx: 1,
    ambient: 'emerald',
    prNumber: 77,
    prUrl: 'https://github.com/example/repo/pull/77',
    testsLabel: null,
  });
  assert.deepEqual(wireArgs, {
    threadId: 'chat-1',
    patch: {
      selectedWorkerId: null,
      activeFileIdx: 1,
      ambient: 'emerald',
      prNumber: 77,
      prUrl: 'https://github.com/example/repo/pull/77',
      testsLabel: null,
    },
  });

  // workspaceWriteFile backward-compatible optional expectedEtag
  const write3 = buildWorkspaceWriteFileArgs('/repo/a.ts', 'hello', '/repo');
  assert.equal('expectedEtag' in write3, false);
  assert.deepEqual(write3, { path: '/repo/a.ts', content: 'hello', repoRoot: '/repo' });

  const write4 = buildWorkspaceWriteFileArgs('/repo/a.ts', 'hello2', '/repo', '1735000000-5');
  assert.equal(write4.expectedEtag, '1735000000-5');

  // Active transport injection & reset roundtrip
  const calls = [];
  const mockTransport = {
    kind: 'daemon-http-ws',
    async call(method, params) {
      calls.push({ method, params });
      return method === 'workspace_write_file' ? 42 : undefined;
    },
    async subscribe() {
      return () => {};
    },
    async watchPty() {
      return () => {};
    },
    getConnectionState() {
      return 'connected';
    },
    onConnectionStateChange() {
      return () => {};
    },
  };

  assert.equal(hasCustomActiveTransport(), false);
  assert.equal(isUsingDaemonTransport(), false);
  setActiveTransport(mockTransport);
  try {
    assert.equal(hasCustomActiveTransport(), true);
    assert.equal(isUsingDaemonTransport(), true);
    await getActiveTransport().call('patch_thread_ui_meta', wireArgs);
    await getActiveTransport().call('workspace_write_file', write4);
    assert.equal(calls.length, 2);
    assert.equal(calls[0].method, 'patch_thread_ui_meta');
    assert.deepEqual(calls[0].params, wireArgs);
    assert.equal(calls[1].method, 'workspace_write_file');
    assert.equal(calls[1].params.expectedEtag, '1735000000-5');
  } finally {
    resetActiveTransport();
  }
  assert.equal(hasCustomActiveTransport(), false);
  assert.equal(isUsingDaemonTransport(), false);
});

/* ============================================================================
 * 3. Lightweight list_threads Hydration & User Bubble Deduplication
 * ============================================================================ */

test('stream hydration merges history with in-flight live items, dedupes user bubbles, and protects unhydrated threads', () => {
  // 1. In-flight live item arrives BEFORE loadThreadStream finishes under lightweight list_threads
  const historical = [
    { id: 'u-1', type: 'user', time: '09:00', text: 'first' },
    { id: 'a-1', type: 'assistant', engine: 'AGY', time: '09:01', text: 'reply 1' },
  ];
  const inFlightLive = [
    { id: 'u-2', type: 'user', time: '09:05', text: 'second' },
  ];
  const merged = mergeHydratedThreadStream(historical, inFlightLive);
  assert.deepEqual(
    merged.map((m) => m.id),
    ['u-1', 'a-1', 'u-2'],
  );

  // 2. Optimistic user bubble followed by authoritative backend user item with different ID dedupes in place
  const optimistic = [{ id: 'u-local-1', type: 'user', time: '09:10', text: 'deploy now' }];
  const authoritative = { id: 'msg-server-99', type: 'user', time: '09:10', text: 'deploy now' };
  const deduped = dedupeAppendStreamItem(optimistic, authoritative);
  assert.equal(deduped.length, 1);
  assert.equal(deduped[0].id, 'msg-server-99');

  // 3. Lightweight projection unhydrated thread (`stream: []`, no pageMeta) is NEVER auto-pruned
  const unhydratedHistorical = makeSampleThread({
    id: 'chat-old',
    slug: 'Important history',
    acpSessionId: null,
    stream: [],
  });
  const sessionCreatedEmpty = new Set(['chat-new-blank']);
  assert.equal(isConfirmedEmptyThread(unhydratedHistorical, undefined, sessionCreatedEmpty), false);

  // Confirmed totalCount === 0 from loadThreadStream IS prunable
  assert.equal(
    isConfirmedEmptyThread(
      unhydratedHistorical,
      { hasMore: false, oldestSeq: null, totalCount: 0, loading: false },
      sessionCreatedEmpty,
    ),
    true,
  );
  // Confirmed totalCount > 0 is NOT prunable
  assert.equal(
    isConfirmedEmptyThread(
      unhydratedHistorical,
      { hasMore: false, oldestSeq: 1, totalCount: 14, loading: false },
      sessionCreatedEmpty,
    ),
    false,
  );
  // Fresh blank thread created in this session IS prunable before messages arrive
  const freshBlank = makeSampleThread({ id: 'chat-new-blank', acpSessionId: null, stream: [] });
  assert.equal(isConfirmedEmptyThread(freshBlank, undefined, sessionCreatedEmpty), true);

  // 4. Lightweight listThreads() refresh does NOT wipe already-hydrated stream/files/ptyLogs
  const hydrated = makeSampleThread({ id: 'chat-1', slug: 'Old slug' });
  const lightweightUpdate = makeSampleThread({
    id: 'chat-1',
    slug: 'Updated slug',
    stream: [],
    files: [],
    ptyLogs: {},
  });
  const preserved = mergeLightweightThreadMeta(hydrated, lightweightUpdate);
  assert.equal(preserved.slug, 'Updated slug');
  assert.deepEqual(preserved.stream, hydrated.stream);
  assert.deepEqual(preserved.files, hydrated.files);
  assert.deepEqual(preserved.ptyLogs, hydrated.ptyLogs);
});

/* ============================================================================
 * 4. DaemonHttpWsTransport Full Lifecycle Tests
 * ============================================================================ */

test('daemonHttpWsTransport exchanges ws-ticket, tracks since_seq, and applies 0.5s..15s backoff with 10s stable reset', async () => {
  const clock = createFakeScheduler(10_000);
  const wsHarness = createMockWebSocketHarness();
  const ticketRequests = [];
  let ticketCounter = 0;

  const fetchImpl = async (url, init) => {
    if (String(url).endsWith('/api/v1/ws-ticket')) {
      ticketRequests.push({ url: String(url), init });
      ticketCounter += 1;
      return {
        ok: true,
        status: 200,
        headers: { get: () => 'application/json' },
        async json() {
          return { ticket: `kwt_ticket_${ticketCounter}` };
        },
      };
    }
    throw new Error(`Unexpected fetch ${url}`);
  };

  const stateHistory = [];
  const transport = createDaemonHttpWsTransport({
    baseUrl: 'http://127.0.0.1:7890/',
    token: 'secret-local-token',
    fetchImpl,
    WebSocketImpl: wsHarness.MockWebSocket,
    now: clock.now,
    randomJitter: () => 0,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
    setIntervalImpl: clock.setIntervalImpl,
    clearIntervalImpl: clock.clearIntervalImpl,
  });
  transport.onConnectionStateChange((st) => stateHistory.push(st));

  const received = [];
  await transport.subscribe('acp:session_update', (p) => received.push(p));
  await clock.flushMicrotasks();

  assert.equal(ticketRequests.length, 1);
  assert.equal(ticketRequests[0].init.method, 'POST');
  assert.equal(ticketRequests[0].init.headers.Authorization, 'Bearer secret-local-token');
  assert.equal(ticketRequests[0].init.headers['X-Keel-CSRF'], '1');
  assert.equal(wsHarness.instances.length, 1);
  assert.equal(
    wsHarness.instances[0].url,
    'ws://127.0.0.1:7890/api/v1/ws?ticket=kwt_ticket_1',
  );

  // Open socket 1, deliver events seq 5 and duplicate seq 5, then seq 6
  wsHarness.instances[0].triggerOpen();
  assert.equal(transport.getConnectionState(), 'connected');
  wsHarness.instances[0].triggerMessage({
    type: 'event',
    seq: 5,
    event: 'acp:session_update',
    payload: { delta: 'a' },
  });
  wsHarness.instances[0].triggerMessage({
    type: 'event',
    seq: 5,
    event: 'acp:session_update',
    payload: { delta: 'dup' },
  });
  wsHarness.instances[0].triggerMessage({
    type: 'event',
    seq: 6,
    event: 'acp:session_update',
    payload: { delta: 'b' },
  });
  assert.deepEqual(received, [{ delta: 'a' }, { delta: 'b' }]);

  // Drop connection BEFORE 10s stable window (at +2s) -> backoff attempt 0 -> 500ms
  await clock.advance(2_000);
  wsHarness.instances[0].triggerServerClose(1008, 'slow_consumer');
  assert.equal(transport.getConnectionState(), 'reconnecting');

  await clock.advance(499);
  assert.equal(wsHarness.instances.length, 1);
  await clock.advance(1);
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(wsHarness.instances.length, 2);
  // Reconnect carries since_seq=6
  assert.equal(
    wsHarness.instances[1].url,
    'ws://127.0.0.1:7890/api/v1/ws?ticket=kwt_ticket_2&since_seq=6',
  );

  // Open socket 2 briefly (+1s, < 10s) then close -> backoff MUST NOT have reset (now 1000ms!)
  wsHarness.instances[1].triggerOpen();
  await clock.advance(1_000);
  wsHarness.instances[1].triggerServerClose(1006, 'flaky');
  await clock.advance(999);
  assert.equal(wsHarness.instances.length, 2);
  await clock.advance(1);
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(wsHarness.instances.length, 3);

  // Open socket 3 and stay connected >= 10s -> backoff attempt MUST reset to 0 (500ms next time)
  wsHarness.instances[2].triggerOpen();
  await clock.advance(10_000);
  assert.equal(transport.getDiagnostics().reconnectAttempt, 0);

  wsHarness.instances[2].triggerServerClose(1006, 'after_stable');
  await clock.advance(500);
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(wsHarness.instances.length, 4);

  // Verify exact exponential progression up to 15_000ms cap (attempt 1=1s, 2=2s, 3=4s, 4=8s, 5=15s, 6=15s)
  for (const expectedDelayMs of [1_000, 2_000, 4_000, 8_000, 15_000, 15_000]) {
    const cur = wsHarness.instances[wsHarness.instances.length - 1];
    const countBefore = wsHarness.instances.length;
    cur.triggerServerClose(1006, 'down');
    await clock.advance(expectedDelayMs - 1);
    assert.equal(
      wsHarness.instances.length,
      countBefore,
      `must wait full ${expectedDelayMs}ms before reconnecting`,
    );
    await clock.advance(1);
    assert.equal(
      wsHarness.instances.length,
      countBefore + 1,
      `must reconnect at ${expectedDelayMs}ms`,
    );
  }

  assert.ok(stateHistory.includes('connecting'));
  assert.ok(stateHistory.includes('connected'));
  assert.ok(stateHistory.includes('reconnecting'));
  transport.destroy();
});

test('daemonHttpWsTransport sends 25s heartbeat ping and detects >35s OS sleep wall-clock jump with 4s pong timeout', async () => {
  const clock = createFakeScheduler(50_000);
  const wsHarness = createMockWebSocketHarness();

  const fetchImpl = async () => ({
    ok: true,
    status: 200,
    headers: { get: () => 'application/json' },
    async json() {
      return { ticket: 'kwt_hb' };
    },
  });

  const transport = createDaemonHttpWsTransport({
    baseUrl: 'http://127.0.0.1:7890',
    fetchImpl,
    WebSocketImpl: wsHarness.MockWebSocket,
    now: clock.now,
    randomJitter: () => 0,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
    setIntervalImpl: clock.setIntervalImpl,
    clearIntervalImpl: clock.clearIntervalImpl,
  });

  const connectPromise = transport.connect();
  await clock.flushMicrotasks();
  wsHarness.instances[0].triggerOpen();
  await connectPromise;

  // Normal 25s heartbeat -> sends ping, server replies pong -> stays connected
  await clock.advance(25_000);
  const ws1 = wsHarness.instances[0];
  assert.equal(ws1.sent.length, 1);
  assert.equal(ws1.sent[0].type, 'ping');
  assert.equal(ws1.sent[0].reason, 'heartbeat');
  ws1.triggerMessage({ type: 'pong' });
  await clock.advance(5_000);
  assert.equal(ws1.readyState, 1);

  // Simulate Mac lid sleep: wall clock jumps +45_000ms (> 35_000ms sleepJumpMs)
  await clock.jumpWallClockAndFireNextInterval(45_000);
  assert.equal(ws1.sent.length, 2);
  assert.equal(ws1.sent[1].type, 'ping');
  assert.equal(ws1.sent[1].reason, 'sleep_jump');
  assert.equal(transport.getDiagnostics().sleepJumpProbesSent, 1);

  // No pong within 4_000ms -> forces close & triggers reconnect
  await clock.advance(4_000);
  assert.equal(ws1.readyState, 3);
  assert.equal(ws1.closedWith.reason, 'pong_timeout:sleep_jump');
  assert.equal(transport.getConnectionState(), 'reconnecting');

  transport.destroy();
});

test('daemonHttpWsTransport auto-generates 16-byte idempotencyKey for writes and safely resends same key across transient disconnect', async () => {
  const clock = createFakeScheduler(100_000);
  const wsHarness = createMockWebSocketHarness();

  // Verify 16-byte hex generator & write classification
  const deterministicKey = generateIdempotencyKey(
    (len) => new Uint8Array(Array.from({ length: len }, (_, i) => i)),
  );
  assert.equal(deterministicKey, '000102030405060708090a0b0c0d0e0f');
  assert.equal(deterministicKey.length, 32);
  assert.equal(isWriteRpcMethod('enqueue_thread_prompt'), true);
  assert.equal(isWriteRpcMethod('patch_thread_ui_meta'), true);
  assert.equal(isWriteRpcMethod('list_threads'), false);
  assert.equal(isWriteRpcMethod('bootstrap_state'), false);

  const rpcCalls = [];
  let writeAttempt = 0;
  const fetchImpl = async (url, init) => {
    rpcCalls.push({ url: String(url), headers: init.headers, body: JSON.parse(init.body) });
    if (String(url).endsWith('/api/v1/rpc/enqueue_thread_prompt')) {
      writeAttempt += 1;
      if (writeAttempt === 1) {
        throw new TypeError('Failed to fetch: connection reset');
      }
      return {
        ok: true,
        status: 200,
        headers: { get: () => 'application/json' },
        async json() {
          return { ok: true, result: { accepted: true } };
        },
      };
    }
    if (String(url).endsWith('/api/v1/rpc/list_threads')) {
      return {
        ok: true,
        status: 200,
        headers: { get: () => 'application/json' },
        async json() {
          return [];
        },
      };
    }
    return {
      ok: false,
      status: 400,
      headers: { get: () => 'application/json' },
      async json() {
        return { error: 'bad request' };
      },
    };
  };

  const transport = createDaemonHttpWsTransport({
    baseUrl: 'http://127.0.0.1:7890',
    token: 'tok-1',
    fetchImpl,
    WebSocketImpl: wsHarness.MockWebSocket,
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
    setIntervalImpl: clock.setIntervalImpl,
    clearIntervalImpl: clock.clearIntervalImpl,
  });

  // Read-only call does not auto-attach idempotency key
  const threads = await transport.call('list_threads');
  assert.deepEqual(threads, []);
  assert.equal(rpcCalls[0].headers['X-Keel-Idempotency-Key'], undefined);

  // Write call auto-generates 32-hex-char (16B) key, fails once on network drop, retries with IDENTICAL key
  const writePromise = transport.call('enqueue_thread_prompt', { threadId: 't1', text: 'hi' });
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(rpcCalls.length, 2);
  const firstKey = rpcCalls[1].headers['X-Keel-Idempotency-Key'];
  assert.match(firstKey, /^[0-9a-f]{32}$/);

  await clock.advance(300);
  const res = await writePromise;
  assert.deepEqual(res, { accepted: true });
  assert.equal(rpcCalls.length, 3);
  assert.equal(rpcCalls[2].headers['X-Keel-Idempotency-Key'], firstKey);

  // 4xx error is NOT retried
  await assert.rejects(
    () => transport.call('patch_thread_ui_meta', { threadId: 't1', patch: {} }),
    /bad request/,
  );
  assert.equal(rpcCalls.length, 4);

  // Caller AbortSignal rejects immediately without invoking fetch
  const ac = new AbortController();
  ac.abort();
  await assert.rejects(
    () => transport.call('patch_thread_ui_meta', { threadId: 't1', patch: {} }, { signal: ac.signal }),
    (err) => err && err.name === 'AbortError',
  );
  assert.equal(rpcCalls.length, 4);

  transport.destroy();
});

test('daemonHttpWsTransport enforces 10s cold-start storm suppression, ReplayGap callback, and ref-counted watchPty with pty:lagged', async () => {
  const clock = createFakeScheduler(200_000);
  const wsHarness = createMockWebSocketHarness();
  let ticketNo = 0;

  const fetchImpl = async () => ({
    ok: true,
    status: 200,
    headers: { get: () => 'application/json' },
    async json() {
      ticketNo += 1;
      return { ticket: `kwt_pty_${ticketNo}` };
    },
  });

  const replayGaps = [];
  const transport = createDaemonHttpWsTransport({
    baseUrl: 'http://127.0.0.1:7890',
    fetchImpl,
    WebSocketImpl: wsHarness.MockWebSocket,
    now: clock.now,
    randomJitter: () => 0,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
    setIntervalImpl: clock.setIntervalImpl,
    clearIntervalImpl: clock.clearIntervalImpl,
    onReplayGap: (ev) => replayGaps.push(ev),
  });

  const p = transport.connect();
  await clock.flushMicrotasks();
  wsHarness.instances[0].triggerOpen();
  await p;

  // Cold-start ReplayGap inside 10s window is suppressed (anti-double-pull storm)
  wsHarness.instances[0].triggerMessage({
    type: 'replay_gap',
    expectedSeq: 1,
    oldestAvailableSeq: 50,
    latestSeq: 120,
    reason: 'cold_start_ring_evicted',
  });
  assert.equal(replayGaps.length, 0);
  assert.equal(transport.getDiagnostics().suppressedColdStartReplayGaps, 1);
  assert.equal(transport.getDiagnostics().lastSeq, 120);

  // Reference-counted watchPty: 2 watchers -> 1 pty.watch(true); unsubscribe 1 -> still watched; unsubscribe 2nd -> pty.watch(false)
  const outA = [];
  const outB = [];
  const laggedA = [];
  const exitsB = [];

  const unA = await transport.watchPty('chat-1:main', {
    onOutput: (d) => outA.push(d),
    onLagged: (ev) => laggedA.push(ev),
  });
  const unB = await transport.watchPty('chat-1:main', {
    onOutput: (d) => outB.push(d),
    onExit: (code) => exitsB.push(code),
  });

  const watchFrames = wsHarness.instances[0].sent.filter((f) => f.type === 'pty.watch');
  assert.deepEqual(watchFrames, [{ type: 'pty.watch', sessionKey: 'chat-1:main', watch: true }]);

  wsHarness.instances[0].triggerMessage({
    type: 'pty_output',
    sessionKey: 'chat-1:main',
    data: 'hello stdout\n',
  });
  wsHarness.instances[0].triggerMessage({
    type: 'pty_lagged',
    sessionKey: 'chat-1:main',
    droppedBytes: 1_048_576,
    droppedFrames: 12,
  });
  assert.deepEqual(outA, ['hello stdout\n']);
  assert.deepEqual(outB, ['hello stdout\n']);
  assert.deepEqual(laggedA, [
    { sessionKey: 'chat-1:main', droppedBytes: 1_048_576, droppedFrames: 12 },
  ]);

  // Disconnect & reconnect: active PTY watch is auto-re-subscribed, and post-disconnect ReplayGap DOES fire!
  wsHarness.instances[0].triggerServerClose(1006, 'wifi_switch');
  await clock.advance(500);
  await Promise.resolve();
  await Promise.resolve();
  wsHarness.instances[1].triggerOpen();

  assert.deepEqual(
    wsHarness.instances[1].sent.filter((f) => f.type === 'pty.watch'),
    [{ type: 'pty.watch', sessionKey: 'chat-1:main', watch: true }],
  );

  wsHarness.instances[1].triggerMessage({
    type: 'replay_gap',
    expectedSeq: 120,
    oldestAvailableSeq: 300,
    latestSeq: 512,
    reason: 'offline_ring_wrapped',
  });
  assert.equal(replayGaps.length, 1);
  assert.deepEqual(replayGaps[0], {
    expectedSeq: 120,
    oldestAvailableSeq: 300,
    latestSeq: 512,
    reason: 'offline_ring_wrapped',
  });

  // Unsubscribe first watcher -> no unwatch frame yet
  unA();
  assert.equal(
    wsHarness.instances[1].sent.filter((f) => f.type === 'pty.watch' && f.watch === false).length,
    0,
  );

  // pty_exit still reaches remaining watcher B
  wsHarness.instances[1].triggerMessage({
    type: 'pty_exit',
    sessionKey: 'chat-1:main',
    exitCode: 0,
  });
  assert.deepEqual(exitsB, [0]);

  // Unsubscribe last watcher -> sends pty.watch(false)
  unB();
  assert.deepEqual(
    wsHarness.instances[1].sent.filter((f) => f.type === 'pty.watch' && f.watch === false),
    [{ type: 'pty.watch', sessionKey: 'chat-1:main', watch: false }],
  );

  transport.destroy();
});

/* ============================================================================
 * 5. HostCapabilities Web Fallbacks, HOST_ONLY_COMMANDS <= 26 & TauriInProcessTransport
 * ============================================================================ */

test('hostCapabilities enforces <=26 HostShell boundary and provides graceful Web fallbacks', async () => {
  assert.ok(HOST_ONLY_COMMAND_LIST.length <= MAX_HOST_ONLY_COMMANDS);
  assert.equal(HOST_ONLY_COMMANDS.size, HOST_ONLY_COMMAND_LIST.length);
  assert.equal(isHostOnlyCommand('read_clipboard_text'), true);
  assert.equal(isHostOnlyCommand('host_daemon_status'), true);
  assert.equal(isHostOnlyCommand('bootstrap_state'), false);
  assert.equal(isHostOnlyCommand('patch_thread_ui_meta'), false);
  assert.equal(isHostOnlyCommand('send_acp_prompt'), false);

  // Desktop mode delegates cleanly to tauriInvoke and blocks non-host commands
  const nativeCalls = [];
  const desktopBridge = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: async (cmd, args) => {
      nativeCalls.push({ cmd, args });
      return 'native-ok';
    },
    openShellUrl: async (url) => {
      nativeCalls.push({ cmd: 'shell.open', args: { url } });
    },
  });
  assert.equal(await desktopBridge.invokeHost('toggle_devtools'), 'native-ok');
  await desktopBridge.openExternalUrl('https://github.com/langchou/keel');
  assert.deepEqual(nativeCalls, [
    { cmd: 'toggle_devtools', args: undefined },
    { cmd: 'shell.open', args: { url: 'https://github.com/langchou/keel' } },
  ]);
  await assert.rejects(
    () => desktopBridge.invokeHost('list_threads'),
    /not a HostShell command/,
  );

  // Web mode graceful degradation
  let clipboardBuf = 'initial-clip';
  const openedUrls = [];
  const sentNotifs = [];
  let appBadgeCount = 0;

  class MockNotification {
    static permission = 'granted';
    constructor(title, opts) {
      sentNotifs.push({ title, opts });
    }
  }

  const webBridge = createHostShellBridge({
    isDesktopHost: () => false,
    clipboard: {
      readText: async () => clipboardBuf,
      writeText: async (text) => {
        clipboardBuf = text;
      },
    },
    openWindow: (url, target, features) => {
      openedUrls.push({ url, target, features });
      return { opener: 'win', location: { replace: () => {} } };
    },
    NotificationCtor: MockNotification,
    hasDocumentFocus: () => false,
    setAppBadge: (c) => {
      appBadgeCount = c;
    },
    clearAppBadge: () => {
      appBadgeCount = 0;
    },
  });

  assert.equal(await webBridge.readClipboardText(), 'initial-clip');
  await webBridge.writeClipboardText('copied-from-web');
  assert.equal(await webBridge.readClipboardText(), 'copied-from-web');

  await webBridge.openExternalUrl('https://example.com/docs');
  assert.equal(openedUrls[0].url, 'https://example.com/docs');
  assert.equal(openedUrls[0].features, 'noopener,noreferrer');
  await assert.rejects(() => webBridge.openExternalUrl('javascript:alert(1)'), /仅支持打开/);

  const notifRes = await webBridge.sendDesktopNotification({
    title: 'Build Done',
    body: 'All tests passed',
    onlyWhenUnfocused: true,
  });
  assert.equal(notifRes.sent, true);
  assert.equal(notifRes.backend, 'web-notification');
  assert.equal(sentNotifs.length, 1);

  const badgeStatus = await webBridge.setDockBadge(3);
  assert.equal(badgeStatus.dockBadgeCount, 3);
  assert.equal(appBadgeCount, 3);
  await webBridge.setDockBadge(0);
  assert.equal(appBadgeCount, 0);

  // Desktop-only daemon supervision command throws HostCapabilityUnavailableError in pure Web mode
  await assert.rejects(
    () => webBridge.invokeHost('host_daemon_stop'),
    (err) => err instanceof HostCapabilityUnavailableError && err.command === 'host_daemon_stop',
  );
});

test('tauriInProcessTransport invokes directly without param mutation, supports AbortSignal, and shares ref-counted watchPty listeners', async () => {
  const invoked = [];
  const listeners = new Map();
  let listenCalls = 0;
  let unlistenCalls = 0;

  const transport = createTauriInProcessTransport({
    isTauriRuntime: () => true,
    tauriInvoke: async (cmd, args) => {
      invoked.push({ cmd, args });
      return { ok: true };
    },
    tauriListen: async (event, handler) => {
      listenCalls += 1;
      let set = listeners.get(event);
      if (!set) {
        set = new Set();
        listeners.set(event, set);
      }
      set.add(handler);
      return () => {
        unlistenCalls += 1;
        set.delete(handler);
      };
    },
  });

  assert.equal(transport.getConnectionState(), 'connected');
  await transport.call('patch_thread_ui_meta', { threadId: 't1', patch: { activeFileIdx: 2 } });
  assert.deepEqual(invoked, [
    { cmd: 'patch_thread_ui_meta', args: { threadId: 't1', patch: { activeFileIdx: 2 } } },
  ]);

  const ac = new AbortController();
  ac.abort();
  await assert.rejects(
    () => transport.call('list_threads', undefined, { signal: ac.signal }),
    (err) => err && err.name === 'AbortError',
  );

  // Ref-counted PTY watchers share one set of 3 Tauri event listeners (output/exit/lagged)
  const out1 = [];
  const out2 = [];
  const u1 = await transport.watchPty('t1:main', { onOutput: (d) => out1.push(d) });
  const u2 = await transport.watchPty('t1:main', { onOutput: (d) => out2.push(d) });
  assert.equal(listenCalls, 3);

  for (const fn of listeners.get('pty:output')) {
    fn({ payload: { sessionKey: 't1:main', data: 'chunk-1' } });
  }
  assert.deepEqual(out1, ['chunk-1']);
  assert.deepEqual(out2, ['chunk-1']);

  u1();
  assert.equal(unlistenCalls, 0);
  u2();
  assert.equal(unlistenCalls, 3);

  // Verify runtime registry switching & bridge injection
  setActiveTransport(transport);
  const customBridge = createHostShellBridge({ isDesktopHost: () => false });
  setHostShellBridge(customBridge);
  try {
    assert.equal(getActiveTransport(), transport);
    assert.equal(getHostShellBridge(), customBridge);
    const subEvents = [];
    const unSub = await getActiveTransport().subscribe('acp:turn_finished', (p) => subEvents.push(p));
    for (const fn of listeners.get('acp:turn_finished')) {
      fn({ payload: { threadId: 't1' } });
    }
    assert.deepEqual(subEvents, [{ threadId: 't1' }]);
    unSub();

    const ptyOut = [];
    const unPty = await getActiveTransport().watchPty('t1:s2', { onOutput: (d) => ptyOut.push(d) });
    for (const fn of listeners.get('pty:output')) {
      fn({ payload: { sessionKey: 't1:s2', data: 'ok' } });
    }
    assert.deepEqual(ptyOut, ['ok']);
    unPty();
  } finally {
    resetActiveTransport();
    resetHostShellBridge();
  }

  // Verify ipc.ts delegates cleanly to activeTransport & hostShellBridge
  const ipcSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/ipc.ts'), 'utf8');
  assert.ok(ipcSrc.includes('getHostShellBridge().invokeHost<T>(command, args)'));
  assert.ok(ipcSrc.includes('getActiveTransport().call<T>(command, args, opts)'));
  assert.match(ipcSrc, /(?:transport|getActiveTransport\(\))\.watchPty\(sessionKey,/);
  assert.ok(ipcSrc.includes('buildPatchThreadUiMetaArgs(threadId, patch)'));
  assert.ok(ipcSrc.includes('buildWorkspaceWriteFileArgs(path, content, repoRoot, expectedEtag)'));
});

test('App.tsx source invariants: uses patchThreadUiMeta and lightweight hydration guards without bulk saveThread', () => {
  const appSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/App.tsx'), 'utf8');
  assert.ok(appSrc.includes('ipc.patchThreadUiMeta('), 'App.tsx must use ipc.patchThreadUiMeta');
  assert.ok(
    appSrc.includes('mergeHydratedThreadStream('),
    'App.tsx must merge hydrated stream pages cleanly',
  );
  assert.ok(
    appSrc.includes('isConfirmedEmptyThread('),
    'App.tsx must guard unhydrated lightweight threads from empty auto-pruning',
  );
  assert.ok(
    appSrc.includes('mergeLightweightThreadMeta('),
    'App.tsx must preserve hydrated streams across lightweight listThreads refreshes',
  );
  assert.ok(
    appSrc.includes("'transport:replay_gap'"),
    'App.tsx must handle daemon transport ReplayGap re-hydration',
  );
  assert.ok(
    appSrc.includes('isHydratingActiveStream'),
    'App.tsx must suppress empty-state flash while hydrating lightweight thread streams',
  );

  const ipcSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/ipc.ts'), 'utf8');
  assert.ok(
    ipcSrc.includes("'transport:replay_gap'"),
    'ipc.ts LOCAL_ONLY_EVENTS must include transport:replay_gap',
  );
  assert.match(
    ipcSrc,
    /async initLocalProject[\s\S]*?hasLiveBackendTransport\(\)/,
    'initLocalProject must route via hasLiveBackendTransport()',
  );
  assert.match(
    ipcSrc,
    /async readImagePreview[\s\S]*?!hasLiveBackendTransport\(\)/,
    'readImagePreview must route via hasLiveBackendTransport()',
  );
});

test('P1 regressions: repeated prompt dedupe, Load-Older order + identity bailout, and artifacts/swarmSnapshots preservation', () => {
  // P1-1: Repeated prompt ("继续") after an assistant reply must append as a new turn, never overwrite Turn 1
  const turn1 = [
    { id: 'u-1', type: 'user', time: '10:00', text: '继续' },
    { id: 'a-1', type: 'assistant', engine: 'AGY', time: '10:01', text: '步骤 1 完成' },
  ];
  const turn2 = dedupeAppendStreamItem(turn1, {
    id: 'u-2',
    type: 'user',
    time: '10:02',
    text: '继续',
  });
  assert.deepEqual(
    turn2.map((m) => m.id),
    ['u-1', 'a-1', 'u-2'],
  );

  // P1-1: Identical item upsert returns the exact same array reference (React bailout)
  const sameRef = dedupeAppendStreamItem(turn2, {
    id: 'u-2',
    type: 'user',
    time: '10:02',
    text: '继续',
  });
  assert.equal(sameRef, turn2);

  // P1-2: After "Load older messages" ([m1, m2, m3, m4]) + replay_gap tail ([m3, m4]), order stays [m1, m2, m3, m4] with exact reference bailout
  const olderAndTail = [
    { id: 'm1', type: 'user', time: '09:00', text: 'old 1' },
    { id: 'm2', type: 'assistant', engine: 'AGY', time: '09:01', text: 'old reply' },
    { id: 'm3', type: 'user', time: '09:05', text: 'recent 1' },
    { id: 'm4', type: 'assistant', engine: 'AGY', time: '09:06', text: 'recent reply' },
  ];
  const hydratedTail = [
    { id: 'm3', type: 'user', time: '09:05', text: 'recent 1' },
    { id: 'm4', type: 'assistant', engine: 'AGY', time: '09:06', text: 'recent reply' },
  ];
  const mergedSame = mergeHydratedThreadStream(hydratedTail, olderAndTail);
  assert.equal(mergedSame, olderAndTail);

  const withLiveTail = [
    ...olderAndTail,
    { id: 'm5', type: 'user', time: '09:10', text: 'recent 1' },
  ];
  const mergedWithLive = mergeHydratedThreadStream(hydratedTail, withLiveTail);
  assert.deepEqual(
    mergedWithLive.map((m) => m.id),
    ['m1', 'm2', 'm3', 'm4', 'm5'],
  );

  // P1-3: Lightweight list_threads refresh preserves artifacts and swarmSnapshots
  const existing = makeSampleThread({
    artifacts: [
      { id: 'art-1', title: 'Mockup', kind: 'ui', badge: 'v1', version: '1', source: '<div/>' },
    ],
    swarmSnapshots: [
      { id: 'snap-1', label: 'S1', time: '10:00', worker: 'w1', caption: 'ok', kind: 'ui' },
    ],
  });
  const lightweight = makeSampleThread({
    slug: 'Refreshed title',
    stream: [],
    files: [],
    ptyLogs: {},
    artifacts: [],
    swarmSnapshots: [],
  });
  const preserved = mergeLightweightThreadMeta(existing, lightweight);
  assert.equal(preserved.slug, 'Refreshed title');
  assert.deepEqual(preserved.artifacts, existing.artifacts);
  assert.deepEqual(preserved.swarmSnapshots, existing.swarmSnapshots);
});

test('P1 regressions: black-holed WS sleep recovery, mid-handshake disconnect rejection, RPC error envelopes, partial PTY cleanup, and URL hardening', async () => {
  const clock = createFakeScheduler(300_000);
  const sockets = [];

  // Black-holed WebSocket: close() does NOT fire onclose (simulating 30-75s TCP stall after sleep)
  class BlackHoleWebSocket {
    constructor(url) {
      this.url = url;
      this.readyState = 0;
      this.sent = [];
      this.closeCalled = false;
      this.onopen = null;
      this.onmessage = null;
      this.onerror = null;
      this.onclose = null;
      sockets.push(this);
    }
    send(data) {
      this.sent.push(JSON.parse(data));
    }
    close() {
      this.closeCalled = true;
      this.readyState = 2; // CLOSING forever (no onclose callback)
    }
    triggerOpen() {
      this.readyState = 1;
      this.onopen?.({});
    }
  }

  let fetchCalls = 0;
  const fetchImpl = async (url) => {
    fetchCalls += 1;
    const u = String(url);
    if (u.endsWith('/api/v1/ws-ticket')) {
      return {
        ok: true,
        status: 200,
        headers: { get: () => 'application/json' },
        async json() {
          return { ticket: `kwt_bh_${fetchCalls}` };
        },
      };
    }
    if (u.endsWith('/api/v1/rpc/workspace_write_file')) {
      return {
        ok: true,
        status: 200,
        headers: { get: () => 'application/json' },
        async json() {
          return { ok: false, error: 'ERR_ETAG_MISMATCH' };
        },
      };
    }
    if (u.endsWith('/api/v1/rpc/test_acp_engine')) {
      return {
        ok: true,
        status: 200,
        headers: { get: () => 'application/json' },
        async json() {
          return { ok: true, command: 'claude', latencyMs: 12 };
        },
      };
    }
    throw new Error(`unexpected ${u}`);
  };

  const transport = createDaemonHttpWsTransport({
    baseUrl: 'http://127.0.0.1:7890',
    fetchImpl,
    WebSocketImpl: BlackHoleWebSocket,
    now: clock.now,
    randomJitter: () => 0,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
    setIntervalImpl: clock.setIntervalImpl,
    clearIntervalImpl: clock.clearIntervalImpl,
  });

  // P1-4: Black-holed socket recovers immediately after sleep_jump + 4s pong timeout
  const cp = transport.connect();
  await clock.flushMicrotasks();
  sockets[0].triggerOpen();
  await cp;

  await clock.jumpWallClockAndFireNextInterval(45_000);
  await clock.advance(4_000);
  assert.equal(sockets[0].closeCalled, true);
  assert.equal(transport.getConnectionState(), 'reconnecting');
  await clock.advance(500);
  assert.equal(sockets.length, 2, 'must open replacement socket even when old socket never fires onclose');

  // P1-5: disconnect() mid-handshake rejects pending connect() instead of hanging forever
  const pendingHandshake = transport.connect();
  transport.disconnect();
  await assert.rejects(
    () => pendingHandshake,
    (err) => err && err.name === 'AbortError',
  );

  // P1-6: Logical `{ ok: false, error }` without `result` throws immediately and is NOT retried
  const callsBeforeErr = fetchCalls;
  await assert.rejects(
    () => transport.call('workspace_write_file', { path: 'a.ts', content: 'x' }),
    /ERR_ETAG_MISMATCH/,
  );
  assert.equal(fetchCalls, callsBeforeErr + 1, 'logical envelope error must not be retried');

  // P1-6: Domain DTO containing `ok: true` + domain fields is NOT misidentified as an envelope
  const acpRes = await transport.call('test_acp_engine', { engineId: 'CLAUDE' });
  assert.deepEqual(acpRes, { ok: true, command: 'claude', latencyMs: 12 });

  // P2-3: subscribe/watchPty after destroy are no-ops
  transport.destroy();
  const noopSub = await transport.subscribe('acp:session_update', () => {});
  const noopPty = await transport.watchPty('t1:main', { onOutput: () => {} });
  assert.deepEqual(transport.getDiagnostics().activePtyWatches, []);
  noopSub();
  noopPty();

  // P1-7: Partial Tauri listener setup failure cleans up already-registered listeners
  let unlistenCount = 0;
  let listenCount = 0;
  const failingTauri = createTauriInProcessTransport({
    isTauriRuntime: () => true,
    tauriListen: async () => {
      listenCount += 1;
      if (listenCount === 2) throw new Error('second listen failed');
      return () => {
        unlistenCount += 1;
      };
    },
  });
  await assert.rejects(
    () => failingTauri.watchPty('t1:main', { onOutput: () => {} }),
    /second listen failed/,
  );
  assert.equal(unlistenCount, 1, 'first registered listener must be cleaned up on partial setup failure');

  // P1-8 & P2-2: URL CRLF/empty-host rejection & tray_update_summary runningCount fallback
  const webBridge = createHostShellBridge({ isDesktopHost: () => false });
  await assert.rejects(() => webBridge.openExternalUrl('https://'), /仅支持打开/);
  await assert.rejects(() => webBridge.openExternalUrl('https://example.com\nfoo'), /仅支持打开/);
  const traySnap = await webBridge.invokeHost('tray_update_summary', {
    runningCount: 3,
    pendingApprovalCount: 1,
    items: [],
  });
  assert.equal(traySnap.runningCount, 3);
  assert.equal(traySnap.pendingApprovalCount, 1);
});

test('Round 2 P1 regressions: disjoint >60-msg replay_gap ordering, fetchWsTicket mid-flight cancel/microtask race, Desktop Markdown sanitization, and loadFailed non-prune', async () => {
  // R2 P1-1: Disjoint replay_gap on an already-hydrated thread replaces with authoritative tail instead of inverting old history after tail
  const preGap = [
    { id: 'm1', type: 'user', time: '09:00', text: 'old 1' },
    { id: 'm10', type: 'assistant', engine: 'AGY', time: '09:05', text: 'old 10' },
  ];
  const postGapTail = [
    { id: 'm16', type: 'user', time: '10:00', text: 'new 16' },
    { id: 'm75', type: 'assistant', engine: 'AGY', time: '10:30', text: 'new 75' },
  ];
  assert.equal(hasStreamOverlap(postGapTail, preGap), false);
  const replaced = mergeHydratedThreadStream(postGapTail, preGap, { currentWasHydrated: true });
  assert.deepEqual(
    replaced.map((m) => m.id),
    ['m16', 'm75'],
  );

  // R2 P1-4: loadFailed stops blocking hydration UI while STILL preventing auto-prune of real threads
  const failedMeta = { hasMore: false, oldestSeq: null, totalCount: 0, loading: false, loadFailed: true };
  assert.equal(
    isConfirmedEmptyThread(makeSampleThread({ id: 'chat-real', acpSessionId: null, stream: [] }), failedMeta, new Set()),
    false,
  );

  // R2 P1-2a: disconnect() during pending fetchWsTicket rejects connect() with AbortError (never falsely resolves)
  const clock = createFakeScheduler(400_000);
  let wsConstructed = 0;
  class CountingWs {
    constructor() {
      wsConstructed += 1;
      this.readyState = 0;
      this.onopen = null;
      this.onmessage = null;
      this.onerror = null;
      this.onclose = null;
    }
    send() {}
    close() {
      this.readyState = 3;
    }
  }
  const hangingFetch = (_url, init) =>
    new Promise((_resolve, reject) => {
      init?.signal?.addEventListener('abort', () => {
        const err = new Error('aborted');
        err.name = 'AbortError';
        reject(err);
      });
    });

  const t1 = createDaemonHttpWsTransport({
    baseUrl: 'http://127.0.0.1:7890',
    fetchImpl: hangingFetch,
    WebSocketImpl: CountingWs,
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
    setIntervalImpl: clock.setIntervalImpl,
    clearIntervalImpl: clock.clearIntervalImpl,
  });
  const p1 = t1.connect();
  t1.disconnect();
  await assert.rejects(
    () => p1,
    (err) => err && err.name === 'AbortError',
  );
  assert.equal(wsConstructed, 0);
  t1.destroy();

  // R2 P1-2b: destroy() in microtask immediately after res.json() resolves must NOT open a WebSocket or leak connectTimer
  let resolveJson;
  const racingFetch = async () => ({
    ok: true,
    status: 200,
    headers: { get: () => 'application/json' },
    json: () =>
      new Promise((resolve) => {
        resolveJson = resolve;
      }),
  });
  const t2 = createDaemonHttpWsTransport({
    baseUrl: 'http://127.0.0.1:7890',
    fetchImpl: racingFetch,
    WebSocketImpl: CountingWs,
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
    setIntervalImpl: clock.setIntervalImpl,
    clearIntervalImpl: clock.clearIntervalImpl,
  });
  const p2 = t2.connect();
  await clock.flushMicrotasks();
  resolveJson({ ticket: 'kwt_race' });
  t2.destroy();
  await assert.rejects(
    () => p2,
    (err) => err && err.name === 'AbortError',
  );
  assert.equal(wsConstructed, 0, 'destroyed transport must never construct WebSocket after ticket resolves');
  assert.equal(clock.pendingTimers().length, 0, 'destroyed transport must leave zero pending timers');

  // R2 P1-3: Desktop notifications & dock badge sanitize Markdown and clamp counts even via invokeHost
  const nativeCalls = [];
  const desktopBridge = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: async (cmd, args) => {
      nativeCalls.push({ cmd, args });
      return { sent: true, skippedFocused: false, backend: 'macos', detail: null };
    },
  });
  await desktopBridge.invokeHost('desktop_send_notification', {
    title: '**Build Ready**',
    body: '### Done\n`pnpm build` passed',
  });
  await desktopBridge.invokeHost('tray_notify_thread_event', {
    threadId: 't-1',
    title: 'Approval',
    body: 'Run `rm -rf` **now**',
    onlyWhenUnfocused: true,
  });
  await desktopBridge.invokeHost('desktop_set_dock_badge', { count: -3.7 });

  assert.equal(nativeCalls[0].cmd, 'desktop_send_notification');
  assert.equal(nativeCalls[0].args.title.includes('**'), false);
  assert.equal(nativeCalls[0].args.body.includes('###'), false);
  assert.equal(nativeCalls[1].cmd, 'tray_notify_thread_event');
  assert.equal(nativeCalls[1].args.body.includes('**'), false);
  assert.equal(nativeCalls[2].cmd, 'desktop_set_dock_badge');
  assert.equal(nativeCalls[2].args.count, 0);

  // Verify ipc.ts calls typed HostShellBridge methods directly
  const ipcSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/lib/ipc.ts'), 'utf8');
  assert.ok(ipcSrc.includes('getHostShellBridge().sendDesktopNotification('));
  assert.ok(ipcSrc.includes('getHostShellBridge().trayNotifyThreadEvent('));
  assert.ok(ipcSrc.includes('getHostShellBridge().setDockBadge('));
  assert.ok(ipcSrc.includes('getHostShellBridge().openArtifactInBrowser('));
});
