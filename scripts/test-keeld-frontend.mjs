/**
 * Phase 2 M2-B Frontend `keeld` Transport, DrainMode UX & Escape Hatch Test Suite.
 *
 * Covers:
 * 1. `mode: "daemon"` auto-activation of `daemonHttpWsTransport`, HTTP Bearer / WS ticket
 *    handshake, and zero-drop `"host:daemon_state_changed"` hot-swap across new pid/wsUrl/authToken
 *    preserving all active `subscribe` & `watchPty` listeners (plus host-only event isolation).
 * 2. Seamless zero-error fallback to `tauriInProcessTransport` when `mode: "embedded"`,
 *    `host_daemon_ensure` fails/unavailable, or in non-desktop browser mode.
 * 3. `draining: true` snapshot derivation, calm banner visibility rules, `hostDaemonDrainRestart(true)`
 *    trigger contract, and `ReplayGap` lightweight re-hydration (`loadThreadStream` + `getPendingApprovals`).
 * 4. Static red-line guards: `HOST_ONLY_COMMANDS <= 26`, zero `ipc.saveThread(` in `src/`,
 *    5 flat Settings tabs, escape hatch wiring, zero decorative Emoji, zero `kubai-icons`,
 *    and zero idle `infinite` CSS animations.
 */

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  HOST_ONLY_COMMANDS,
  HOST_ONLY_COMMAND_LIST,
  MAX_HOST_ONLY_COMMANDS,
  createHostShellBridge,
} from '../src/lib/transport/hostCapabilities.ts';
import { createTauriInProcessTransport } from '../src/lib/transport/tauriInProcessTransport.ts';
import { createDaemonHttpWsTransport } from '../src/lib/transport/daemonHttpWsTransport.ts';
import {
  HOST_DAEMON_STATE_CHANGED_EVENT,
  buildDaemonEndpointKey,
  createDaemonRuntime,
  isActivatableDaemonStatus,
  isHostOnlyEvent,
  normalizeHostDaemonStatus,
} from '../src/lib/transport/daemonRuntime.ts';
import {
  deriveDaemonBannerView,
  formatDaemonRuntimeSummary,
  mergeHydratedPendingApprovals,
} from '../src/lib/daemonUiModel.ts';
import { runContractCheck } from './check-control-plane-contract.mjs';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function readRepoFile(relPath) {
  return fs.readFileSync(path.join(REPO_ROOT, relPath), 'utf8');
}

function createFakeScheduler(initialNow = 10_000_000) {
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
    for (let i = 0; i < 32; i += 1) {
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

  return {
    now: () => currentNow,
    setTimeoutImpl,
    clearTimeoutImpl,
    setIntervalImpl,
    clearIntervalImpl,
    flushMicrotasks,
    advance,
  };
}

class MockWebSocket {
  static instances = [];

  constructor(url) {
    this.url = url;
    this.readyState = 0;
    this.sent = [];
    this.closed = false;
    this.closeCalls = [];
    this.onopen = null;
    this.onmessage = null;
    this.onerror = null;
    this.onclose = null;
    MockWebSocket.instances.push(this);
  }

  send(data) {
    this.sent.push(JSON.parse(data));
  }

  close(code = 1000, reason = '') {
    this.closed = true;
    this.readyState = 3;
    this.closeCalls.push({ code, reason });
    this.onclose?.({ code, reason });
  }

  emitOpen() {
    this.readyState = 1;
    this.onopen?.({});
  }

  emitFrame(frame) {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }

  emitClose(code = 1006, reason = 'network_drop') {
    this.readyState = 3;
    this.onclose?.({ code, reason });
  }
}

function createFakeTauriBus() {
  const listeners = new Map();
  const invokeCalls = [];

  const tauriListen = async (event, handler) => {
    let set = listeners.get(event);
    if (!set) {
      set = new Set();
      listeners.set(event, set);
    }
    set.add(handler);
    return () => {
      set.delete(handler);
      if (set.size === 0) listeners.delete(event);
    };
  };

  const emit = (event, payload) => {
    const set = listeners.get(event);
    if (!set) return;
    for (const fn of Array.from(set)) {
      fn({ payload });
    }
  };

  const listenerCount = (event) => listeners.get(event)?.size ?? 0;

  return { tauriListen, emit, listenerCount, invokeCalls };
}

function makeDaemonStatus(overrides = {}) {
  return {
    mode: 'daemon',
    running: true,
    pid: 1001,
    version: '0.4.28',
    protocolVersion: 1,
    httpBaseUrl: 'http://127.0.0.1:7891',
    wsUrl: 'ws://127.0.0.1:7891/api/v1/ws',
    authToken: 'tok_v1_secret',
    draining: false,
    pendingUpgradeVersion: null,
    activeTurns: 0,
    activePtys: 0,
    latestSeq: 12,
    socketPath: '/tmp/keeld.sock',
    ...overrides,
  };
}

/* ── 1. Daemon activation, DrainMode in-place update & seamless hot-swap ── */

test('daemonRuntime activates daemonHttpWsTransport, updates DrainMode in-place, and hot-swaps preserving subscribe + watchPty', async () => {
  MockWebSocket.instances = [];
  const clock = createFakeScheduler();
  const tauriBus = createFakeTauriBus();
  const fetchRequests = [];
  const hostCalls = [];
  let ticketCounter = 0;

  const fetchImpl = async (url, init = {}) => {
    const urlStr = String(url);
    fetchRequests.push({ url: urlStr, init });
    if (urlStr.endsWith('/api/v1/ws-ticket')) {
      ticketCounter += 1;
      const auth = init.headers?.Authorization ?? '';
      return {
        ok: true,
        status: 200,
        headers: { get: () => 'application/json' },
        json: async () => ({ ticket: `kwt_${ticketCounter}_${auth.slice(-6)}` }),
      };
    }
    if (urlStr.includes('/api/v1/rpc/')) {
      const method = urlStr.split('/api/v1/rpc/')[1];
      return {
        ok: true,
        status: 200,
        headers: { get: () => 'application/json' },
        json: async () => ({
          ok: true,
          result: {
            method,
            base: urlStr.split('/api/v1/rpc/')[0],
            auth: init.headers?.Authorization ?? null,
          },
        }),
      };
    }
    throw new Error(`Unexpected fetch URL: ${urlStr}`);
  };

  const fallbackTransport = createTauriInProcessTransport({
    isTauriRuntime: () => true,
    tauriInvoke: async (cmd, args) => {
      tauriBus.invokeCalls.push({ cmd, args });
      return { via: 'tauri', cmd };
    },
    tauriListen: tauriBus.tauriListen,
  });

  const v1Status = makeDaemonStatus();
  const hostBridge = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: async (cmd, args) => {
      hostCalls.push({ cmd, args });
      if (cmd === 'host_daemon_ensure' || cmd === 'host_daemon_status') {
        return v1Status;
      }
      if (cmd === 'host_daemon_drain_restart') {
        return makeDaemonStatus({
          draining: true,
          pendingUpgradeVersion: '0.4.29',
          activeTurns: args?.force ? 0 : 2,
        });
      }
      if (cmd === 'host_daemon_stop') {
        return undefined;
      }
      throw new Error(`Unexpected host command: ${cmd}`);
    },
  });

  const runtime = createDaemonRuntime({
    fallbackTransport,
    getHostBridge: () => hostBridge,
    createDaemonTransport: (opts) =>
      createDaemonHttpWsTransport({
        ...opts,
        fetchImpl,
        WebSocketImpl: MockWebSocket,
        now: clock.now,
        randomJitter: () => 0,
        setTimeoutImpl: clock.setTimeoutImpl,
        clearTimeoutImpl: clock.clearTimeoutImpl,
        setIntervalImpl: clock.setIntervalImpl,
        clearIntervalImpl: clock.clearIntervalImpl,
      }),
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
  });

  // Register listeners BEFORE initialize() to verify pre-activation subscriptions rebind cleanly
  const receivedControlEvents = [];
  const receivedHostTrayEvents = [];
  const receivedPtyOutputs = [];
  const receivedReplayGaps = [];
  const snapshotHistory = [];

  const unSnap = runtime.subscribeSnapshot(() => {
    snapshotHistory.push(runtime.getSnapshot());
  });
  const unControl = await runtime.transport.subscribe('acp:session_update', (ev) => {
    receivedControlEvents.push(ev);
  });
  const unTray = await runtime.transport.subscribe('tray:focus_thread', (ev) => {
    receivedHostTrayEvents.push(ev);
  });
  const unPty = await runtime.transport.watchPty('pty-main', {
    onOutput: (data) => receivedPtyOutputs.push(data),
  });
  const unReplayGap = runtime.transport.onReplayGap((ev) => {
    receivedReplayGaps.push(ev);
  });

  // Activate daemon mode via host_daemon_ensure()
  const snap1 = await runtime.initialize();
  await clock.flushMicrotasks();

  assert.equal(snap1.initialized, true);
  assert.equal(snap1.mode, 'daemon');
  assert.equal(snap1.activeTransportKind, 'daemon-http-ws');
  assert.equal(runtime.transport.kind, 'daemon-http-ws');
  assert.equal(hostCalls[0].cmd, 'host_daemon_ensure');
  // Control-plane listener must have been detached from Tauri bus to prevent double delivery
  assert.equal(tauriBus.listenerCount('acp:session_update'), 0);
  // Host-only tray listener stays bound on native Tauri bus
  assert.equal(tauriBus.listenerCount('tray:focus_thread'), 1);

  // Verify HTTP RPC goes to daemon v1 with Bearer token and credentials='omit'
  const rpcRes1 = await runtime.transport.call('list_threads', { limit: 10 });
  assert.equal(rpcRes1.base, 'http://127.0.0.1:7891');
  assert.equal(rpcRes1.auth, 'Bearer tok_v1_secret');
  const rpcFetch1 = fetchRequests.find((r) => r.url.includes('/api/v1/rpc/list_threads'));
  assert.equal(rpcFetch1.init.credentials, 'omit');

  // Public snapshot MUST redact authToken (P1-4)
  assert.equal(snap1.daemonStatus?.authToken, null);
  assert.equal(runtime.getSnapshot().daemonStatus?.authToken, null);

  // Open WS #1 and verify control + PTY + host events
  assert.equal(MockWebSocket.instances.length, 1);
  const ws1 = MockWebSocket.instances[0];
  assert.match(ws1.url, /^ws:\/\/127\.0\.0\.1:7891\/api\/v1\/ws\?ticket=kwt_1_/);
  ws1.emitOpen();
  ws1.emitFrame({ type: 'hello', protocolVersion: 1, latestSeq: 12, pendingApprovals: [] });
  assert.equal(runtime.getSnapshot().connectionState, 'connected');
  assert.equal(runtime.getSnapshot().reconnecting, false);
  assert.deepEqual(
    ws1.sent.find((m) => m.type === 'pty.watch'),
    { type: 'pty.watch', sessionKey: 'pty-main', watch: true },
  );

  ws1.emitFrame({
    type: 'event',
    seq: 13,
    event: 'acp:session_update',
    payload: { chunk: 'from-v1' },
  });
  ws1.emitFrame({ type: 'pty_output', sessionKey: 'pty-main', data: 'line-v1\n' });
  tauriBus.emit('tray:focus_thread', { threadId: 'thread-42' });

  assert.deepEqual(receivedControlEvents, [{ chunk: 'from-v1' }]);
  assert.deepEqual(receivedPtyOutputs, ['line-v1\n']);
  assert.deepEqual(receivedHostTrayEvents, [{ threadId: 'thread-42' }]);

  // Same PID entering DrainMode -> must NOT rebuild WebSocket connection
  tauriBus.emit(
    HOST_DAEMON_STATE_CHANGED_EVENT,
    makeDaemonStatus({
      draining: true,
      pendingUpgradeVersion: '0.4.29',
      activeTurns: 2,
      activePtys: 1,
    }),
  );
  await clock.flushMicrotasks();

  assert.equal(MockWebSocket.instances.length, 1, 'DrainMode flag update must keep existing WS open');
  assert.equal(ws1.closed, false);
  const drainSnap = runtime.getSnapshot();
  assert.equal(drainSnap.draining, true);
  assert.equal(drainSnap.pendingUpgradeVersion, '0.4.29');
  assert.equal(drainSnap.activeTurns, 2);
  assert.equal(drainSnap.activePtys, 1);

  // Hot-swap to new keeld PID / port / authToken after draining completes
  const v2Status = makeDaemonStatus({
    pid: 2002,
    version: '0.4.29',
    httpBaseUrl: 'http://127.0.0.1:7892',
    wsUrl: 'ws://127.0.0.1:7892/api/v1/ws',
    authToken: 'tok_v2_fresh',
    draining: false,
    pendingUpgradeVersion: null,
    activeTurns: 0,
    activePtys: 1,
    latestSeq: 3,
  });
  tauriBus.emit(HOST_DAEMON_STATE_CHANGED_EVENT, v2Status);
  await clock.flushMicrotasks();

  // Old WS destroyed, new WS immediately opened to new endpoint in < 1s
  assert.equal(ws1.closed, true);
  assert.equal(MockWebSocket.instances.length, 2);
  const ws2 = MockWebSocket.instances[1];
  assert.match(ws2.url, /^ws:\/\/127\.0\.0\.1:7892\/api\/v1\/ws\?ticket=kwt_2_/);
  ws2.emitOpen();
  ws2.emitFrame({ type: 'hello', protocolVersion: 1, latestSeq: 3, pendingApprovals: [] });

  // Verify hot-swap emitted a targeted ReplayGap for lightweight re-hydration
  assert.equal(receivedReplayGaps.length, 1);
  assert.equal(receivedReplayGaps[0].reason, 'daemon_hot_swap');
  assert.equal(receivedReplayGaps[0].latestSeq, 3);

  // Existing subscribe + watchPty listeners receive new daemon frames without re-registering
  assert.deepEqual(
    ws2.sent.find((m) => m.type === 'pty.watch'),
    { type: 'pty.watch', sessionKey: 'pty-main', watch: true },
  );
  ws2.emitFrame({
    type: 'event',
    seq: 4,
    event: 'acp:session_update',
    payload: { chunk: 'from-v2' },
  });
  ws2.emitFrame({ type: 'pty_output', sessionKey: 'pty-main', data: 'line-v2\n' });

  assert.deepEqual(receivedControlEvents, [{ chunk: 'from-v1' }, { chunk: 'from-v2' }]);
  assert.deepEqual(receivedPtyOutputs, ['line-v1\n', 'line-v2\n']);

  // RPC now routes to new daemon v2 with fresh token
  const rpcRes2 = await runtime.transport.call('bootstrap_state');
  assert.equal(rpcRes2.base, 'http://127.0.0.1:7892');
  assert.equal(rpcRes2.auth, 'Bearer tok_v2_fresh');

  const postSwapSnap = runtime.getSnapshot();
  assert.equal(postSwapSnap.draining, false);
  assert.equal(postSwapSnap.daemonStatus?.pid, 2002);
  assert.equal(postSwapSnap.connectionState, 'connected');
  assert.ok(snapshotHistory.length >= 3);

  // Trigger force drain restart via runtime helper and verify args contract `{ force: true }` + redacted return
  const drainRes = await runtime.requestDrainRestart(true);
  assert.equal(drainRes.authToken, null);
  const restartCall = hostCalls.find((c) => c.cmd === 'host_daemon_drain_restart');
  assert.deepEqual(restartCall, { cmd: 'host_daemon_drain_restart', args: { force: true } });

  unControl();
  unTray();
  unPty();
  unReplayGap();
  unSnap();
  runtime.destroy();
});

/* ── 2. Embedded mode & unavailable host_daemon_ensure graceful fallback ── */

test('daemonRuntime falls back cleanly to tauriInProcessTransport when embedded, failing, or non-desktop', async () => {
  MockWebSocket.instances = [];
  const clock = createFakeScheduler();
  const tauriBus = createFakeTauriBus();

  const fallbackTransport = createTauriInProcessTransport({
    isTauriRuntime: () => true,
    tauriInvoke: async (cmd, args) => {
      tauriBus.invokeCalls.push({ cmd, args });
      return { embedded: true, cmd };
    },
    tauriListen: tauriBus.tauriListen,
  });

  // Case A: host_daemon_ensure returns mode: "embedded"
  const embeddedBridge = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: async (cmd) => {
      if (cmd === 'host_daemon_ensure') {
        return makeDaemonStatus({
          mode: 'embedded',
          running: false,
          pid: null,
          httpBaseUrl: null,
          wsUrl: null,
          authToken: null,
        });
      }
      throw new Error(`Unexpected command ${cmd}`);
    },
  });

  const rtEmbedded = createDaemonRuntime({
    fallbackTransport,
    getHostBridge: () => embeddedBridge,
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
  });

  const snapEmbedded = await rtEmbedded.initialize();
  assert.equal(snapEmbedded.initialized, true);
  assert.equal(snapEmbedded.mode, 'embedded');
  assert.equal(snapEmbedded.activeTransportKind, 'tauri-in-process');
  assert.equal(snapEmbedded.reconnecting, false);
  assert.equal(snapEmbedded.connectionState, 'connected');
  assert.equal(MockWebSocket.instances.length, 0);

  const embeddedEvents = [];
  const unEmb = await rtEmbedded.transport.subscribe('acp:turn_started', (ev) => {
    embeddedEvents.push(ev);
  });
  tauriBus.emit('acp:turn_started', { threadId: 't-emb' });
  assert.deepEqual(embeddedEvents, [{ threadId: 't-emb' }]);
  const rpcEmb = await rtEmbedded.transport.call('bootstrap_state');
  assert.equal(rpcEmb.embedded, true);
  unEmb();
  rtEmbedded.destroy();

  // Case B: host_daemon_ensure rejects (older backend / mock test runtime) -> zero-error degrade
  const failingBridge = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: async () => {
      throw new Error('command host_daemon_ensure not found');
    },
  });

  const rtFailing = createDaemonRuntime({
    fallbackTransport,
    getHostBridge: () => failingBridge,
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
  });

  const snapFail = await rtFailing.initialize();
  assert.equal(snapFail.initialized, true);
  assert.equal(snapFail.mode, 'embedded');
  assert.equal(snapFail.activeTransportKind, 'tauri-in-process');
  assert.equal(snapFail.reconnecting, false);
  assert.equal(deriveDaemonBannerView(snapFail).visible, false);
  assert.match(snapFail.lastError ?? '', /host_daemon_ensure/);
  rtFailing.destroy();

  // Case C: Non-desktop Web runtime skips host_daemon_ensure completely
  let ensureCalledInWeb = false;
  const webBridge = createHostShellBridge({
    isDesktopHost: () => false,
    tauriInvoke: async () => {
      ensureCalledInWeb = true;
      return makeDaemonStatus();
    },
  });
  const rtWeb = createDaemonRuntime({
    fallbackTransport: createTauriInProcessTransport({ isTauriRuntime: () => false }),
    getHostBridge: () => webBridge,
  });
  const snapWeb = await rtWeb.initialize();
  assert.equal(ensureCalledInWeb, false);
  assert.equal(snapWeb.mode, 'embedded');
  assert.equal(deriveDaemonBannerView(snapWeb).visible, false);
  rtWeb.destroy();
});

test('daemonRuntime transitions back to tauriInProcessTransport when daemon switches to embedded mode', async () => {
  MockWebSocket.instances = [];
  const clock = createFakeScheduler();
  const tauriBus = createFakeTauriBus();

  const fallbackTransport = createTauriInProcessTransport({
    isTauriRuntime: () => true,
    tauriInvoke: async (cmd) => ({ via: 'embedded', cmd }),
    tauriListen: tauriBus.tauriListen,
  });
  const hostBridge = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: async () => makeDaemonStatus(),
  });
  const fetchImpl = async () => ({
    ok: true,
    status: 200,
    headers: { get: () => 'application/json' },
    json: async () => ({ ticket: 'kwt_downgrade_1' }),
  });

  const runtime = createDaemonRuntime({
    fallbackTransport,
    getHostBridge: () => hostBridge,
    createDaemonTransport: (opts) =>
      createDaemonHttpWsTransport({
        ...opts,
        fetchImpl,
        WebSocketImpl: MockWebSocket,
        now: clock.now,
        setTimeoutImpl: clock.setTimeoutImpl,
        clearTimeoutImpl: clock.clearTimeoutImpl,
        setIntervalImpl: clock.setIntervalImpl,
        clearIntervalImpl: clock.clearIntervalImpl,
      }),
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
  });

  const received = [];
  const unsub = await runtime.transport.subscribe('todo:updated', (ev) => received.push(ev));
  await runtime.initialize();
  await clock.flushMicrotasks();
  assert.equal(runtime.transport.kind, 'daemon-http-ws');
  const ws = MockWebSocket.instances[0];
  ws.emitOpen();

  // Switch back to embedded via host:daemon_state_changed
  tauriBus.emit(
    HOST_DAEMON_STATE_CHANGED_EVENT,
    makeDaemonStatus({
      mode: 'embedded',
      running: false,
      pid: null,
      httpBaseUrl: null,
      wsUrl: null,
      authToken: null,
    }),
  );
  await clock.flushMicrotasks();

  assert.equal(ws.closed, true);
  assert.equal(runtime.transport.kind, 'tauri-in-process');
  assert.equal(runtime.getSnapshot().mode, 'embedded');
  tauriBus.emit('todo:updated', { seq: 99 });
  assert.deepEqual(received, [{ seq: 99 }]);

  unsub();
  runtime.destroy();
});

test('daemonRuntime rapid consecutive hot-swaps supersede stale daemon cleanly without leaks', async () => {
  MockWebSocket.instances = [];
  const clock = createFakeScheduler();
  const tauriBus = createFakeTauriBus();
  let ticketSeq = 0;

  const fallbackTransport = createTauriInProcessTransport({
    isTauriRuntime: () => true,
    tauriInvoke: async () => ({}),
    tauriListen: tauriBus.tauriListen,
  });
  const hostBridge = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: async () => makeDaemonStatus({ pid: 3001, httpBaseUrl: 'http://127.0.0.1:7901', wsUrl: 'ws://127.0.0.1:7901/api/v1/ws', authToken: 'tok_3001' }),
  });

  const fetchImpl = async () => {
    ticketSeq += 1;
    return {
      ok: true,
      status: 200,
      headers: { get: () => 'application/json' },
      json: async () => ({ ticket: `kwt_race_${ticketSeq}` }),
    };
  };

  const runtime = createDaemonRuntime({
    fallbackTransport,
    getHostBridge: () => hostBridge,
    createDaemonTransport: (opts) =>
      createDaemonHttpWsTransport({
        ...opts,
        fetchImpl,
        WebSocketImpl: MockWebSocket,
        now: clock.now,
        setTimeoutImpl: clock.setTimeoutImpl,
        clearTimeoutImpl: clock.clearTimeoutImpl,
        setIntervalImpl: clock.setIntervalImpl,
        clearIntervalImpl: clock.clearIntervalImpl,
      }),
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
  });

  const received = [];
  const unsub = await runtime.transport.subscribe('acp:session_update', (ev) => received.push(ev));

  await runtime.initialize();
  await clock.flushMicrotasks();
  assert.equal(MockWebSocket.instances.length, 1);
  MockWebSocket.instances[0].emitOpen();

  // Rapidly fire two consecutive hot-swaps (3002 -> 3003) before 3002 finishes opening
  tauriBus.emit(
    HOST_DAEMON_STATE_CHANGED_EVENT,
    makeDaemonStatus({
      pid: 3002,
      httpBaseUrl: 'http://127.0.0.1:7902',
      wsUrl: 'ws://127.0.0.1:7902/api/v1/ws',
      authToken: 'tok_3002',
    }),
  );
  tauriBus.emit(
    HOST_DAEMON_STATE_CHANGED_EVENT,
    makeDaemonStatus({
      pid: 3003,
      httpBaseUrl: 'http://127.0.0.1:7903',
      wsUrl: 'ws://127.0.0.1:7903/api/v1/ws',
      authToken: 'tok_3003',
    }),
  );
  await clock.flushMicrotasks();

  assert.equal(runtime.getSnapshot().daemonStatus?.pid, 3003);
  const latestWs = MockWebSocket.instances[MockWebSocket.instances.length - 1];
  assert.match(latestWs.url, /^ws:\/\/127\.0\.0\.1:7903\/api\/v1\/ws\?/);
  for (let i = 0; i < MockWebSocket.instances.length - 1; i += 1) {
    assert.equal(MockWebSocket.instances[i].closed, true, `Superseded WS #${i} must be closed`);
  }

  latestWs.emitOpen();
  latestWs.emitFrame({ type: 'hello', protocolVersion: 1, latestSeq: 1, pendingApprovals: [] });
  latestWs.emitFrame({
    type: 'event',
    seq: 2,
    event: 'acp:session_update',
    payload: { ok: 3003 },
  });
  assert.deepEqual(received, [{ ok: 3003 }]);

  unsub();
  runtime.destroy();
});

/* ── 2b. R1 P0/P1 Regression Guards ── */

test('R1 P0-1 & P1-4: non-loopback / mismatched / malformed daemon URLs are rejected without dirty state or unhandled rejection, and authToken is redacted', async () => {
  MockWebSocket.instances = [];
  const clock = createFakeScheduler();
  const tauriBus = createFakeTauriBus();
  let fetchCalled = false;

  const fallbackTransport = createTauriInProcessTransport({
    isTauriRuntime: () => true,
    tauriInvoke: async () => ({ embedded: true }),
    tauriListen: tauriBus.tauriListen,
  });
  const hostBridge = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: async () =>
      makeDaemonStatus({
        httpBaseUrl: 'http://127.0.0.1@evil.example:7891',
        wsUrl: 'ws://evil.example:7891/api/v1/ws',
        authToken: 'secret_should_never_leak',
      }),
  });

  const runtime = createDaemonRuntime({
    fallbackTransport,
    getHostBridge: () => hostBridge,
    createDaemonTransport: (opts) =>
      createDaemonHttpWsTransport({
        ...opts,
        fetchImpl: async () => {
          fetchCalled = true;
          throw new Error('should not fetch');
        },
        WebSocketImpl: MockWebSocket,
        now: clock.now,
        setTimeoutImpl: clock.setTimeoutImpl,
        clearTimeoutImpl: clock.clearTimeoutImpl,
      }),
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
  });

  const snap = await runtime.initialize();
  assert.equal(snap.mode, 'embedded', 'malformed URL must NOT flip snapshot to daemon mode');
  assert.equal(snap.activeTransportKind, 'tauri-in-process');
  assert.equal(snap.daemonStatus, null);
  assert.equal(fetchCalled, false);
  assert.equal(MockWebSocket.instances.length, 0);
  assert.match(snap.lastError ?? '', /credentials|loopback/i);

  // Also test mismatched wsUrl host:port pushed via host:daemon_state_changed -> zero unhandled rejection
  tauriBus.emit(
    HOST_DAEMON_STATE_CHANGED_EVENT,
    makeDaemonStatus({
      httpBaseUrl: 'http://127.0.0.1:7891',
      wsUrl: 'ws://127.0.0.1:9999/api/v1/ws',
      authToken: 'tok_mismatch',
    }),
  );
  await clock.flushMicrotasks();
  assert.equal(runtime.getSnapshot().mode, 'embedded');
  assert.match(runtime.getSnapshot().lastError ?? '', /host:port/i);
  assert.equal(MockWebSocket.instances.length, 0);

  // Valid loopback URL activates cleanly while keeping snapshot.daemonStatus.authToken redacted
  tauriBus.emit(
    HOST_DAEMON_STATE_CHANGED_EVENT,
    makeDaemonStatus({
      pid: 4100,
      httpBaseUrl: 'http://127.0.0.1:7895',
      wsUrl: 'ws://127.0.0.1:7895/api/v1/ws',
      authToken: 'tok_super_secret',
    }),
  );
  await clock.flushMicrotasks();
  assert.equal(runtime.getSnapshot().mode, 'daemon');
  assert.equal(runtime.getSnapshot().daemonStatus?.pid, 4100);
  assert.equal(runtime.getSnapshot().daemonStatus?.authToken, null);
  runtime.destroy();
});

test('R1 P0-3: transient {mode: daemon, running: false} outage preserves reconnect pill and triggers daemon_hot_swap on recovery', async () => {
  MockWebSocket.instances = [];
  const clock = createFakeScheduler();
  const tauriBus = createFakeTauriBus();
  let ticketSeq = 0;

  const fallbackTransport = createTauriInProcessTransport({
    isTauriRuntime: () => true,
    tauriInvoke: async () => {
      throw new Error('must not call embedded fallback during daemon outage');
    },
    tauriListen: tauriBus.tauriListen,
  });
  const hostBridge = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: async () => makeDaemonStatus({ pid: 5001 }),
  });

  const runtime = createDaemonRuntime({
    fallbackTransport,
    getHostBridge: () => hostBridge,
    createDaemonTransport: (opts) =>
      createDaemonHttpWsTransport({
        ...opts,
        fetchImpl: async () => {
          ticketSeq += 1;
          return {
            ok: true,
            status: 200,
            headers: { get: () => 'application/json' },
            json: async () => ({ ticket: `kwt_outage_${ticketSeq}` }),
          };
        },
        WebSocketImpl: MockWebSocket,
        now: clock.now,
        setTimeoutImpl: clock.setTimeoutImpl,
        clearTimeoutImpl: clock.clearTimeoutImpl,
        setIntervalImpl: clock.setIntervalImpl,
        clearIntervalImpl: clock.clearIntervalImpl,
      }),
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
  });

  const replayGaps = [];
  const events = [];
  const unGap = runtime.transport.onReplayGap((ev) => replayGaps.push(ev));
  const unEv = await runtime.transport.subscribe('acp:session_update', (ev) => events.push(ev));

  await runtime.initialize();
  await clock.flushMicrotasks();
  MockWebSocket.instances[0].emitOpen();
  assert.equal(runtime.getSnapshot().connectionState, 'connected');
  assert.equal(deriveDaemonBannerView(runtime.getSnapshot()).visible, false);

  // Transient restart gap: mode='daemon', running=false
  tauriBus.emit(
    HOST_DAEMON_STATE_CHANGED_EVENT,
    makeDaemonStatus({
      mode: 'daemon',
      running: false,
      pid: null,
      httpBaseUrl: null,
      wsUrl: null,
      authToken: null,
    }),
  );
  await clock.flushMicrotasks();

  const outageSnap = runtime.getSnapshot();
  assert.equal(outageSnap.mode, 'daemon');
  assert.equal(outageSnap.reconnecting, true);
  assert.equal(outageSnap.connectionState, 'reconnecting');
  const pill = deriveDaemonBannerView(outageSnap);
  assert.equal(pill.visible, true);
  assert.equal(pill.kind, 'reconnecting');
  assert.equal(pill.text, '正在重连本地引擎…');

  // RPC during transient outage fails fast without leaking into embedded fallback
  await assert.rejects(() => runtime.transport.call('list_threads'), /reconnecting/i);

  // New keeld PID comes online -> MUST still emit daemon_hot_swap ReplayGap
  tauriBus.emit(
    HOST_DAEMON_STATE_CHANGED_EVENT,
    makeDaemonStatus({
      pid: 5002,
      version: '0.4.29',
      httpBaseUrl: 'http://127.0.0.1:7899',
      wsUrl: 'ws://127.0.0.1:7899/api/v1/ws',
      authToken: 'tok_5002',
      latestSeq: 5,
    }),
  );
  await clock.flushMicrotasks();
  const ws2 = MockWebSocket.instances[1];
  ws2.emitOpen();
  ws2.emitFrame({ type: 'hello', protocolVersion: 1, latestSeq: 5, pendingApprovals: [] });
  ws2.emitFrame({ type: 'event', seq: 6, event: 'acp:session_update', payload: { recovered: true } });

  assert.equal(replayGaps.length, 1);
  assert.equal(replayGaps[0].reason, 'daemon_hot_swap');
  assert.deepEqual(events, [{ recovered: true }]);
  assert.equal(deriveDaemonBannerView(runtime.getSnapshot()).visible, false);

  unGap();
  unEv();
  runtime.destroy();
});

test('R1 P1-1, P1-2 & P1-5: early call awaits initialize, host event wins ensure race, normalize(null) safe, WS ctor throw reschedules', async () => {
  MockWebSocket.instances = [];
  const clock = createFakeScheduler();
  const tauriBus = createFakeTauriBus();
  let resolveEnsure = null;
  let rejectEnsure = null;

  const fallbackTransport = createTauriInProcessTransport({
    isTauriRuntime: () => true,
    tauriInvoke: async (cmd) => ({ via: 'tauri-fallback', cmd }),
    tauriListen: tauriBus.tauriListen,
  });

  // Deferred host_daemon_ensure to test early call awaiting + event-beats-ensure-failure race
  const hostBridge = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: (cmd) => {
      if (cmd === 'host_daemon_ensure') {
        return new Promise((res, rej) => {
          resolveEnsure = res;
          rejectEnsure = rej;
        });
      }
      throw new Error(`Unexpected ${cmd}`);
    },
  });

  const runtime = createDaemonRuntime({
    fallbackTransport,
    getHostBridge: () => hostBridge,
    createDaemonTransport: (opts) =>
      createDaemonHttpWsTransport({
        ...opts,
        fetchImpl: async (url) => {
          if (String(url).endsWith('/api/v1/ws-ticket')) {
            return {
              ok: true,
              status: 200,
              headers: { get: () => 'application/json' },
              json: async () => ({ ticket: 'kwt_race_win' }),
            };
          }
          return {
            ok: true,
            status: 200,
            headers: { get: () => 'application/json' },
            json: async () => ({ ok: true, result: { via: 'daemon-after-init' } }),
          };
        },
        WebSocketImpl: MockWebSocket,
        now: clock.now,
        setTimeoutImpl: clock.setTimeoutImpl,
        clearTimeoutImpl: clock.clearTimeoutImpl,
        setIntervalImpl: clock.setIntervalImpl,
        clearIntervalImpl: clock.clearIntervalImpl,
      }),
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
  });

  // Start initialize() and immediately fire an early RPC & subscription (simulating child useEffect)
  const initP = runtime.initialize();
  const earlyRpcP = runtime.transport.call('get_runtime_diagnostics');
  const earlySubEvents = [];
  const earlySubP = runtime.transport.subscribe('acp:turn_started', (ev) =>
    earlySubEvents.push(ev),
  );
  await clock.flushMicrotasks();

  // During in-flight initialize(), control event must NOT prematurely bind to Tauri fallback
  assert.equal(tauriBus.listenerCount('acp:turn_started'), 0);

  // Host pushes live daemon event BEFORE ensure finishes, and then ensure fails/times out
  tauriBus.emit(HOST_DAEMON_STATE_CHANGED_EVENT, makeDaemonStatus({ pid: 6001 }));
  await clock.flushMicrotasks();
  rejectEnsure(new Error('ensure timed out'));
  void resolveEnsure;

  const [finalSnap, earlyRpcRes, unEarlySub] = await Promise.all([
    initP,
    earlyRpcP,
    earlySubP,
  ]);
  // Fresh host event must NOT be clobbered by ensure catch branch
  assert.equal(finalSnap.mode, 'daemon');
  assert.equal(finalSnap.daemonStatus?.pid, 6001);
  assert.deepEqual(earlyRpcRes, { via: 'daemon-after-init' });

  // No spurious 'disconnected' pill flash before first WS opens (state is 'connecting')
  assert.equal(finalSnap.connectionState, 'connecting');
  assert.equal(deriveDaemonBannerView(finalSnap).visible, false);

  MockWebSocket.instances[0].emitOpen();
  MockWebSocket.instances[0].emitFrame({
    type: 'event',
    seq: 1,
    event: 'acp:turn_started',
    payload: { id: 'early-sub-ok' },
  });
  assert.deepEqual(earlySubEvents, [{ id: 'early-sub-ok' }]);
  unEarlySub();
  runtime.destroy();

  // P1-5: normalizeHostDaemonStatus(null/undefined) returns safe embedded default
  const nullNorm = normalizeHostDaemonStatus(null);
  assert.equal(nullNorm.mode, 'embedded');
  assert.equal(nullNorm.running, false);
  assert.equal(nullNorm.protocolVersion, 1);

  // P1-5: WebSocket constructor synchronous throw must schedule reconnect without leaking ticket
  let ctorAttempts = 0;
  class ThrowingOnceWs extends MockWebSocket {
    constructor(url) {
      ctorAttempts += 1;
      if (ctorAttempts === 1) {
        throw new Error(`SecurityError opening ${url}`);
      }
      super(url);
    }
  }
  const t = createDaemonHttpWsTransport({
    baseUrl: 'http://127.0.0.1:7897',
    token: 'tok_ws_ctor',
    fetchImpl: async () => ({
      ok: true,
      status: 200,
      headers: { get: () => 'application/json' },
      json: async () => ({ ticket: 'kwt_secret_ticket_123' }),
    }),
    WebSocketImpl: ThrowingOnceWs,
    now: clock.now,
    randomJitter: () => 0,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
    setIntervalImpl: clock.setIntervalImpl,
    clearIntervalImpl: clock.clearIntervalImpl,
  });
  await assert.rejects(() => t.connect(), (err) => {
    assert.equal(String(err.message).includes('kwt_secret_ticket_123'), false);
    return true;
  });
  assert.equal(t.getConnectionState(), 'reconnecting');
  await clock.advance(600);
  assert.equal(ctorAttempts, 2);
  t.destroy();
});

test('R2 P0-1 & P1-1: subscriptions during in-flight initialize after early daemon event stay live without duplicates, and transient startup outage recovers with hot-swap', async () => {
  MockWebSocket.instances = [];
  const clock = createFakeScheduler();
  const tauriBus = createFakeTauriBus();
  let ticketSeq = 0;
  let resolveEnsure = null;

  const fallbackTransport = createTauriInProcessTransport({
    isTauriRuntime: () => true,
    tauriInvoke: async () => ({}),
    tauriListen: tauriBus.tauriListen,
  });

  // Scenario A (R2 P0-1): host:daemon_state_changed activates daemon BEFORE host_daemon_ensure resolves,
  // while React mounts and registers subscribe + watchPty during that exact window.
  const hostBridgeA = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: (cmd) => {
      if (cmd === 'host_daemon_ensure') {
        return new Promise((res) => {
          resolveEnsure = res;
        });
      }
      throw new Error(`Unexpected ${cmd}`);
    },
  });

  const rtA = createDaemonRuntime({
    fallbackTransport,
    getHostBridge: () => hostBridgeA,
    createDaemonTransport: (opts) =>
      createDaemonHttpWsTransport({
        ...opts,
        fetchImpl: async () => {
          ticketSeq += 1;
          return {
            ok: true,
            status: 200,
            headers: { get: () => 'application/json' },
            json: async () => ({ ticket: `kwt_r2_a_${ticketSeq}` }),
          };
        },
        WebSocketImpl: MockWebSocket,
        now: clock.now,
        setTimeoutImpl: clock.setTimeoutImpl,
        clearTimeoutImpl: clock.clearTimeoutImpl,
        setIntervalImpl: clock.setIntervalImpl,
        clearIntervalImpl: clock.clearIntervalImpl,
      }),
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
  });

  const initA = rtA.initialize();
  await clock.flushMicrotasks();

  // M2-A publishes host:daemon_state_changed BEFORE host_daemon_ensure returns
  const statusA = makeDaemonStatus({ pid: 7001, httpBaseUrl: 'http://127.0.0.1:7911', wsUrl: 'ws://127.0.0.1:7911/api/v1/ws', authToken: 'tok_7001' });
  tauriBus.emit(HOST_DAEMON_STATE_CHANGED_EVENT, statusA);
  await clock.flushMicrotasks();

  // React mounts and registers subscribe + watchPty while `initializing` is still true!
  const midEvents = [];
  const midPty = [];
  const unMidEv = await rtA.transport.subscribe('acp:session_update', (ev) => midEvents.push(ev));
  const unMidPty = await rtA.transport.watchPty('pty-mid', { onOutput: (d) => midPty.push(d) });

  // Now host_daemon_ensure finishes
  resolveEnsure(statusA);
  const snapA = await initA;
  await clock.flushMicrotasks();

  assert.equal(snapA.mode, 'daemon');
  assert.equal(snapA.daemonStatus?.pid, 7001);
  assert.equal(MockWebSocket.instances.length, 1);
  const wsA = MockWebSocket.instances[0];
  wsA.emitOpen();
  wsA.emitFrame({ type: 'hello', protocolVersion: 1, latestSeq: 1, pendingApprovals: [] });
  assert.deepEqual(
    wsA.sent.filter((m) => m.type === 'pty.watch'),
    [{ type: 'pty.watch', sessionKey: 'pty-mid', watch: true }],
    'mid-init watchPty must be bound exactly once with zero duplicates',
  );

  wsA.emitFrame({ type: 'event', seq: 2, event: 'acp:session_update', payload: { live: 'ok' } });
  wsA.emitFrame({ type: 'pty_output', sessionKey: 'pty-mid', data: 'hello-pty' });
  assert.deepEqual(midEvents, [{ live: 'ok' }]);
  assert.deepEqual(midPty, ['hello-pty']);
  unMidEv();
  unMidPty();
  rtA.destroy();

  // Scenario B (R2 P1-1): transient `{mode: 'daemon', running: false}` arrives BEFORE ensure succeeds;
  // ensure's valid running daemon MUST activate and trigger `daemon_hot_swap` replay recovery.
  MockWebSocket.instances = [];
  let resolveEnsureB = null;
  const hostBridgeB = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: (cmd) => {
      if (cmd === 'host_daemon_ensure') {
        return new Promise((res) => {
          resolveEnsureB = res;
        });
      }
      throw new Error(`Unexpected ${cmd}`);
    },
  });
  const rtB = createDaemonRuntime({
    fallbackTransport,
    getHostBridge: () => hostBridgeB,
    createDaemonTransport: (opts) =>
      createDaemonHttpWsTransport({
        ...opts,
        fetchImpl: async () => {
          ticketSeq += 1;
          return {
            ok: true,
            status: 200,
            headers: { get: () => 'application/json' },
            json: async () => ({ ticket: `kwt_r2_b_${ticketSeq}` }),
          };
        },
        WebSocketImpl: MockWebSocket,
        now: clock.now,
        setTimeoutImpl: clock.setTimeoutImpl,
        clearTimeoutImpl: clock.clearTimeoutImpl,
        setIntervalImpl: clock.setIntervalImpl,
        clearIntervalImpl: clock.clearIntervalImpl,
      }),
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
  });

  const gapsB = [];
  const unGapB = rtB.transport.onReplayGap((ev) => gapsB.push(ev));
  const initB = rtB.initialize();
  await clock.flushMicrotasks();

  // Transient offline event arrives first
  tauriBus.emit(
    HOST_DAEMON_STATE_CHANGED_EVENT,
    makeDaemonStatus({
      mode: 'daemon',
      running: false,
      pid: null,
      httpBaseUrl: null,
      wsUrl: null,
      authToken: null,
    }),
  );
  await clock.flushMicrotasks();
  assert.equal(rtB.getSnapshot().reconnecting, true);

  // ensure succeeds with fresh running daemon
  resolveEnsureB(
    makeDaemonStatus({
      pid: 7002,
      httpBaseUrl: 'http://127.0.0.1:7912',
      wsUrl: 'ws://127.0.0.1:7912/api/v1/ws',
      authToken: 'tok_7002',
    }),
  );
  const snapB = await initB;
  await clock.flushMicrotasks();
  assert.equal(snapB.mode, 'daemon');
  assert.equal(snapB.daemonStatus?.pid, 7002);
  assert.equal(snapB.daemonStatus?.authToken, null);
  MockWebSocket.instances[0].emitOpen();
  assert.equal(gapsB.length, 1);
  assert.equal(gapsB[0].reason, 'daemon_hot_swap');

  // Protocol mismatch http:// + wss:// rejected (P2-3)
  assert.throws(
    () =>
      createDaemonHttpWsTransport({
        baseUrl: 'http://127.0.0.1:7912',
        wsUrl: 'wss://127.0.0.1:7912/api/v1/ws',
        token: 'tok',
      }),
    /protocol must match/i,
  );

  unGapB();
  rtB.destroy();
});

test('R3 P1-1 & P2-1: applyDaemonStatus serializes slow/fast transitions, requestStop clears endpoint cleanly, and explicit embedded event blocks stale ensure', async () => {
  MockWebSocket.instances = [];
  const clock = createFakeScheduler();
  const tauriBus = createFakeTauriBus();
  let ticketSeq = 0;

  // Deferred Tauri listen to simulate slow async IPC rebind on embedded fallback
  const pendingListenResolvers = [];
  const slowFallback = createTauriInProcessTransport({
    isTauriRuntime: () => true,
    tauriInvoke: async () => ({}),
    tauriListen: async (event, handler) => {
      if (event === 'acp:session_update') {
        await new Promise((res) => pendingListenResolvers.push(res));
      }
      return tauriBus.tauriListen(event, handler);
    },
  });

  let stopCalled = false;
  const hostBridge = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: async (cmd) => {
      if (cmd === 'host_daemon_ensure') {
        return makeDaemonStatus({
          mode: 'embedded',
          running: false,
          pid: null,
          httpBaseUrl: null,
          wsUrl: null,
          authToken: null,
        });
      }
      if (cmd === 'host_daemon_stop') {
        stopCalled = true;
        return undefined;
      }
      throw new Error(`Unexpected ${cmd}`);
    },
  });

  const runtime = createDaemonRuntime({
    fallbackTransport: slowFallback,
    getHostBridge: () => hostBridge,
    createDaemonTransport: (opts) =>
      createDaemonHttpWsTransport({
        ...opts,
        fetchImpl: async () => {
          ticketSeq += 1;
          return {
            ok: true,
            status: 200,
            headers: { get: () => 'application/json' },
            json: async () => ({ ticket: `kwt_r3_${ticketSeq}` }),
          };
        },
        WebSocketImpl: MockWebSocket,
        now: clock.now,
        setTimeoutImpl: clock.setTimeoutImpl,
        clearTimeoutImpl: clock.clearTimeoutImpl,
        setIntervalImpl: clock.setIntervalImpl,
        clearIntervalImpl: clock.clearIntervalImpl,
      }),
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
  });

  // Queue a slow embedded apply followed immediately by a daemon activation apply
  const pInit = runtime.initialize();
  const unSubP = runtime.transport.subscribe('acp:session_update', () => {});
  await clock.flushMicrotasks();

  // While slow embedded bind is pending, fire daemon activation + immediate same-endpoint drain update
  const pEmbedded = runtime.applyDaemonStatus(
    makeDaemonStatus({
      mode: 'embedded',
      running: false,
      pid: null,
      httpBaseUrl: null,
      wsUrl: null,
      authToken: null,
    }),
  );
  const daemonV1 = makeDaemonStatus({
    pid: 8001,
    httpBaseUrl: 'http://127.0.0.1:7921',
    wsUrl: 'ws://127.0.0.1:7921/api/v1/ws',
    authToken: 'tok_8001',
  });
  const pDaemon = runtime.applyDaemonStatus(daemonV1);
  const pDrain = runtime.applyDaemonStatus({
    ...daemonV1,
    draining: true,
    pendingUpgradeVersion: '0.4.30',
    activeTurns: 1,
  });

  // Release the deferred Tauri listen promise so the serialized chain runs to completion
  while (pendingListenResolvers.length > 0) {
    pendingListenResolvers.shift()();
  }
  await Promise.all([pInit, unSubP, pEmbedded, pDaemon, pDrain]);
  await clock.flushMicrotasks();

  // Final state must reflect serialized tail: daemon connecting (NOT clobbered to embedded 'connected') + draining=true
  const snap = runtime.getSnapshot();
  assert.equal(snap.mode, 'daemon');
  assert.equal(snap.connectionState, 'connecting');
  assert.equal(snap.draining, true);
  assert.equal(snap.pendingUpgradeVersion, '0.4.30');
  assert.equal(snap.daemonStatus?.pid, 8001);
  assert.equal(MockWebSocket.instances.length, 1);

  // requestStop clears pid/httpBaseUrl/wsUrl/authToken through serialized applyDaemonStatus
  await runtime.requestStop(true);
  assert.equal(stopCalled, true);
  const afterStop = runtime.getSnapshot();
  assert.equal(afterStop.daemonStatus?.running, false);
  assert.equal(afterStop.daemonStatus?.pid, null);
  assert.equal(afterStop.daemonStatus?.httpBaseUrl, null);
  assert.equal(afterStop.daemonStatus?.wsUrl, null);
  assert.equal(afterStop.daemonStatus?.authToken, null);
  runtime.destroy();

  // P2-1: explicit embedded event arriving during host_daemon_ensure must NOT be overridden by stale ensure
  MockWebSocket.instances = [];
  let resolveEnsureEmb = null;
  const hostBridgeEmb = createHostShellBridge({
    isDesktopHost: () => true,
    tauriInvoke: (cmd) => {
      if (cmd === 'host_daemon_ensure') {
        return new Promise((res) => {
          resolveEnsureEmb = res;
        });
      }
      throw new Error(`Unexpected ${cmd}`);
    },
  });
  const rtEmb = createDaemonRuntime({
    fallbackTransport: createTauriInProcessTransport({
      isTauriRuntime: () => true,
      tauriInvoke: async () => ({}),
      tauriListen: tauriBus.tauriListen,
    }),
    getHostBridge: () => hostBridgeEmb,
    now: clock.now,
    setTimeoutImpl: clock.setTimeoutImpl,
    clearTimeoutImpl: clock.clearTimeoutImpl,
  });
  const initEmb = rtEmb.initialize();
  await clock.flushMicrotasks();
  tauriBus.emit(
    HOST_DAEMON_STATE_CHANGED_EVENT,
    makeDaemonStatus({
      mode: 'embedded',
      running: false,
      pid: null,
      httpBaseUrl: null,
      wsUrl: null,
      authToken: null,
    }),
  );
  await clock.flushMicrotasks();
  resolveEnsureEmb(makeDaemonStatus({ pid: 8009 }));
  const finalEmb = await initEmb;
  assert.equal(finalEmb.mode, 'embedded');
  assert.equal(finalEmb.activeTransportKind, 'tauri-in-process');
  assert.equal(MockWebSocket.instances.length, 0);
  rtEmb.destroy();
});

/* ── 3. DrainMode banner presentation, runtime summary & approval hydration ── */

test('deriveDaemonBannerView stays completely hidden when healthy, renders calm capsules on reconnect/drain', () => {
  const baseSnap = {
    initialized: true,
    initializing: false,
    mode: 'daemon',
    activeTransportKind: 'daemon-http-ws',
    connectionState: 'connected',
    reconnecting: false,
    draining: false,
    pendingUpgradeVersion: null,
    activeTurns: 0,
    activePtys: 0,
    daemonStatus: makeDaemonStatus(),
    lastError: null,
    lastSwitchAt: 1000,
    generation: 1,
  };

  // Connected & not draining -> strictly hidden (zero visual noise)
  const healthy = deriveDaemonBannerView(baseSnap);
  assert.equal(healthy.visible, false);
  assert.equal(healthy.kind, 'hidden');

  // Reconnecting in daemon mode -> restrained static capsule
  const reconnecting = deriveDaemonBannerView({
    ...baseSnap,
    connectionState: 'reconnecting',
    reconnecting: true,
    lastError: 'ws_closed_1006',
  });
  assert.equal(reconnecting.visible, true);
  assert.equal(reconnecting.kind, 'reconnecting');
  assert.equal(reconnecting.text, '正在重连本地引擎…');
  assert.equal(reconnecting.canForceSwitch, false);

  // Draining with active turns -> upgrade notice + force-switch action
  const draining = deriveDaemonBannerView({
    ...baseSnap,
    draining: true,
    pendingUpgradeVersion: '0.4.29',
    activeTurns: 3,
    activePtys: 1,
  });
  assert.equal(draining.visible, true);
  assert.equal(draining.kind, 'draining');
  assert.equal(draining.text, '新内核 v0.4.29 就绪，待当前 3 个任务结束后自动切换');
  assert.equal(draining.canForceSwitch, true);
  assert.equal(draining.versionLabel, 'v0.4.29');

  // Draining with 0 active turns
  const drainingZero = deriveDaemonBannerView({
    ...baseSnap,
    draining: true,
    pendingUpgradeVersion: 'v0.4.29',
    activeTurns: 0,
  });
  assert.equal(drainingZero.visible, true);
  assert.equal(drainingZero.text, '新内核 v0.4.29 就绪，即将自动切换');

  // Runtime summary formatting in Settings -> Advanced
  assert.equal(
    formatDaemonRuntimeSummary(baseSnap),
    '独立常驻 keeld (PID 1001) · 协议 v1 · 活跃任务 0',
  );
  assert.equal(
    formatDaemonRuntimeSummary({
      ...baseSnap,
      mode: 'embedded',
      activeTransportKind: 'tauri-in-process',
      daemonStatus: null,
      activeTurns: 1,
    }),
    '单进程内嵌模式 · 协议 v1 · 活跃任务 1',
  );
});

test('mergeHydratedPendingApprovals preserves pending cards without duplicates and keeps stable ref', () => {
  const p1 = { requestId: 'req-1', threadId: 't-1', engine: 'CLAUDE', title: 'Run tests' };
  const p2 = { requestId: 'req-2', threadId: 't-1', engine: 'CODEX', title: 'Write file' };

  const initial = [p1];
  const merged = mergeHydratedPendingApprovals(initial, [p1, p2], { replace: false });
  assert.deepEqual(
    merged.map((x) => x.requestId),
    ['req-1', 'req-2'],
  );

  // Identical replace keeps exact reference (no redundant React re-render)
  const sameRef = mergeHydratedPendingApprovals(merged, [p1, p2], { replace: true });
  assert.equal(sameRef, merged);

  // Authoritative replace removes resolved cards and keeps pending ones
  const afterResolve = mergeHydratedPendingApprovals(merged, [p2], { replace: true });
  assert.deepEqual(
    afterResolve.map((x) => x.requestId),
    ['req-2'],
  );
});

test('helper predicates: isHostOnlyEvent, normalizeHostDaemonStatus, buildDaemonEndpointKey', () => {
  assert.equal(isHostOnlyEvent('host:daemon_state_changed'), true);
  assert.equal(isHostOnlyEvent('updater:progress'), true);
  assert.equal(isHostOnlyEvent('tray:focus_thread'), true);
  assert.equal(isHostOnlyEvent('keel-self-debug-status'), true);
  assert.equal(isHostOnlyEvent('keel-self-debug-log'), true);
  assert.equal(isHostOnlyEvent('keel:auth_deep_link'), true);
  assert.equal(isHostOnlyEvent('acp:session_update'), false);

  const normalized = normalizeHostDaemonStatus(
    makeDaemonStatus({
      pid: 42.9,
      activeTurns: -3,
      httpBaseUrl: '  http://127.0.0.1:7891  ',
      wsUrl: '  ws://127.0.0.1:7891/api/v1/ws  ',
    }),
  );
  assert.equal(normalized.pid, 42);
  assert.equal(normalized.activeTurns, 0);
  assert.equal(isActivatableDaemonStatus(normalized), true);
  assert.ok(buildDaemonEndpointKey(normalized)?.startsWith('42|http://127.0.0.1:7891|'));
});

/* ── 4. Static contract & red-line guards (HOST_ONLY_COMMANDS <= 26, saveThread === 0, UI hygiene) ── */

test('static guards: HOST_ONLY_COMMANDS <= 26, zero ipc.saveThread in src/, M2-B wiring & UI red lines', () => {
  // 1. Official contract check must pass with HOST_ONLY <= 26 and saveThread === 0
  const contract = runContractCheck(REPO_ROOT);
  assert.equal(contract.ok, true, `Contract errors: ${contract.errors.join('; ')}`);
  assert.equal(contract.stats.saveThreadProductionCalls, 0);
  assert.ok(
    contract.stats.hostOnlyCommands <= MAX_HOST_ONLY_COMMANDS,
    `HOST_ONLY_COMMANDS must be <= ${MAX_HOST_ONLY_COMMANDS}`,
  );
  assert.equal(HOST_ONLY_COMMAND_LIST.length, HOST_ONLY_COMMANDS.size);
  for (const cmd of [
    'host_daemon_status',
    'host_daemon_ensure',
    'host_daemon_drain_restart',
    'host_daemon_stop',
  ]) {
    assert.equal(HOST_ONLY_COMMANDS.has(cmd), true, `Missing ${cmd} in HOST_ONLY_COMMANDS`);
  }

  // 2. Contract types & ipc.ts methods
  const typesSrc = readRepoFile('src/types/ipc.ts');
  const ipcSrc = readRepoFile('src/lib/ipc.ts');
  assert.ok(typesSrc.includes('export interface HostDaemonStatus'));
  assert.ok(typesSrc.includes('embeddedKernelFallback?: boolean'));
  for (const method of [
    'async hostDaemonStatus(',
    'async hostDaemonEnsure(',
    'async hostDaemonDrainRestart(',
    'async hostDaemonStop(',
    'async getPendingApprovals(',
  ]) {
    assert.ok(ipcSrc.includes(method), `src/lib/ipc.ts missing ${method}`);
  }
  assert.ok(ipcSrc.includes("'host:daemon_state_changed'"));
  assert.ok(ipcSrc.includes("'acp:pending_approvals_hydrated'"));

  // 3. App.tsx bootstrap + ReplayGap lightweight re-hydration (`loadThreadStream` + `getPendingApprovals`)
  const appSrc = readRepoFile('src/App.tsx');
  assert.ok(appSrc.includes('getDaemonRuntime().initialize()'));
  assert.ok(appSrc.includes('getDaemonRuntime().markBootstrapCompleted()'));
  assert.ok(appSrc.includes("'acp:pending_approvals_hydrated'"));
  assert.ok(appSrc.includes('ipc.getPendingApprovals()'));
  const replayGapBlockStart = appSrc.indexOf("'transport:replay_gap'");
  assert.ok(replayGapBlockStart > 0);
  const replayGapBlock = appSrc.slice(replayGapBlockStart, replayGapBlockStart + 4200);
  assert.ok(replayGapBlock.length > 0);
  assert.match(replayGapBlock, /activeHostIdRef\.current\s*!==\s*null/);
  assert.match(replayGapBlock, /skipBootstrapStreamHydrationRef\.current/);
  assert.match(replayGapBlock, /skipBootstrapStreamHydrationRef\.current\s*=\s*null/);
  assert.match(replayGapBlock, /ipc\s*\.\s*loadThreadStream\s*\(/);
  assert.match(replayGapBlock, /ipc\s*\.\s*getAcpLiveTurnSnapshot\s*\(/);
  assert.match(replayGapBlock, /clearThreadStream\s*\(/);
  assert.match(replayGapBlock, /isDaemonHotSwap/);
  assert.match(replayGapBlock, /ipc\s*\.\s*getPendingApprovals\s*\(/);

  // 3b. P0-4 & R2 P1-3/P2-2: Terminal components route through `watchPty` with `onLagged` recovery
  //     and `ipc.watchPty` enforces local/remote host isolation
  const xtermSrc = readRepoFile('src/components/XtermTerminal.tsx');
  const multiTermSrc = readRepoFile('src/components/MultiTerminalPanel.tsx');
  assert.ok(xtermSrc.includes('watchPty(sessionKey'));
  assert.ok(xtermSrc.includes('onLagged:'));
  assert.ok(xtermSrc.includes('!snapshotLoaded'));
  assert.equal(xtermSrc.includes("subscribeEvent<PtyOutputEvent>('pty:output'"), false);
  assert.ok(multiTermSrc.includes('watchPty(sk'));
  assert.ok(multiTermSrc.includes('onLagged:'));
  assert.ok(multiTermSrc.includes('Promise.allSettled'));
  assert.equal(multiTermSrc.includes("subscribeEvent<PtyOutputEvent>('pty:output'"), false);

  const watchPtyIdx = ipcSrc.indexOf('export async function watchPty(');
  assert.ok(watchPtyIdx > 0);
  const watchPtyBlock = ipcSrc.slice(watchPtyIdx, watchPtyIdx + 1800);
  assert.ok(watchPtyBlock.includes('activeRemoteHostId === null'));
  assert.ok(watchPtyBlock.includes("'remote:host_event'"));

  // 3c. P1-3 & R2 P2-1: handleSwitchHost re-hydrates pending approvals without clobbering concurrent events
  const switchHostStart = appSrc.indexOf('const handleSwitchHost = useCallback');
  assert.ok(switchHostStart > 0);
  const switchHostBlock = appSrc.slice(switchHostStart, switchHostStart + 2400);
  assert.match(switchHostBlock, /ipc\s*\.\s*getPendingApprovals\s*\(/);
  assert.match(switchHostBlock, /replace:\s*false/);

  // 4. Settings 5 flat tabs preserved & escape hatch inside Advanced Disclosure
  const routesSrc = readRepoFile('src/components/settings/settingsRoutes.ts');
  const updateSectionSrc = readRepoFile('src/components/settings/UpdateSection.tsx');
  assert.ok(routesSrc.includes('embeddedKernelFallback'));
  assert.ok(updateSectionSrc.includes('embeddedKernelFallback'));
  assert.ok(updateSectionSrc.includes('回退单进程内嵌内核模式（重启生效）'));
  assert.ok(updateSectionSrc.includes('重启后台引擎'));
  assert.ok(updateSectionSrc.includes('ipc.hostDaemonDrainRestart(false)'));

  // 5. TitleBar mounts DaemonStatusPill & DaemonStatusPill uses two-step confirmation for force restart
  const titleBarSrc = readRepoFile('src/components/TitleBar.tsx');
  const pillSrc = readRepoFile('src/components/DaemonStatusPill.tsx');
  assert.ok(titleBarSrc.includes('<DaemonStatusPill'));
  assert.ok(pillSrc.includes('ipc.hostDaemonDrainRestart(true)'));
  assert.ok(pillSrc.includes('DialogShell'));

  // 6. UI Hygiene: 0 decorative Emoji, 0 kubai-icons, 0 infinite CSS animation in new daemon styles
  const emojiRe = /\p{Emoji_Presentation}|\p{Extended_Pictographic}\uFE0F/u;
  for (const rel of [
    'src/lib/transport/daemonRuntime.ts',
    'src/lib/daemonUiModel.ts',
    'src/components/DaemonStatusPill.tsx',
    'src/components/TitleBar.tsx',
    'src/components/settings/UpdateSection.tsx',
  ]) {
    const content = readRepoFile(rel);
    assert.equal(emojiRe.test(content), false, `Decorative Emoji detected in ${rel}`);
    assert.equal(content.includes('kubai-icons'), false, `kubai-icons detected in ${rel}`);
  }

  const componentsCss = readRepoFile('src/styles/components.css');
  const daemonCssStart = componentsCss.indexOf('.daemon-status-pill');
  assert.ok(daemonCssStart > 0);
  const daemonCssBlock = componentsCss.slice(daemonCssStart, daemonCssStart + 2400);
  assert.equal(
    /\binfinite\b/.test(daemonCssBlock),
    false,
    'DaemonStatusPill CSS must NOT contain any idle infinite animation',
  );
  assert.equal(
    daemonCssBlock.includes('!important'),
    false,
    'DaemonStatusPill CSS must NOT use !important',
  );
});
