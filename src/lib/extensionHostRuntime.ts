import type { ThemeId } from '../types/ipc';
import {
  EXT_ERROR_CODES,
  EXTENSION_PANEL_CHANNEL,
  EXTENSION_WORKER_CHANNEL,
  type ApprovedOriginEntry,
  type ExtBundlePayload,
  type ExtHostCallRequest,
  type ExtHostCallResponse,
  type ExtReadBundleRequest,
  type ExtReloadedEvent,
  type ExtRemovedEvent,
  type ExtSettingsChangedEvent,
  type ExtensionDescriptor,
  type ExtensionSettingSchema,
  type ExtensionStatusBarItemPayload,
  type ExtensionStatusBarState,
  type HostToPanelEnvelope,
  type HostToWorkerEnvelope,
  type ManifestCapability,
  type PanelAllowedHostMethod,
  type PanelToHostEnvelope,
  type WorkerToHostEnvelope,
} from '../types/extensions.ts';

/* ── Hard Limits & Quotas (Spec 2, 4.4.1 & 4.4.2) ── */

export const MAX_EXT_POST_MESSAGE_BYTES = 262_144; // 256 KiB
export const MAX_EXT_STORAGE_RESPONSE_BYTES = 524_288 + 32_768; // 512 KiB + JSON/envelope headroom
// Rust strictly enforces 4 MiB raw HTTP body limit; allow JSON-escape headroom for the Host -> Worker envelope.
export const MAX_EXT_NETWORK_FETCH_RESPONSE_BYTES = 4_194_304 * 2 + 65_536;
export const STATUS_BAR_MIN_INTERVAL_MS = 500; // <= 2 updates / sec
export const STATUS_BAR_WINDOW_MS = 1_000;
export const STATUS_BAR_MAX_PER_WINDOW = 2;
export const WORKER_DEACTIVATE_TIMEOUT_MS = 1_500;
export const WORKER_REQUEST_TIMEOUT_MS = 30_000;
export const MAX_KEEPALIVE_EXTENSION_PANELS = 2;
export const MAX_PENDING_PANEL_REQUESTS_PER_EXT = 64;

export const PANEL_ALLOWED_HOST_METHODS: ReadonlySet<PanelAllowedHostMethod> = new Set([
  'settings.get',
  'settings.set',
  'storage.get',
  'storage.set',
  'storage.delete',
  'shell.openExternal',
  'navigation.open',
]);

/**
 * Prelude executed BEFORE any extension worker code is evaluated.
 *
 * Security notes:
 * - Acquires the real global object via sloppy-mode `(function(){ return this; })()` so a
 *   shadowed `globalThis` binding can never redirect lockdown away from `DedicatedWorkerGlobalScope`.
 * - Walks the full prototype chain up to `Object.prototype` and locks down all direct network,
 *   nested-worker, cache, font-loading, and beacon primitives.
 * - Combined with `buildSandboxedWorkerSource`, extension source is evaluated via `(0, eval)(...)`
 *   only AFTER prelude lockdown finishes, preventing top-level `function globalThis() {}` or
 *   `function fetch() {}` hoisting attacks.
 * - Phase 2 hardening note: while desktop `tauri.conf.json` keeps `"csp": null`, syntax-level
 *   dynamic `import("http://...")` in a classic Worker cannot be intercepted purely in JS and
 *   should be restricted at the Tauri/WebView CSP layer in Phase 2.
 */
export const WORKER_PRELUDE_JS = `(function(root){
  "use strict";
  var MSG = "ERR_DIRECT_FETCH_BLOCKED: use host.call(\\"network.fetch\\")";
  function blockedNetworkCall() {
    throw new Error(MSG);
  }
  function BlockedNetworkCtor() {
    throw new Error(MSG);
  }
  function lockProp(obj, key, descriptor) {
    if (!obj) return;
    try {
      Object.defineProperty(obj, key, descriptor);
      return;
    } catch (_err) {}
    // Fallback when existing property is non-configurable (e.g. enumerable mismatch):
    // still freeze writability without altering configurable/enumerable flags.
    if ("value" in descriptor) {
      try {
        Object.defineProperty(obj, key, { value: descriptor.value, writable: false });
        return;
      } catch (_err2) {}
      try {
        obj[key] = descriptor.value;
      } catch (_ignored) {}
    }
  }
  function lockMethodOnProto(ctor, methods) {
    var proto = ctor && ctor.prototype;
    if (!proto) return;
    for (var i = 0; i < methods.length; i++) {
      lockProp(proto, methods[i], {
        value: blockedNetworkCall,
        writable: false,
        configurable: false,
        enumerable: false
      });
    }
  }

  // Lock down prototype methods before replacing global constructors
  lockMethodOnProto(root.XMLHttpRequest, ["open", "send"]);
  lockMethodOnProto(root.Cache, ["add", "addAll", "match", "put"]);
  lockMethodOnProto(root.CacheStorage, ["open", "match"]);
  lockMethodOnProto(root.FontFace, ["load"]);
  if (root.navigator) {
    for (var navObj = root.navigator; navObj && navObj !== Object.prototype; navObj = Object.getPrototypeOf(navObj)) {
      if ("sendBeacon" in navObj || navObj === root.navigator) {
        lockProp(navObj, "sendBeacon", {
          value: blockedNetworkCall,
          writable: false,
          configurable: false,
          enumerable: false
        });
      }
    }
  }

  var fnKeys = ["fetch", "importScripts"];
  var ctorKeys = [
    "XMLHttpRequest",
    "WebSocket",
    "WebSocketStream",
    "EventSource",
    "Worker",
    "SharedWorker",
    "WebTransport",
    "RTCPeerConnection",
    "webkitRTCPeerConnection",
    "mozRTCPeerConnection",
    "CacheStorage",
    "Cache",
    "FontFace"
  ];
  var getterKeys = ["caches"];

  // Walk the real global scope and its entire prototype chain up to Object.prototype
  var chain = [];
  for (var cur = root; cur && cur !== Object.prototype; cur = Object.getPrototypeOf(cur)) {
    chain.push(cur);
  }
  for (var c = 0; c < chain.length; c++) {
    var target = chain[c];
    var isGlobal = target === root;
    for (var i = 0; i < fnKeys.length; i++) {
      var fk = fnKeys[i];
      if (isGlobal || Object.prototype.hasOwnProperty.call(target, fk)) {
        lockProp(target, fk, {
          value: blockedNetworkCall,
          writable: false,
          configurable: false,
          enumerable: false
        });
      }
    }
    for (var j = 0; j < ctorKeys.length; j++) {
      var ck = ctorKeys[j];
      if (isGlobal || Object.prototype.hasOwnProperty.call(target, ck)) {
        lockProp(target, ck, {
          value: BlockedNetworkCtor,
          writable: false,
          configurable: false,
          enumerable: false
        });
      }
    }
    for (var g = 0; g < getterKeys.length; g++) {
      var gk = getterKeys[g];
      if (isGlobal || Object.prototype.hasOwnProperty.call(target, gk)) {
        lockProp(target, gk, {
          get: blockedNetworkCall,
          set: blockedNetworkCall,
          configurable: false,
          enumerable: false
        });
      }
    }
  }

  // Freeze globalThis binding on the real global scope so subsequent code cannot shadow it
  lockProp(root, "globalThis", {
    value: root,
    writable: false,
    configurable: false,
    enumerable: false
  });
})((function(){ return this; })() || self);`;

/**
 * Wraps extension worker code so `WORKER_PRELUDE_JS` always runs to completion BEFORE
 * untrusted extension declarations are parsed/hoisted (prevents `function globalThis() {}`
 * and `function fetch() {}` GlobalDeclarationInstantiation hoisting bypasses).
 */
export function buildSandboxedWorkerSource(scriptSource: string): string {
  const encodedSource = JSON.stringify(String(scriptSource ?? ''))
    .replace(/\u2028/g, '\\u2028')
    .replace(/\u2029/g, '\\u2029');
  return `${WORKER_PRELUDE_JS}\n(0, eval)(${encodedSource});\n`;
}

const THEME_CSS_VAR_KEYS: readonly string[] = [
  'color-scheme',
  '--surface-canvas',
  '--surface-panel',
  '--surface-elevated',
  '--surface-recessed',
  '--ink-primary',
  '--ink-secondary',
  '--ink-muted',
  '--on-ink',
  '--ink-hover',
  '--line-soft',
  '--line-mid',
  '--line-strong',
  '--hover',
  '--selected',
  '--pill-bg',
  '--pill-shadow',
  '--accent-signal',
  '--accent-ink',
  '--accent-bg',
  '--accent-wash',
  '--accent-border',
  '--accent-ring',
  '--accent-sel',
  '--ok',
  '--ok-ink',
  '--ok-bg',
  '--ok-border',
  '--warn',
  '--warn-ink',
  '--warn-bg',
  '--warn-border',
  '--danger',
  '--danger-ink',
  '--danger-bg',
  '--danger-border',
  '--shadow-card',
  '--shadow-panel',
  '--shadow-btn',
  '--font-sans',
  '--font-mono',
  '--r-sm',
  '--r-ctl',
  '--r-surface',
  '--t-meta',
  '--t-small',
  '--t-ui',
];

const FALLBACK_THEME_VARS: Record<string, string> = {
  '--surface-canvas': '#F5F6F8',
  '--surface-panel': '#FFFFFF',
  '--surface-elevated': '#FFFFFF',
  '--surface-recessed': '#F3F4F6',
  '--ink-primary': '#111318',
  '--ink-secondary': '#4B5162',
  '--ink-muted': '#767D8E',
  '--on-ink': '#FFFFFF',
  '--line-soft': 'rgba(17, 24, 39, 0.07)',
  '--line-mid': 'rgba(17, 24, 39, 0.115)',
  '--accent-signal': '#2563EB',
  '--ok-ink': '#15803D',
  '--warn-ink': '#B45309',
  '--danger-ink': '#B91C1C',
};

const MAX_JSON_WALK_DEPTH = 64;

type WalkVerdict = 'ok' | 'non_json' | 'quota_exceeded';

interface WalkBudget {
  nodesRemaining: number;
  estimatedBytes: number;
  maxBytes: number;
}

function walkJsonValueWithBudget(
  value: unknown,
  depth: number,
  seen: Set<object>,
  budget: WalkBudget,
): WalkVerdict {
  if (depth > MAX_JSON_WALK_DEPTH) return 'non_json';
  budget.nodesRemaining -= 1;
  if (budget.nodesRemaining < 0) return 'quota_exceeded';

  if (value === null || value === undefined) {
    budget.estimatedBytes += 4;
    return budget.estimatedBytes > budget.maxBytes ? 'quota_exceeded' : 'ok';
  }
  const t = typeof value;
  if (t === 'string') {
    budget.estimatedBytes += (value as string).length + 2;
    return budget.estimatedBytes > budget.maxBytes ? 'quota_exceeded' : 'ok';
  }
  if (t === 'number') {
    budget.estimatedBytes += 1;
    return budget.estimatedBytes > budget.maxBytes ? 'quota_exceeded' : 'ok';
  }
  if (t === 'boolean') {
    budget.estimatedBytes += 4;
    return budget.estimatedBytes > budget.maxBytes ? 'quota_exceeded' : 'ok';
  }
  if (t !== 'object') return 'non_json'; // Reject bigint, function, symbol

  const obj = value as object;
  if (
    obj instanceof ArrayBuffer ||
    ArrayBuffer.isView(obj) ||
    obj instanceof Map ||
    obj instanceof Set ||
    obj instanceof RegExp ||
    (typeof Blob !== 'undefined' && obj instanceof Blob) ||
    (typeof MessagePort !== 'undefined' && obj instanceof MessagePort)
  ) {
    return 'non_json';
  }

  if (obj instanceof Date) {
    budget.estimatedBytes += 26;
    return budget.estimatedBytes > budget.maxBytes ? 'quota_exceeded' : 'ok';
  }

  if (seen.has(obj)) return 'non_json';
  seen.add(obj);

  try {
    if (Array.isArray(obj)) {
      // O(1) guard against sparse array DoS (e.g. a[50_000_000] = 1)
      if (obj.length > budget.maxBytes) return 'quota_exceeded';
      budget.estimatedBytes += 2 + (obj.length > 1 ? obj.length - 1 : 0);
      if (budget.estimatedBytes > budget.maxBytes) return 'quota_exceeded';
      for (let i = 0; i < obj.length; i += 1) {
        const res = walkJsonValueWithBudget(obj[i], depth + 1, seen, budget);
        if (res !== 'ok') return res;
      }
      return 'ok';
    }
    const proto = Object.getPrototypeOf(obj);
    if (proto !== Object.prototype && proto !== null) {
      return 'non_json';
    }
    const keys = Object.keys(obj as Record<string, unknown>);
    if (keys.length * 4 > budget.maxBytes) return 'quota_exceeded';
    budget.estimatedBytes += 2;
    if (budget.estimatedBytes > budget.maxBytes) return 'quota_exceeded';
    for (let i = 0; i < keys.length; i += 1) {
      const k = keys[i];
      budget.estimatedBytes += k.length + 3;
      if (budget.estimatedBytes > budget.maxBytes) return 'quota_exceeded';
      const res = walkJsonValueWithBudget(
        (obj as Record<string, unknown>)[k],
        depth + 1,
        seen,
        budget,
      );
      if (res !== 'ok') return res;
    }
    return 'ok';
  } finally {
    seen.delete(obj);
  }
}

function countUtf8BytesZeroAlloc(str: string): number {
  let bytes = 0;
  for (let i = 0; i < str.length; i += 1) {
    const code = str.charCodeAt(i);
    if (code <= 0x7f) {
      bytes += 1;
    } else if (code <= 0x7ff) {
      bytes += 2;
    } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < str.length) {
      const next = str.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        bytes += 4;
        i += 1;
      } else {
        bytes += 3;
      }
    } else {
      bytes += 3;
    }
  }
  return bytes;
}

export interface PayloadMeasureResult {
  ok: boolean;
  reason?: 'non_json' | 'quota_exceeded';
  byteLength: number;
}

/**
 * Validates that a postMessage payload contains only JSON-compatible values (preventing
 * ArrayBuffer / TypedArray / Blob / Map / Set structured-clone bypasses and shared-reference DAG
 * or sparse-array CPU DoS) and enforces the UTF-8 byte ceiling with zero Uint8Array allocation.
 */
export function measureSafeJsonPayload(
  payload: unknown,
  maxBytes = MAX_EXT_POST_MESSAGE_BYTES,
  requireExactBytes = false,
): PayloadMeasureResult {
  const budget: WalkBudget = {
    // Even the densest valid JSON array `[0,0,...]` uses >= 2 bytes per node
    nodesRemaining: Math.ceil(maxBytes / 2) + 64,
    estimatedBytes: 0,
    maxBytes,
  };
  const verdict = walkJsonValueWithBudget(payload, 0, new Set(), budget);
  if (verdict === 'non_json') {
    return { ok: false, reason: 'non_json', byteLength: maxBytes + 1 };
  }
  if (verdict === 'quota_exceeded') {
    return { ok: false, reason: 'quota_exceeded', byteLength: Math.max(budget.estimatedBytes, maxBytes + 1) };
  }

  let serialized: string | undefined;
  try {
    serialized = JSON.stringify(payload);
  } catch {
    return { ok: false, reason: 'non_json', byteLength: maxBytes + 1 };
  }
  if (typeof serialized !== 'string') {
    return { ok: true, byteLength: 0 };
  }
  // Every UTF-16 code unit encodes to at least 1 UTF-8 byte and at most 3 UTF-8 bytes
  if (serialized.length > maxBytes) {
    return { ok: false, reason: 'quota_exceeded', byteLength: serialized.length };
  }
  if (!requireExactBytes && serialized.length * 3 <= maxBytes) {
    return { ok: true, byteLength: serialized.length };
  }
  const exactBytes = countUtf8BytesZeroAlloc(serialized);
  if (exactBytes > maxBytes) {
    return { ok: false, reason: 'quota_exceeded', byteLength: exactBytes };
  }
  return { ok: true, byteLength: exactBytes };
}

export function getUtf8JsonByteLength(payload: unknown): number {
  const measured = measureSafeJsonPayload(payload, MAX_EXT_POST_MESSAGE_BYTES, true);
  if (!measured.ok) return Math.max(measured.byteLength, MAX_EXT_POST_MESSAGE_BYTES + 1);
  return measured.byteLength;
}

export function resolveWorkerHostResponseLimit(method: string): number {
  if (method === 'network.fetch') return MAX_EXT_NETWORK_FETCH_RESPONSE_BYTES;
  if (method === 'storage.get') return MAX_EXT_STORAGE_RESPONSE_BYTES;
  return MAX_EXT_POST_MESSAGE_BYTES;
}

export function generateBridgeNonce(): string {
  if (typeof globalThis.crypto?.randomUUID === 'function') {
    return globalThis.crypto.randomUUID();
  }
  const bytes = new Uint8Array(16);
  if (typeof globalThis.crypto?.getRandomValues === 'function') {
    globalThis.crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i += 1) {
      bytes[i] = Math.floor(Math.random() * 256);
    }
  }
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

/* ── Source Badges, Capabilities, Validation & Deep Links ── */

export interface ExtensionSourceBadge {
  label: string;
  tone: 'neutral' | 'accent' | 'ok' | 'warn';
}

export function getExtensionSourceBadge(
  desc: Pick<ExtensionDescriptor, 'sourceKind' | 'isSymlink'>,
): ExtensionSourceBadge {
  switch (desc.sourceKind) {
    case 'builtin':
      return { label: '官方内置', tone: 'neutral' };
    case 'local_link':
      return { label: '开发链接', tone: 'accent' };
    case 'directory':
      return desc.isSymlink
        ? { label: '本地软链', tone: 'ok' }
        : { label: '本地目录', tone: 'neutral' };
    case 'archive':
      return { label: '离线包', tone: 'neutral' };
    case 'git_url':
      return { label: 'Git 仓库', tone: 'warn' };
    default:
      return { label: '外部扩展', tone: 'neutral' };
  }
}

export function needsCapabilityConsent(desc: ExtensionDescriptor): boolean {
  return desc.sourceKind !== 'builtin' && desc.grantStatus === 'grant_pending';
}

export function isExtensionRunnable(desc: ExtensionDescriptor): boolean {
  if (!desc.installed || desc.loadError) return false;
  if (desc.sourceKind === 'builtin') return true;
  return desc.grantStatus === 'granted' || desc.grantStatus === 'not_required';
}

export interface DescribedCapability {
  key: string;
  kind: ManifestCapability['kind'];
  label: string;
  detail: string;
  highRisk: boolean;
}

export function canonicalCapabilityKey(cap: ManifestCapability): string {
  if (cap.kind === 'network:http') {
    const methods = [...new Set(cap.methods.map((m) => m.toUpperCase()))].sort();
    const settingOrigins = [...new Set(cap.allowSettingOrigins ?? [])].sort();
    const staticOrigins = [...new Set((cap.allowStaticOrigins ?? []).map((o) => o.toLowerCase()))].sort();
    return JSON.stringify({
      allowSettingOrigins: settingOrigins,
      allowStaticOrigins: staticOrigins,
      kind: cap.kind,
      methods,
    });
  }
  if (cap.kind === 'bots:dispatch') {
    return JSON.stringify({
      allowTodoCreate: cap.allowTodoCreate !== false,
      kind: cap.kind,
    });
  }
  return JSON.stringify({ kind: cap.kind });
}

export function describeCapability(cap: ManifestCapability): DescribedCapability {
  const key = canonicalCapabilityKey(cap);
  switch (cap.kind) {
    case 'network:http': {
      const methods = cap.methods.join(', ');
      const sources: string[] = [];
      if (cap.allowStaticOrigins?.length) {
        sources.push(`固定域名 ${cap.allowStaticOrigins.join(', ')}`);
      }
      if (cap.allowSettingOrigins?.length) {
        sources.push(`设置项域名 ${cap.allowSettingOrigins.join(', ')}（需逐域二次授权）`);
      }
      return {
        key,
        kind: cap.kind,
        label: '外部网络代理',
        detail: `允许通过受控代理发起 ${methods} 请求${sources.length ? ` · ${sources.join('；')}` : ''}`,
        highRisk: true,
      };
    }
    case 'secrets:own':
      return {
        key,
        kind: cap.kind,
        label: '系统钥匙串读写',
        detail: '仅限后台 Worker 访问本扩展独立隔离的系统原生钥匙串条目',
        highRisk: true,
      };
    case 'bots:dispatch':
      return {
        key,
        kind: cap.kind,
        label: '唤醒智能体与创建事项',
        detail:
          cap.allowTodoCreate === false
            ? '可向共享 Bot 会话投递不可信任务上下文'
            : '可创建 Bot 事项单并向共享 Bot 会话派发带防火墙隔离标记的任务',
        highRisk: true,
      };
    case 'bots:list':
      return {
        key,
        kind: cap.kind,
        label: '读取共享 Bot 摘要',
        detail: '读取已注册共享 Bot 的名称、句柄与在线状态摘要',
        highRisk: false,
      };
    case 'storage:own':
      return {
        key,
        kind: cap.kind,
        label: '私有缓存存储',
        detail: '读写本扩展隔离目录下的缓存文件（上限 512 KiB）',
        highRisk: false,
      };
    case 'settings:own':
      return {
        key,
        kind: cap.kind,
        label: '扩展配置项',
        detail: '读写本扩展声明的设置项配置（上限 64 KiB）',
        highRisk: false,
      };
    case 'notifications:show':
      return {
        key,
        kind: cap.kind,
        label: '系统桌面通知',
        detail: '发送受限流控制的系统通知（每分钟最多 3 次）',
        highRisk: false,
      };
    case 'shell:openExternal':
      return {
        key,
        kind: cap.kind,
        label: '打开外部网页',
        detail: '仅在真实点击手势触发时用默认浏览器打开 http/https 链接',
        highRisk: false,
      };
    case 'navigation:open':
      return {
        key,
        kind: cap.kind,
        label: '应用内深链跳转',
        detail: '允许跳转至受控的 keel://todo、keel://thread 与 keel://ext 视图',
        highRisk: false,
      };
  }
}

export function diffCapabilities(
  previous: ReadonlyArray<ManifestCapability>,
  current: ReadonlyArray<ManifestCapability>,
): {
  added: ManifestCapability[];
  unchanged: ManifestCapability[];
  removed: ManifestCapability[];
} {
  const prevKeys = new Set(previous.map(canonicalCapabilityKey));
  const curKeys = new Set(current.map(canonicalCapabilityKey));
  const added: ManifestCapability[] = [];
  const unchanged: ManifestCapability[] = [];
  const removed: ManifestCapability[] = [];

  for (const cap of current) {
    if (prevKeys.has(canonicalCapabilityKey(cap))) {
      unchanged.push(cap);
    } else {
      added.push(cap);
    }
  }
  for (const cap of previous) {
    if (!curKeys.has(canonicalCapabilityKey(cap))) {
      removed.push(cap);
    }
  }
  return { added, unchanged, removed };
}

export function normalizeHttpOriginInput(
  raw: string,
): { ok: true; origin: string } | { ok: false; error: string } {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: true, origin: '' };
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: '请输入合法的 http:// 或 https:// 站点地址' };
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    return { ok: false, error: '仅支持 http:// 或 https:// 协议' };
  }
  if (parsed.username || parsed.password) {
    return { ok: false, error: '地址不得包含用户名或密码凭据' };
  }
  if (parsed.search || parsed.hash) {
    return { ok: false, error: '地址不得包含查询参数或锚点片段' };
  }
  if (parsed.pathname && parsed.pathname !== '/') {
    return { ok: false, error: '仅支持填写站点 Origin（不含路径，如 https://wiki.example.test）' };
  }
  return { ok: true, origin: parsed.origin.toLowerCase() };
}

export function validateExtensionSettingValue(
  schema: ExtensionSettingSchema,
  rawValue: unknown,
): { valid: boolean; error?: string; normalized?: string | number | boolean } {
  if (schema.type === 'boolean') {
    if (typeof rawValue !== 'boolean') {
      return { valid: false, error: '必须为布尔开关值' };
    }
    return { valid: true, normalized: rawValue };
  }

  if (schema.type === 'integer' || schema.type === 'number') {
    const parsed =
      typeof rawValue === 'number'
        ? rawValue
        : typeof rawValue === 'string' && rawValue.trim() !== ''
        ? Number(rawValue.trim())
        : Number.NaN;
    if (!Number.isFinite(parsed)) {
      return { valid: false, error: '请输入有效数字' };
    }
    if (schema.type === 'integer' && !Number.isInteger(parsed)) {
      return { valid: false, error: '必须为整数' };
    }
    if (schema.minimum !== undefined && parsed < schema.minimum) {
      return { valid: false, error: `不能小于 ${schema.minimum}` };
    }
    if (schema.maximum !== undefined && parsed > schema.maximum) {
      return { valid: false, error: `不能大于 ${schema.maximum}` };
    }
    return { valid: true, normalized: parsed };
  }

  if (typeof rawValue !== 'string') {
    return { valid: false, error: '必须为文本值' };
  }
  const str = rawValue;
  if (schema.enum && schema.enum.length > 0 && !schema.enum.includes(str)) {
    return { valid: false, error: `值必须为允许选项之一（${schema.enum.join(' / ')}）` };
  }
  if (schema.format === 'http-origin') {
    const norm = normalizeHttpOriginInput(str);
    if (!norm.ok) return { valid: false, error: norm.error };
    return { valid: true, normalized: norm.origin };
  }
  if (schema.format === 'regex' && str.trim() !== '') {
    try {
      new RegExp(str);
    } catch (err) {
      return {
        valid: false,
        error: `正则表达式语法无效：${err instanceof Error ? err.message : String(err)}`,
      };
    }
  }
  return { valid: true, normalized: str };
}

export interface SettingsDraftValidationResult {
  valid: boolean;
  errors: Record<string, string>;
  normalized: Record<string, string | number | boolean>;
  pendingOrigins: Array<{ settingKey: string; origin: string; methods: string[] }>;
}

export function validateExtensionSettingsDraft(
  schemas: ReadonlyArray<ExtensionSettingSchema>,
  draft: Record<string, unknown>,
  manifestCapabilities: ReadonlyArray<ManifestCapability> = [],
  approvedOrigins: ReadonlyArray<ApprovedOriginEntry> = [],
): SettingsDraftValidationResult {
  const errors: Record<string, string> = {};
  const normalized: Record<string, string | number | boolean> = {};
  const pendingOrigins: Array<{ settingKey: string; origin: string; methods: string[] }> = [];

  const approvedSet = new Set(approvedOrigins.map((e) => e.origin.toLowerCase()));
  const netCaps = manifestCapabilities.filter(
    (c): c is Extract<ManifestCapability, { kind: 'network:http' }> => c.kind === 'network:http',
  );

  for (const schema of schemas) {
    const raw = schema.key in draft ? draft[schema.key] : schema.default;
    const res = validateExtensionSettingValue(schema, raw);
    if (!res.valid || res.normalized === undefined) {
      errors[schema.key] = res.error ?? '配置值无效';
      continue;
    }
    normalized[schema.key] = res.normalized;

    if (schema.format === 'http-origin' && typeof res.normalized === 'string' && res.normalized) {
      const matchedCap = netCaps.find((c) => c.allowSettingOrigins?.includes(schema.key));
      if (matchedCap && !approvedSet.has(res.normalized.toLowerCase())) {
        pendingOrigins.push({
          settingKey: schema.key,
          origin: res.normalized,
          methods: [...matchedCap.methods],
        });
      }
    }
  }

  return {
    valid: Object.keys(errors).length === 0,
    errors,
    normalized,
    pendingOrigins,
  };
}

export function updateKeepAlivePanelLru(
  currentLru: ReadonlyArray<string>,
  activeExtId: string | null,
  openExtIds: ReadonlySet<string>,
  maxKeepAlive = MAX_KEEPALIVE_EXTENSION_PANELS,
): string[] {
  const cap = Math.max(1, maxKeepAlive);
  const next = currentLru.filter((id) => openExtIds.has(id) && id !== activeExtId);
  if (activeExtId && openExtIds.has(activeExtId)) {
    next.push(activeExtId);
  }
  while (next.length > cap) {
    next.shift();
  }
  return next;
}

export type ParsedExtensionDeepLink =
  | { kind: 'todo'; ref: string }
  | { kind: 'thread'; threadId: string }
  | { kind: 'ext'; extId: string };

export function parseExtensionDeepLink(rawTarget: string): ParsedExtensionDeepLink | null {
  const trimmed = rawTarget.trim();
  const match = /^keel:\/\/(todo|thread|ext)\/([A-Za-z0-9_.:#-]{1,128})$/.exec(trimmed);
  if (!match) return null;
  const [, kind, value] = match;
  if (kind === 'todo') {
    return { kind: 'todo', ref: value.replace(/^#/, '') };
  }
  if (kind === 'thread') {
    return { kind: 'thread', threadId: value };
  }
  if (!/^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$/.test(value)) {
    return null;
  }
  return { kind: 'ext', extId: value };
}

export interface ParsedKeybinding {
  mod: boolean;
  ctrl: boolean;
  meta: boolean;
  shift: boolean;
  alt: boolean;
  key: string;
}

export function parseExtensionKeybinding(raw: string): ParsedKeybinding | null {
  const parts = raw
    .split('+')
    .map((p) => p.trim())
    .filter(Boolean);
  if (parts.length === 0) return null;
  let mod = false;
  let ctrl = false;
  let meta = false;
  let shift = false;
  let alt = false;
  let key = '';
  for (const part of parts) {
    const low = part.toLowerCase();
    if (low === 'mod' || low === 'cmdorctrl') mod = true;
    else if (low === 'ctrl' || low === 'control') ctrl = true;
    else if (low === 'cmd' || low === 'meta' || low === 'super') meta = true;
    else if (low === 'shift') shift = true;
    else if (low === 'alt' || low === 'option') alt = true;
    else key = low;
  }
  if (!key) return null;
  return { mod, ctrl, meta, shift, alt, key };
}

export function matchesExtensionKeybinding(
  e: Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey' | 'shiftKey' | 'altKey'>,
  rawBinding: string,
  isMac: boolean,
): boolean {
  const parsed = parseExtensionKeybinding(rawBinding);
  if (!parsed) return false;
  // Require at least one primary modifier so extensions cannot hijack bare keys (Enter/Escape/letters)
  if (!parsed.mod && !parsed.ctrl && !parsed.meta && !parsed.alt) return false;
  const needMeta = parsed.meta || (parsed.mod && isMac);
  const needCtrl = parsed.ctrl || (parsed.mod && !isMac);
  if (Boolean(e.metaKey) !== needMeta) return false;
  if (Boolean(e.ctrlKey) !== needCtrl) return false;
  if (Boolean(e.shiftKey) !== parsed.shift) return false;
  if (Boolean(e.altKey) !== parsed.alt) return false;
  return e.key.toLowerCase() === parsed.key;
}

export function formatExtensionKeybindingHint(rawBinding: string, isMac: boolean): string {
  const parsed = parseExtensionKeybinding(rawBinding);
  if (!parsed) return rawBinding;
  const keyUpper = parsed.key.length === 1 ? parsed.key.toUpperCase() : parsed.key;
  if (isMac) {
    const tokens: string[] = [];
    if (parsed.ctrl) tokens.push('⌃');
    if (parsed.alt) tokens.push('⌥');
    if (parsed.shift) tokens.push('⇧');
    if (parsed.mod || parsed.meta) tokens.push('⌘');
    tokens.push(keyUpper);
    return tokens.join('');
  }
  const tokens: string[] = [];
  if (parsed.mod || parsed.ctrl) tokens.push('Ctrl');
  if (parsed.meta) tokens.push('Meta');
  if (parsed.alt) tokens.push('Alt');
  if (parsed.shift) tokens.push('Shift');
  tokens.push(keyUpper);
  return tokens.join('+');
}

/* ── Theme CSS Variables & Sandboxed Panel srcDoc Builder ── */

export function extractThemeCssVars(targetEl?: Element | null): Record<string, string> {
  if (typeof window === 'undefined' || typeof document === 'undefined') {
    return { ...FALLBACK_THEME_VARS };
  }
  const hostEl =
    targetEl ??
    document.querySelector('.keel-shell[data-theme]') ??
    document.querySelector('[data-theme]') ??
    document.documentElement;
  const computed = window.getComputedStyle(hostEl);
  const vars: Record<string, string> = {};
  for (const key of THEME_CSS_VAR_KEYS) {
    const val = computed.getPropertyValue(key).trim();
    if (val) {
      vars[key] = val;
    }
  }
  if (Object.keys(vars).length === 0) {
    return { ...FALLBACK_THEME_VARS };
  }
  return vars;
}

function escapeInlineScriptJson(value: unknown): string {
  return JSON.stringify(value)
    .replace(/</g, '\\u003c')
    .replace(/>/g, '\\u003e')
    .replace(/&/g, '\\u0026')
    .replace(/\u2028/g, '\\u2028')
    .replace(/\u2029/g, '\\u2029');
}

function sanitizeCssVarValue(val: string): string {
  return val.replace(/[{};<>]/g, '').trim();
}

function isValidCssVarKey(k: string): boolean {
  return k === 'color-scheme' || /^--[a-zA-Z0-9_-]+$/.test(k);
}

function buildCssVarsStyleBlock(themeId: ThemeId, cssVars: Record<string, string>): string {
  const declarations = Object.entries(cssVars)
    .filter(([k]) => isValidCssVarKey(k))
    .map(([k, v]) => `${k}: ${sanitizeCssVarValue(v)};`)
    .join('\n  ');
  const safeTheme = themeId.replace(/[^a-z0-9_-]/gi, '');
  return `<style id="keel-ext-theme-vars" data-theme="${safeTheme}">\n:root {\n  ${declarations}\n}\nhtml, body {\n  margin: 0;\n  padding: 0;\n  background: var(--surface-panel, #fff);\n  color: var(--ink-primary, #111);\n  font-family: var(--font-sans, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif);\n}\n</style>`;
}

export interface BuildExtensionPanelSrcDocOptions {
  extId: string;
  panelId: string;
  bridgeNonce: string;
  themeId: ThemeId;
  cssVars: Record<string, string>;
  htmlContent: string;
}

// Strictly match ONLY comment-free, well-formed leading `<!doctype html><html><head>` using
// WHATWG HTML5 ASCII whitespace (`[ \t\n\r\f]`, NEVER JS `\s` which matches NBSP/VT/BOM/U+3000
// and would cause HTML5 tree construction to implicitly enter <body> where <meta CSP> is ignored)
// and attributes containing ZERO `<`, `>`, or NUL characters. Anything else falls through to the
// byte-0 prepended hardened `<head>`.
const HTML5_WS = '[ \\t\\n\\r\\f]';
const SAFE_ATTR_PATTERN = `(?:${HTML5_WS}+[a-zA-Z_:][-a-zA-Z0-9_:.]*(?:${HTML5_WS}*=${HTML5_WS}*(?:"[^"<>\\0]*"|'[^'<>\\0]*'|[^ \\t\\n\\r\\f"'=<>\`\\0/]+))?)*`;
const STRICT_LEADING_HEAD_RE = new RegExp(
  `^${HTML5_WS}*(?:<!doctype${HTML5_WS}+html${HTML5_WS}*>${HTML5_WS}*)?(?:<html${SAFE_ATTR_PATTERN}${HTML5_WS}*>${HTML5_WS}*)?<head${SAFE_ATTR_PATTERN}${HTML5_WS}*>`,
  'i',
);

/**
 * Constructs a self-contained HTML document for an isolated sandboxed extension iframe.
 * Guarantees `<meta http-equiv="Content-Security-Policy" ... connect-src 'none' ...>` is parsed
 * strictly before ANY extension script, HTML comment trick, or quoted-`>` attribute smuggling.
 */
export function buildExtensionPanelSrcDoc(opts: BuildExtensionPanelSrcDocOptions): string {
  const cspMeta =
    `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';">`;
  const themeStyle = buildCssVarsStyleBlock(opts.themeId, opts.cssVars);
  const bridgeMeta = {
    channel: EXTENSION_PANEL_CHANNEL,
    nonce: opts.bridgeNonce,
    extId: opts.extId,
    panelId: opts.panelId,
    themeId: opts.themeId,
  };
  const bridgeScript = `<script>(function(){
  "use strict";
  var meta = Object.freeze(${escapeInlineScriptJson(bridgeMeta)});
  try {
    Object.defineProperty(window, "__KEEL_EXT_BRIDGE__", { value: meta, writable: false, configurable: false });
  } catch (_e) {
    window.__KEEL_EXT_BRIDGE__ = meta;
  }
  document.documentElement.dataset.theme = meta.themeId;
  document.documentElement.dataset.keelExtId = meta.extId;
  document.documentElement.dataset.keelPanelId = meta.panelId;
  function applyCssVars(themeId, vars) {
    if (typeof themeId === "string" && themeId) {
      document.documentElement.dataset.theme = themeId;
    }
    if (!vars || typeof vars !== "object") return;
    var rootStyle = document.documentElement.style;
    var keys = Object.keys(vars);
    for (var i = 0; i < keys.length; i++) {
      var k = keys[i];
      var v = vars[k];
      if (typeof v !== "string") continue;
      if (k === "color-scheme") {
        rootStyle.colorScheme = v;
      } else if (/^--[a-zA-Z0-9_-]+$/.test(k)) {
        rootStyle.setProperty(k, v);
      }
    }
  }
  window.addEventListener("message", function(ev) {
    var d = ev && ev.data;
    if (!d || d.channel !== meta.channel || d.nonce !== meta.nonce) return;
    if (d.kind === "host.init" || d.kind === "theme.sync") {
      applyCssVars(d.themeId, d.cssVars);
    }
  });
})();</script>`;

  const headInject = `${cspMeta}\n${themeStyle}\n${bridgeScript}`;
  const raw = (opts.htmlContent || '').replace(/^\uFEFF/, '');

  const leadingHeadMatch = STRICT_LEADING_HEAD_RE.exec(raw);
  if (leadingHeadMatch) {
    const prefix = leadingHeadMatch[0];
    const rest = raw.slice(prefix.length);
    return `${prefix}\n${headInject}\n${rest}`;
  }

  // Hardened byte-0 fallback: ensures CSP <meta> is the very first element parsed before ANY content
  return `<!doctype html><html><head><meta charset="utf-8">\n${headInject}\n</head><body>${raw}</body></html>`;
}

/* ── Status Bar Rate Throttler (<= 2 updates / second, monotonic clock) ── */

function defaultMonotonicNow(): number {
  if (typeof performance !== 'undefined' && typeof performance.now === 'function') {
    return performance.now();
  }
  return Date.now();
}

export class StatusBarThrottle {
  private readonly minIntervalMs: number;
  private readonly windowMs: number;
  private readonly maxPerWindow: number;
  private readonly now: () => number;
  private readonly scheduleTimer: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  private readonly cancelTimer: (handle: ReturnType<typeof setTimeout>) => void;

  private deliveredTimestamps: number[] = [];
  private pendingValue: ExtensionStatusBarItemPayload | null = null;
  private pendingTimer: ReturnType<typeof setTimeout> | null = null;
  private onDeliver: (item: ExtensionStatusBarItemPayload) => void;

  constructor(
    onDeliver: (item: ExtensionStatusBarItemPayload) => void,
    opts?: {
      minIntervalMs?: number;
      windowMs?: number;
      maxPerWindow?: number;
      now?: () => number;
      scheduleTimer?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
      cancelTimer?: (handle: ReturnType<typeof setTimeout>) => void;
    },
  ) {
    this.onDeliver = onDeliver;
    this.minIntervalMs = opts?.minIntervalMs ?? STATUS_BAR_MIN_INTERVAL_MS;
    this.windowMs = opts?.windowMs ?? STATUS_BAR_WINDOW_MS;
    this.maxPerWindow = opts?.maxPerWindow ?? STATUS_BAR_MAX_PER_WINDOW;
    this.now = opts?.now ?? defaultMonotonicNow;
    this.scheduleTimer = opts?.scheduleTimer ?? ((fn, ms) => setTimeout(fn, ms));
    this.cancelTimer = opts?.cancelTimer ?? ((h) => clearTimeout(h));
  }

  private prune(nowMs: number): void {
    const last = this.deliveredTimestamps[this.deliveredTimestamps.length - 1];
    if (last !== undefined && nowMs < last) {
      // Defensive recovery if an injected wall clock ever moves backwards
      this.deliveredTimestamps = [];
      return;
    }
    const cutoff = nowMs - this.windowMs;
    while (this.deliveredTimestamps.length > 0 && this.deliveredTimestamps[0] <= cutoff) {
      this.deliveredTimestamps.shift();
    }
  }

  private computeWaitMs(nowMs: number): number {
    this.prune(nowMs);
    let waitMs = 0;
    const last = this.deliveredTimestamps[this.deliveredTimestamps.length - 1];
    if (last !== undefined) {
      const sinceLast = nowMs - last;
      if (sinceLast < this.minIntervalMs) {
        waitMs = Math.max(waitMs, this.minIntervalMs - sinceLast);
      }
    }
    if (this.deliveredTimestamps.length >= this.maxPerWindow) {
      const oldest = this.deliveredTimestamps[0];
      waitMs = Math.max(waitMs, oldest + this.windowMs - nowMs);
    }
    return waitMs;
  }

  push(item: ExtensionStatusBarItemPayload): boolean {
    const nowMs = this.now();
    const waitMs = this.computeWaitMs(nowMs);
    if (waitMs <= 0) {
      if (this.pendingTimer !== null) {
        this.cancelTimer(this.pendingTimer);
        this.pendingTimer = null;
      }
      this.pendingValue = null;
      this.deliveredTimestamps.push(nowMs);
      this.onDeliver(item);
      return true;
    }

    this.pendingValue = item;
    if (this.pendingTimer === null) {
      this.pendingTimer = this.scheduleTimer(() => {
        this.pendingTimer = null;
        if (!this.pendingValue) return;
        const next = this.pendingValue;
        this.pendingValue = null;
        this.push(next);
      }, waitMs);
    }
    return false;
  }

  dispose(): void {
    if (this.pendingTimer !== null) {
      this.cancelTimer(this.pendingTimer);
      this.pendingTimer = null;
    }
    this.pendingValue = null;
  }
}

/* ── Worker & Panel Host Abstraction (Injectable for Node Unit Tests) ── */

export interface WorkerLike {
  postMessage: (msg: unknown) => void;
  terminate: () => void;
  onmessage: ((ev: { data: unknown }) => void) | null;
  onerror: ((ev: unknown) => void) | null;
}

export interface PanelWindowLike {
  postMessage: (msg: unknown, targetOrigin: string) => void;
}

export interface ExtensionHostIpcBridge {
  extReadBundle: (req: ExtReadBundleRequest) => Promise<ExtBundlePayload>;
  extHostCall: (req: ExtHostCallRequest) => Promise<ExtHostCallResponse>;
}

export interface ExtensionHostRuntimeOptions {
  ipcBridge: ExtensionHostIpcBridge;
  workerFactory?: (extId: string, scriptSource: string) => WorkerLike;
  createNonce?: () => string;
  now?: () => number;
  hasUserActivation?: () => boolean;
  deactivateTimeoutMs?: number;
  requestTimeoutMs?: number;
  onOpenSettings?: (extId: string) => void;
  onWorkerLog?: (extId: string, level: 'info' | 'warn' | 'error', message: string) => void;
  onReloadStateChanged?: (extId: string, revision: number, reconsentRequired: boolean) => void;
  onStatusBarChange?: (items: ExtensionStatusBarState[]) => void;
}

interface WorkerInstanceRecord {
  extId: string;
  version: string;
  bundleSha256: string;
  worker: WorkerLike;
  ready: boolean;
  initPayload: HostToWorkerEnvelope;
  statusThrottle: StatusBarThrottle;
  deactivating: boolean;
  deactivateTimer: ReturnType<typeof setTimeout> | null;
  finishDeactivate: (() => void) | null;
  lastDeliveredGrantsJson: string | null;
}

interface PanelRegistration {
  extId: string;
  panelId: string;
  bridgeNonce: string;
  iframeWindow: PanelWindowLike;
  ready: boolean;
  initSent: boolean;
}

interface PendingPanelRequest {
  extId: string;
  panelId: string;
  originalRequestId: string;
  timer: ReturnType<typeof setTimeout>;
}

interface PendingCommandRequest {
  extId: string;
  resolve: (value: unknown) => void;
  reject: (err: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

function defaultWorkerFactory(extId: string, scriptSource: string): WorkerLike {
  const wrapped = buildSandboxedWorkerSource(scriptSource);
  const blob = new Blob([wrapped], {
    type: 'application/javascript',
  });
  const blobUrl = URL.createObjectURL(blob);
  const worker = new Worker(blobUrl, { name: `keel-ext:${extId}` });
  URL.revokeObjectURL(blobUrl);
  return worker as unknown as WorkerLike;
}

function defaultHasUserActivation(): boolean {
  if (typeof navigator === 'undefined') return true;
  const ua = (navigator as Navigator & { userActivation?: { isActive?: boolean } }).userActivation;
  if (!ua) return true;
  return Boolean(ua.isActive);
}

export class ExtensionHostRuntime {
  private readonly ipcBridge: ExtensionHostIpcBridge;
  private readonly workerFactory: (extId: string, scriptSource: string) => WorkerLike;
  private readonly createNonce: () => string;
  private readonly now: () => number;
  private readonly checkUserActivation: () => boolean;
  private readonly deactivateTimeoutMs: number;
  private readonly requestTimeoutMs: number;
  private readonly onOpenSettingsCb?: (extId: string) => void;
  private readonly onWorkerLogCb?: (
    extId: string,
    level: 'info' | 'warn' | 'error',
    message: string,
  ) => void;
  private readonly onReloadStateChangedCb?: (
    extId: string,
    revision: number,
    reconsentRequired: boolean,
  ) => void;
  private readonly onStatusBarChangeCb?: (items: ExtensionStatusBarState[]) => void;

  private disposed = false;
  private lifecycleEpoch = 0;
  private descriptors = new Map<string, ExtensionDescriptor>();
  private workers = new Map<string, WorkerInstanceRecord>();
  private workerEpochs = new Map<string, number>();
  private opChains = new Map<string, Promise<void>>();
  private panels = new Map<string, PanelRegistration>();
  private pendingPanelRequests = new Map<string, PendingPanelRequest>();
  private pendingCommandRequests = new Map<string, PendingCommandRequest>();
  private statusBarByExt = new Map<string, ExtensionStatusBarState>();
  private panelRevisions = new Map<string, number>();
  private currentThemeId: ThemeId = 'geist';
  private currentCssVars: Record<string, string> = extractThemeCssVars();
  private listeners = new Set<() => void>();
  private panelRevisionListeners = new Set<() => void>();
  private routedSeq = 0;

  constructor(opts: ExtensionHostRuntimeOptions) {
    this.ipcBridge = opts.ipcBridge;
    this.workerFactory = opts.workerFactory ?? defaultWorkerFactory;
    this.createNonce = opts.createNonce ?? generateBridgeNonce;
    this.now = opts.now ?? defaultMonotonicNow;
    this.checkUserActivation = opts.hasUserActivation ?? defaultHasUserActivation;
    this.deactivateTimeoutMs = opts.deactivateTimeoutMs ?? WORKER_DEACTIVATE_TIMEOUT_MS;
    this.requestTimeoutMs = opts.requestTimeoutMs ?? WORKER_REQUEST_TIMEOUT_MS;
    this.onOpenSettingsCb = opts.onOpenSettings;
    this.onWorkerLogCb = opts.onWorkerLog;
    this.onReloadStateChangedCb = opts.onReloadStateChanged;
    this.onStatusBarChangeCb = opts.onStatusBarChange;
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  /**
   * Dedicated subscription fired ONLY when an extension's panel reload revision changes.
   * Decouples ExtensionStagePanel from high-frequency statusBar / worker state updates.
   */
  subscribePanelRevisions(listener: () => void): () => void {
    this.panelRevisionListeners.add(listener);
    return () => {
      this.panelRevisionListeners.delete(listener);
    };
  }

  private emitChange(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }

  private emitPanelRevisionChange(): void {
    for (const listener of this.panelRevisionListeners) {
      listener();
    }
  }

  private bumpWorkerEpoch(extId: string): number {
    const next = (this.workerEpochs.get(extId) ?? 0) + 1;
    this.workerEpochs.set(extId, next);
    return next;
  }

  private enqueueWorkerOp(extId: string, op: () => Promise<void>): Promise<void> {
    const prev = this.opChains.get(extId) ?? Promise.resolve();
    const run = prev.catch(() => {}).then(op);
    const tail = run.catch(() => {});
    this.opChains.set(extId, tail);
    void tail.finally(() => {
      if (this.opChains.get(extId) === tail) {
        this.opChains.delete(extId);
      }
    });
    return run;
  }

  getPanelRevision(extId: string): number {
    return this.panelRevisions.get(extId) ?? 0;
  }

  getStatusBarItems(): ExtensionStatusBarState[] {
    return Array.from(this.statusBarByExt.values()).filter(
      (item) => item.visible !== false && item.text.trim().length > 0,
    );
  }

  getActiveStatusBarItem(): ExtensionStatusBarState | null {
    const visible = this.getStatusBarItems();
    if (visible.length === 0) return null;
    return visible.sort((a, b) => b.updatedAtMs - a.updatedAtMs)[0] ?? null;
  }

  hasRunningWorker(extId: string): boolean {
    return this.workers.has(extId);
  }

  /**
   * Synchronizes the runtime with the authoritative ExtensionDescriptor list from Rust.
   * Automatically starts workers for newly enabled+granted extensions and stops disabled/pending ones.
   */
  async syncDescriptors(list: ReadonlyArray<ExtensionDescriptor>): Promise<void> {
    if (this.disposed) return;
    const nextIds = new Set<string>();
    const toStart: ExtensionDescriptor[] = [];
    const toStop: string[] = [];

    for (const desc of list) {
      nextIds.add(desc.id);
      this.descriptors.set(desc.id, desc);
      const needsWorker =
        desc.sourceKind !== 'builtin' &&
        isExtensionRunnable(desc) &&
        Boolean(desc.manifest?.entry.worker);

      const running = this.workers.get(desc.id);
      if (needsWorker) {
        if (!running || (desc.bundleSha256 && running.bundleSha256 !== desc.bundleSha256)) {
          toStart.push(desc);
        }
      } else if (running || this.opChains.has(desc.id)) {
        toStop.push(desc.id);
      } else if (this.statusBarByExt.has(desc.id) && !isExtensionRunnable(desc)) {
        this.clearStatusBarForExtension(desc.id);
      }
    }

    for (const existingId of Array.from(this.descriptors.keys())) {
      if (!nextIds.has(existingId)) {
        this.descriptors.delete(existingId);
        toStop.push(existingId);
      }
    }

    await Promise.all(toStop.map((id) => this.stopWorker(id)));
    await Promise.all(toStart.map((desc) => this.startOrRestartWorker(desc)));
  }

  async startOrRestartWorker(desc: ExtensionDescriptor): Promise<void> {
    if (
      this.disposed ||
      desc.sourceKind === 'builtin' ||
      !isExtensionRunnable(desc) ||
      !desc.manifest?.entry.worker
    ) {
      return;
    }

    const expectedLifecycle = this.lifecycleEpoch;
    const expectedEpoch = this.bumpWorkerEpoch(desc.id);

    await this.enqueueWorkerOp(desc.id, async () => {
      if (
        this.disposed ||
        this.lifecycleEpoch !== expectedLifecycle ||
        this.workerEpochs.get(desc.id) !== expectedEpoch
      ) {
        return;
      }
      const currentDesc = this.descriptors.get(desc.id) ?? desc;
      if (!isExtensionRunnable(currentDesc) || !currentDesc.manifest?.entry.worker) {
        await this.stopWorkerInner(desc.id);
        return;
      }

      const existing = this.workers.get(desc.id);
      if (existing && currentDesc.bundleSha256 && existing.bundleSha256 === currentDesc.bundleSha256) {
        return;
      }

      if (existing) {
        await this.stopWorkerInner(desc.id);
        if (
          this.disposed ||
          this.lifecycleEpoch !== expectedLifecycle ||
          this.workerEpochs.get(desc.id) !== expectedEpoch
        ) {
          return;
        }
      }

      const bundle = await this.ipcBridge.extReadBundle({
        extId: currentDesc.id,
        target: 'worker',
      });
      if (
        this.disposed ||
        this.lifecycleEpoch !== expectedLifecycle ||
        this.workerEpochs.get(currentDesc.id) !== expectedEpoch
      ) {
        return;
      }

      const settings = await this.fetchExtensionSettings(currentDesc);
      if (
        this.disposed ||
        this.lifecycleEpoch !== expectedLifecycle ||
        this.workerEpochs.get(currentDesc.id) !== expectedEpoch
      ) {
        return;
      }

      const latestAfterFetch = this.descriptors.get(currentDesc.id) ?? currentDesc;
      if (!isExtensionRunnable(latestAfterFetch)) return;

      const grantedCaps = latestAfterFetch.grantedCapabilities.map((c) => c.kind);
      const worker = this.workerFactory(latestAfterFetch.id, bundle.content);
      const initPayload: HostToWorkerEnvelope = {
        channel: EXTENSION_WORKER_CHANNEL,
        kind: 'worker.init',
        extId: latestAfterFetch.id,
        version: latestAfterFetch.version,
        grantedCapabilities: grantedCaps,
        settings,
      };
      const statusThrottle = new StatusBarThrottle(
        (item) => {
          this.applyStatusBarUpdate(latestAfterFetch.id, latestAfterFetch.name, item);
        },
        { now: this.now },
      );
      const record: WorkerInstanceRecord = {
        extId: latestAfterFetch.id,
        version: latestAfterFetch.version,
        // Store whole-bundle descriptor SHA first so syncDescriptors compares apples-to-apples
        bundleSha256: latestAfterFetch.bundleSha256 || bundle.sha256 || '',
        worker,
        ready: false,
        initPayload,
        statusThrottle,
        deactivating: false,
        deactivateTimer: null,
        finishDeactivate: null,
        lastDeliveredGrantsJson: JSON.stringify(latestAfterFetch.approvedOrigins ?? []),
      };
      this.workers.set(latestAfterFetch.id, record);

      worker.onmessage = (ev) => {
        this.handleWorkerMessage(latestAfterFetch.id, record, ev.data);
      };
      worker.onerror = (err) => {
        this.onWorkerLogCb?.(latestAfterFetch.id, 'error', `Worker error: ${String(err)}`);
      };

      this.postToWorker(record, initPayload);
      this.emitChange();
    });
  }

  async stopWorker(extId: string): Promise<void> {
    // Synchronously invalidate any in-flight startOrRestartWorker so it cannot spawn a zombie Worker
    this.bumpWorkerEpoch(extId);
    await this.enqueueWorkerOp(extId, async () => {
      await this.stopWorkerInner(extId);
    });
  }

  private async stopWorkerInner(extId: string): Promise<void> {
    const record = this.workers.get(extId);
    if (!record) {
      this.clearStatusBarForExtension(extId);
      return;
    }
    this.workers.delete(extId);
    this.clearStatusBarForExtension(extId);
    this.rejectInFlightRequestsForExtension(extId, 'Extension worker stopped');
    await this.terminateWorkerRecord(record);
    this.emitChange();
  }

  private async terminateWorkerRecord(record: WorkerInstanceRecord): Promise<void> {
    record.deactivating = true;
    record.statusThrottle.dispose();

    try {
      record.worker.postMessage({
        channel: EXTENSION_WORKER_CHANNEL,
        kind: 'worker.deactivate',
      } satisfies HostToWorkerEnvelope);
    } catch {
      // Worker may already be closed
    }

    await new Promise<void>((resolve) => {
      let settled = false;
      const finish = () => {
        if (settled) return;
        settled = true;
        record.finishDeactivate = null;
        if (record.deactivateTimer !== null) {
          clearTimeout(record.deactivateTimer);
          record.deactivateTimer = null;
        }
        try {
          record.worker.terminate();
        } catch {
          // Ignore double terminate
        }
        record.worker.onmessage = null;
        record.worker.onerror = null;
        resolve();
      };
      record.finishDeactivate = finish;
      const waitMs = Math.min(this.deactivateTimeoutMs, WORKER_DEACTIVATE_TIMEOUT_MS);
      if (waitMs <= 0) {
        finish();
        return;
      }
      record.deactivateTimer = setTimeout(finish, waitMs);
    });
  }

  async handleReloadedEvent(
    ev: ExtReloadedEvent,
    updatedDescriptor?: ExtensionDescriptor,
  ): Promise<void> {
    if (this.disposed) return;
    const expectedLifecycle = this.lifecycleEpoch;
    if (updatedDescriptor) {
      this.descriptors.set(ev.extId, updatedDescriptor);
    }
    const desc = updatedDescriptor ?? this.descriptors.get(ev.extId);

    // Always stop the old worker first; only increment panelRevisions AFTER the new worker
    // (or reconsent block) is fully settled so the refreshed iframe never races a missing worker.
    await this.stopWorker(ev.extId);
    if (this.disposed || this.lifecycleEpoch !== expectedLifecycle) return;

    if (!ev.reconsentRequired && desc && isExtensionRunnable(desc) && desc.manifest?.entry.worker) {
      await this.startOrRestartWorker(desc);
      if (this.disposed || this.lifecycleEpoch !== expectedLifecycle) return;
    }

    const nextRev = (this.panelRevisions.get(ev.extId) ?? 0) + 1;
    this.panelRevisions.set(ev.extId, nextRev);
    this.onReloadStateChangedCb?.(ev.extId, nextRev, ev.reconsentRequired);
    this.emitPanelRevisionChange();
    this.emitChange();
  }

  async handleRemovedEvent(ev: ExtRemovedEvent): Promise<void> {
    const expectedLifecycle = this.lifecycleEpoch;
    await this.stopWorker(ev.extId);
    if (this.disposed || this.lifecycleEpoch !== expectedLifecycle) return;
    if (!ev.hasFallback) {
      this.descriptors.delete(ev.extId);
    }
    const nextRev = (this.panelRevisions.get(ev.extId) ?? 0) + 1;
    this.panelRevisions.set(ev.extId, nextRev);
    this.emitPanelRevisionChange();
    this.emitChange();
  }

  handleGrantsUpdated(extId: string, approvedOrigins: ApprovedOriginEntry[]): void {
    const desc = this.descriptors.get(extId);
    if (desc) {
      this.descriptors.set(extId, { ...desc, approvedOrigins });
    }
    const record = this.workers.get(extId);
    if (!record) return;
    const serialized = JSON.stringify(approvedOrigins);
    if (record.lastDeliveredGrantsJson === serialized) return;
    record.lastDeliveredGrantsJson = serialized;
    this.postToWorker(record, {
      channel: EXTENSION_WORKER_CHANNEL,
      kind: 'grants.changed',
      approvedOrigins,
    });
  }

  handleSettingsChanged(ev: ExtSettingsChangedEvent): void {
    const value = ev.settings[ev.key];
    const record = this.workers.get(ev.extId);
    if (record) {
      this.postToWorker(record, {
        channel: EXTENSION_WORKER_CHANNEL,
        kind: 'settings.changed',
        key: ev.key,
        value,
        settings: ev.settings,
      });
    }
    for (const panel of this.panels.values()) {
      if (panel.extId !== ev.extId) continue;
      this.postToPanel(panel, {
        channel: EXTENSION_PANEL_CHANNEL,
        nonce: panel.bridgeNonce,
        kind: 'settings.changed',
        key: ev.key,
        value,
        settings: ev.settings,
      });
    }
  }

  syncTheme(themeId: ThemeId, cssVars?: Record<string, string>): void {
    this.currentThemeId = themeId;
    this.currentCssVars = cssVars ?? extractThemeCssVars();
    for (const panel of this.panels.values()) {
      this.postToPanel(panel, {
        channel: EXTENSION_PANEL_CHANNEL,
        nonce: panel.bridgeNonce,
        kind: 'theme.sync',
        themeId: this.currentThemeId,
        cssVars: this.currentCssVars,
      });
    }
  }

  /* ── Panel Registration & Sandboxed postMessage Bridge ── */

  registerPanel(opts: {
    extId: string;
    panelId: string;
    iframeWindow: PanelWindowLike;
    bridgeNonce?: string;
  }): { panelId: string; bridgeNonce: string } {
    const bridgeNonce = opts.bridgeNonce ?? this.createNonce();
    const existing = this.panels.get(opts.panelId);
    if (
      existing &&
      existing.extId === opts.extId &&
      existing.iframeWindow === opts.iframeWindow &&
      existing.bridgeNonce === bridgeNonce
    ) {
      return { panelId: existing.panelId, bridgeNonce: existing.bridgeNonce };
    }
    const reg: PanelRegistration = {
      extId: opts.extId,
      panelId: opts.panelId,
      bridgeNonce,
      iframeWindow: opts.iframeWindow,
      ready: false,
      initSent: false,
    };
    this.panels.set(opts.panelId, reg);
    return { panelId: opts.panelId, bridgeNonce };
  }

  unregisterPanel(panelId: string): void {
    const reg = this.panels.get(panelId);
    if (!reg) return;
    this.panels.delete(panelId);

    // Clear all pending request timers tied to this panel so zero timers leak on panel close/reload
    for (const [routedId, pending] of Array.from(this.pendingPanelRequests.entries())) {
      if (pending.panelId === panelId) {
        clearTimeout(pending.timer);
        this.pendingPanelRequests.delete(routedId);
      }
    }

    const workerRec = this.workers.get(reg.extId);
    if (workerRec) {
      this.postToWorker(workerRec, {
        channel: EXTENSION_WORKER_CHANNEL,
        kind: 'panel.closed',
        panelId,
      });
    }
  }

  async sendPanelInit(panelId: string, opts?: { onlyIfNotSent?: boolean }): Promise<void> {
    const panel = this.panels.get(panelId);
    if (!panel) return;
    if (opts?.onlyIfNotSent && panel.initSent) return;
    panel.initSent = true;

    const desc = this.descriptors.get(panel.extId);
    const settings = desc ? await this.fetchExtensionSettings(desc) : {};
    // Re-check panel is still mounted and unchanged after async settings fetch
    if (this.panels.get(panelId) !== panel) return;

    const latestDesc = this.descriptors.get(panel.extId) ?? desc;
    const grantedCapabilities = latestDesc?.grantedCapabilities.map((c) => c.kind) ?? [];
    this.postToPanel(panel, {
      channel: EXTENSION_PANEL_CHANNEL,
      nonce: panel.bridgeNonce,
      kind: 'host.init',
      extId: panel.extId,
      panelId: panel.panelId,
      grantedCapabilities,
      themeId: this.currentThemeId,
      cssVars: this.currentCssVars,
      settings,
    });
  }

  /**
   * Handles incoming window `message` events from sandboxed extension panel iframes.
   * Enforces the strict triple invariant:
   *   1) event.source === registered iframe.contentWindow
   *   2) event.data.channel === 'keel-ext-panel-v1'
   *   3) event.data.nonce === panel.bridgeNonce
   * Returns true if the message matched a registered panel, false if dropped.
   */
  handlePanelMessage(event: { source: unknown; data: unknown }): boolean {
    const data = event.data as Partial<PanelToHostEnvelope> | null | undefined;
    if (!data || typeof data !== 'object') return false;
    if (data.channel !== EXTENSION_PANEL_CHANNEL) return false;
    if (typeof data.nonce !== 'string' || !data.nonce) return false;
    if (!event.source) return false;

    let matchedPanel: PanelRegistration | null = null;
    for (const panel of this.panels.values()) {
      if (panel.iframeWindow === event.source && panel.bridgeNonce === data.nonce) {
        matchedPanel = panel;
        break;
      }
    }
    if (!matchedPanel) return false;

    const measured = measureSafeJsonPayload(data, MAX_EXT_POST_MESSAGE_BYTES);
    if (!measured.ok) {
      const reqId =
        'requestId' in data && typeof data.requestId === 'string' ? data.requestId : null;
      if (reqId) {
        this.postToPanel(matchedPanel, {
          channel: EXTENSION_PANEL_CHANNEL,
          nonce: matchedPanel.bridgeNonce,
          kind: 'rpc.response',
          requestId: reqId,
          ok: false,
          error: {
            code:
              measured.reason === 'non_json'
                ? EXT_ERROR_CODES.INVALID_PARAMS
                : EXT_ERROR_CODES.QUOTA_EXCEEDED,
            message:
              measured.reason === 'non_json'
                ? 'postMessage payload must be pure JSON-compatible data'
                : `postMessage payload (${measured.byteLength} B) exceeds 256 KiB limit`,
          },
        });
      }
      return true;
    }

    const msg = data as PanelToHostEnvelope;
    if (msg.kind === 'panel.ready') {
      matchedPanel.ready = true;
      void this.sendPanelInit(matchedPanel.panelId);
      return true;
    }

    if (msg.kind === 'ui.openSettings') {
      this.onOpenSettingsCb?.(matchedPanel.extId);
      return true;
    }

    if (msg.kind === 'host.call') {
      void this.handlePanelHostCall(matchedPanel, msg);
      return true;
    }

    if (msg.kind === 'plugin.request') {
      void this.forwardPanelRequestToWorker(matchedPanel, msg);
      return true;
    }

    return false;
  }

  async invokeWorkerCommand(extId: string, commandId: string, args?: unknown): Promise<unknown> {
    let record = this.workers.get(extId);
    while (!record && !this.disposed && this.opChains.has(extId)) {
      await this.opChains.get(extId);
      record = this.workers.get(extId);
    }
    if (!record) {
      throw new Error(`Extension worker is not running: ${extId}`);
    }
    const requestId = `cmd-${++this.routedSeq}-${this.createNonce().slice(0, 8)}`;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingCommandRequests.delete(requestId);
        reject(new Error(`Extension command timed out: ${commandId}`));
      }, this.requestTimeoutMs);

      this.pendingCommandRequests.set(requestId, { extId, resolve, reject, timer });
      const ok = this.postToWorker(record!, {
        channel: EXTENSION_WORKER_CHANNEL,
        kind: 'command.invoke',
        requestId,
        commandId,
        args,
      });
      if (!ok) {
        clearTimeout(timer);
        this.pendingCommandRequests.delete(requestId);
        reject(new Error(`${EXT_ERROR_CODES.QUOTA_EXCEEDED}: command payload exceeds 256 KiB`));
      }
    });
  }

  /**
   * Re-arms the runtime after a simulated React StrictMode unmount/remount cycle.
   * Advances `lifecycleEpoch` so any asynchronously settling `dispose()` from the previous mount
   * can NEVER clear panels, listeners, or workers registered by the new mount.
   */
  reopen(): void {
    this.lifecycleEpoch += 1;
    this.disposed = false;
  }

  async dispose(): Promise<void> {
    // Perform ALL shared-collection detachment & invalidation SYNCHRONOUSLY before the first await
    // so a synchronous `void runtime.dispose(); runtime.reopen();` (React StrictMode) never has its
    // newly mounted panels, listeners, or workers wiped out when this promise resumes.
    this.lifecycleEpoch += 1;
    this.disposed = true;

    for (const extId of Array.from(this.descriptors.keys())) {
      this.bumpWorkerEpoch(extId);
    }
    for (const extId of Array.from(this.workers.keys())) {
      this.bumpWorkerEpoch(extId);
    }

    const workersToStop = Array.from(this.workers.values());
    this.workers.clear();
    this.panels.clear();
    this.statusBarByExt.clear();
    this.listeners.clear();
    this.panelRevisionListeners.clear();

    for (const [id, pending] of Array.from(this.pendingPanelRequests.entries())) {
      clearTimeout(pending.timer);
      this.pendingPanelRequests.delete(id);
    }
    for (const [id, pending] of Array.from(this.pendingCommandRequests.entries())) {
      clearTimeout(pending.timer);
      this.pendingCommandRequests.delete(id);
      pending.reject(new Error('ExtensionHostRuntime disposed'));
    }

    const activeChains = Array.from(this.opChains.values());
    await Promise.all([
      ...workersToStop.map((rec) => this.terminateWorkerRecord(rec)),
      ...activeChains.map((p) => p.catch(() => {})),
    ]);
  }

  /* ── Internal Routing & Helpers ── */

  private async handlePanelHostCall(
    panel: PanelRegistration,
    msg: Extract<PanelToHostEnvelope, { kind: 'host.call' }>,
  ): Promise<void> {
    if (!PANEL_ALLOWED_HOST_METHODS.has(msg.method)) {
      this.postToPanel(panel, {
        channel: EXTENSION_PANEL_CHANNEL,
        nonce: panel.bridgeNonce,
        kind: 'rpc.response',
        requestId: msg.requestId,
        ok: false,
        error: {
          code: EXT_ERROR_CODES.CAPABILITY_DENIED,
          message: `Panel surface is not allowed to invoke ${msg.method}`,
        },
      });
      return;
    }

    // Do not blindly trust spoofed userGesture from an untrusted iframe; require real user activation
    const effectiveUserGesture =
      msg.method === 'shell.openExternal'
        ? Boolean(msg.userGesture) && this.checkUserActivation()
        : Boolean(msg.userGesture);

    if (msg.method === 'shell.openExternal' && !effectiveUserGesture) {
      this.postToPanel(panel, {
        channel: EXTENSION_PANEL_CHANNEL,
        nonce: panel.bridgeNonce,
        kind: 'rpc.response',
        requestId: msg.requestId,
        ok: false,
        error: {
          code: EXT_ERROR_CODES.USER_GESTURE_REQUIRED,
          message: 'shell.openExternal requires active user gesture',
        },
      });
      return;
    }

    try {
      const resp = await this.ipcBridge.extHostCall({
        extId: panel.extId,
        caller: 'panel',
        requestId: msg.requestId,
        method: msg.method,
        params: msg.params,
        userGesture: effectiveUserGesture,
      });
      if (this.panels.get(panel.panelId) !== panel) return;
      this.postToPanel(panel, {
        channel: EXTENSION_PANEL_CHANNEL,
        nonce: panel.bridgeNonce,
        kind: 'rpc.response',
        requestId: msg.requestId,
        ok: resp.ok,
        result: resp.result,
        error: resp.error,
      });
    } catch (err) {
      if (this.panels.get(panel.panelId) !== panel) return;
      this.postToPanel(panel, {
        channel: EXTENSION_PANEL_CHANNEL,
        nonce: panel.bridgeNonce,
        kind: 'rpc.response',
        requestId: msg.requestId,
        ok: false,
        error: {
          code: EXT_ERROR_CODES.INTERNAL,
          message: err instanceof Error ? err.message : String(err),
        },
      });
    }
  }

  private async forwardPanelRequestToWorker(
    panel: PanelRegistration,
    msg: Extract<PanelToHostEnvelope, { kind: 'plugin.request' }>,
  ): Promise<void> {
    let workerRec = this.workers.get(panel.extId);
    while (!workerRec && !this.disposed && this.opChains.has(panel.extId)) {
      await this.opChains.get(panel.extId);
      if (this.panels.get(panel.panelId) !== panel) return;
      workerRec = this.workers.get(panel.extId);
    }

    if (!workerRec) {
      this.postToPanel(panel, {
        channel: EXTENSION_PANEL_CHANNEL,
        nonce: panel.bridgeNonce,
        kind: 'rpc.response',
        requestId: msg.requestId,
        ok: false,
        error: {
          code: EXT_ERROR_CODES.EXT_DISABLED,
          message: 'Extension worker is not active',
        },
      });
      return;
    }

    let inFlightForExt = 0;
    for (const pending of this.pendingPanelRequests.values()) {
      if (pending.extId === panel.extId) inFlightForExt += 1;
    }
    if (inFlightForExt >= MAX_PENDING_PANEL_REQUESTS_PER_EXT) {
      this.postToPanel(panel, {
        channel: EXTENSION_PANEL_CHANNEL,
        nonce: panel.bridgeNonce,
        kind: 'rpc.response',
        requestId: msg.requestId,
        ok: false,
        error: {
          code: EXT_ERROR_CODES.RATE_LIMITED,
          message: `Too many concurrent panel requests (limit ${MAX_PENDING_PANEL_REQUESTS_PER_EXT})`,
        },
      });
      return;
    }

    const routedId = `pr-${++this.routedSeq}-${this.createNonce().slice(0, 8)}`;
    const timer = setTimeout(() => {
      this.pendingPanelRequests.delete(routedId);
      const targetPanel = this.panels.get(panel.panelId);
      if (targetPanel === panel) {
        this.postToPanel(targetPanel, {
          channel: EXTENSION_PANEL_CHANNEL,
          nonce: targetPanel.bridgeNonce,
          kind: 'rpc.response',
          requestId: msg.requestId,
          ok: false,
          error: {
            code: EXT_ERROR_CODES.NETWORK_TIMEOUT,
            message: `Worker did not respond to ${msg.name} in time`,
          },
        });
      }
    }, this.requestTimeoutMs);

    this.pendingPanelRequests.set(routedId, {
      extId: panel.extId,
      panelId: panel.panelId,
      originalRequestId: msg.requestId,
      timer,
    });

    const envelope: HostToWorkerEnvelope = {
      channel: EXTENSION_WORKER_CHANNEL,
      kind: 'panel.request',
      requestId: routedId,
      panelId: panel.panelId,
      name: msg.name,
      input: msg.input,
    };

    const posted = this.postToWorker(workerRec, envelope);
    if (!posted) {
      this.resolvePendingPanelRequest(panel.extId, routedId, {
        ok: false,
        error: {
          code: EXT_ERROR_CODES.QUOTA_EXCEEDED,
          message: 'Panel request exceeds 256 KiB postMessage limit',
        },
      });
    }
  }

  private handleWorkerMessage(extId: string, record: WorkerInstanceRecord, raw: unknown): void {
    const rawObj = raw as { channel?: unknown; kind?: unknown; requestId?: unknown } | null | undefined;
    if (record.deactivating) {
      if (
        rawObj &&
        typeof rawObj === 'object' &&
        rawObj.channel === EXTENSION_WORKER_CHANNEL &&
        rawObj.kind === 'worker.deactivated'
      ) {
        record.finishDeactivate?.();
      }
      return;
    }
    if (this.workers.get(extId) !== record) return;
    if (!rawObj || typeof rawObj !== 'object' || rawObj.channel !== EXTENSION_WORKER_CHANNEL) return;
    const data = rawObj as Partial<WorkerToHostEnvelope>;

    const measured = measureSafeJsonPayload(data, MAX_EXT_POST_MESSAGE_BYTES);
    if (!measured.ok) {
      const errCode =
        measured.reason === 'non_json'
          ? EXT_ERROR_CODES.INVALID_PARAMS
          : EXT_ERROR_CODES.QUOTA_EXCEEDED;
      const errMsg =
        measured.reason === 'non_json'
          ? 'Worker postMessage payload must be pure JSON-compatible data'
          : `Worker postMessage (${measured.byteLength} B) exceeds 256 KiB limit`;

      if (data.kind === 'host.call' && typeof data.requestId === 'string') {
        this.postToWorker(record, {
          channel: EXTENSION_WORKER_CHANNEL,
          kind: 'rpc.response',
          requestId: data.requestId,
          ok: false,
          error: { code: errCode, message: errMsg },
        });
      } else if (data.kind === 'panel.response' && typeof data.requestId === 'string') {
        this.resolvePendingPanelRequest(extId, data.requestId, {
          ok: false,
          error: { code: errCode, message: errMsg },
        });
      } else if (data.kind === 'command.response' && typeof data.requestId === 'string') {
        this.resolvePendingCommandRequest(extId, data.requestId, {
          ok: false,
          error: { code: errCode, message: errMsg },
        });
      }
      return;
    }

    const msg = data as WorkerToHostEnvelope;
    switch (msg.kind) {
      case 'worker.ready': {
        record.ready = true;
        return;
      }
      case 'host.call': {
        void this.handleWorkerHostCall(extId, record, msg);
        return;
      }
      case 'panel.response': {
        this.resolvePendingPanelRequest(extId, msg.requestId, {
          ok: msg.ok,
          result: msg.result,
          error: msg.error,
        });
        return;
      }
      case 'panel.event': {
        for (const panel of this.panels.values()) {
          if (panel.extId !== extId) continue;
          if (msg.targetPanelId && panel.panelId !== msg.targetPanelId) continue;
          this.postToPanel(panel, {
            channel: EXTENSION_PANEL_CHANNEL,
            nonce: panel.bridgeNonce,
            kind: 'worker.event',
            event: msg.event,
            payload: msg.payload,
          });
        }
        return;
      }
      case 'command.response': {
        this.resolvePendingCommandRequest(extId, msg.requestId, {
          ok: msg.ok,
          result: msg.result,
          error: msg.error,
        });
        return;
      }
      case 'statusBar.update': {
        if (msg.item && typeof msg.item.id === 'string' && typeof msg.item.text === 'string') {
          record.statusThrottle.push(msg.item);
        }
        return;
      }
      case 'worker.log': {
        this.onWorkerLogCb?.(extId, msg.level, msg.message);
        return;
      }
    }
  }

  private async handleWorkerHostCall(
    extId: string,
    record: WorkerInstanceRecord,
    msg: Extract<WorkerToHostEnvelope, { kind: 'host.call' }>,
  ): Promise<void> {
    const responseLimit = resolveWorkerHostResponseLimit(msg.method);
    try {
      const resp = await this.ipcBridge.extHostCall({
        extId,
        caller: 'worker',
        requestId: msg.requestId,
        method: msg.method,
        params: msg.params,
        userGesture: false,
      });
      if (this.workers.get(extId) !== record) return;
      this.postToWorker(
        record,
        {
          channel: EXTENSION_WORKER_CHANNEL,
          kind: 'rpc.response',
          requestId: msg.requestId,
          ok: resp.ok,
          result: resp.result,
          error: resp.error,
        },
        responseLimit,
      );
    } catch (err) {
      if (this.workers.get(extId) !== record) return;
      this.postToWorker(
        record,
        {
          channel: EXTENSION_WORKER_CHANNEL,
          kind: 'rpc.response',
          requestId: msg.requestId,
          ok: false,
          error: {
            code: EXT_ERROR_CODES.INTERNAL,
            message: err instanceof Error ? err.message : String(err),
          },
        },
        responseLimit,
      );
    }
  }

  private resolvePendingPanelRequest(
    senderExtId: string,
    routedRequestId: string,
    payload: { ok: boolean; result?: unknown; error?: { code: string; message: string } },
  ): void {
    const pending = this.pendingPanelRequests.get(routedRequestId);
    // Strict cross-extension ownership check prevents Worker A from hijacking Extension B's panel RPC
    if (!pending || pending.extId !== senderExtId) return;
    this.pendingPanelRequests.delete(routedRequestId);
    clearTimeout(pending.timer);
    const panel = this.panels.get(pending.panelId);
    if (!panel || panel.extId !== senderExtId) return;
    this.postToPanel(panel, {
      channel: EXTENSION_PANEL_CHANNEL,
      nonce: panel.bridgeNonce,
      kind: 'rpc.response',
      requestId: pending.originalRequestId,
      ok: payload.ok,
      result: payload.result,
      error: payload.error,
    });
  }

  private resolvePendingCommandRequest(
    senderExtId: string,
    requestId: string,
    payload: { ok: boolean; result?: unknown; error?: { code?: string; message?: string } },
  ): void {
    const pending = this.pendingCommandRequests.get(requestId);
    if (!pending || pending.extId !== senderExtId) return;
    this.pendingCommandRequests.delete(requestId);
    clearTimeout(pending.timer);
    if (payload.ok) {
      pending.resolve(payload.result);
    } else {
      const codePrefix = payload.error?.code ? `${payload.error.code}: ` : '';
      pending.reject(
        new Error(`${codePrefix}${payload.error?.message ?? 'Extension command failed'}`),
      );
    }
  }

  private rejectInFlightRequestsForExtension(extId: string, reason: string): void {
    for (const [routedId, pending] of Array.from(this.pendingPanelRequests.entries())) {
      if (pending.extId !== extId) continue;
      this.pendingPanelRequests.delete(routedId);
      clearTimeout(pending.timer);
      const panel = this.panels.get(pending.panelId);
      if (panel) {
        this.postToPanel(panel, {
          channel: EXTENSION_PANEL_CHANNEL,
          nonce: panel.bridgeNonce,
          kind: 'rpc.response',
          requestId: pending.originalRequestId,
          ok: false,
          error: { code: EXT_ERROR_CODES.INTERNAL, message: reason },
        });
      }
    }
    for (const [cmdId, pending] of Array.from(this.pendingCommandRequests.entries())) {
      if (pending.extId !== extId) continue;
      this.pendingCommandRequests.delete(cmdId);
      clearTimeout(pending.timer);
      pending.reject(new Error(reason));
    }
  }

  private async fetchExtensionSettings(desc: ExtensionDescriptor): Promise<Record<string, unknown>> {
    const defaults: Record<string, unknown> = {};
    for (const item of desc.manifest?.settings ?? []) {
      defaults[item.key] = item.default;
    }
    const hasSettingsCap = desc.grantedCapabilities.some((c) => c.kind === 'settings:own');
    if (!hasSettingsCap) return defaults;
    try {
      const resp = await this.ipcBridge.extHostCall({
        extId: desc.id,
        caller: 'worker',
        requestId: `init-settings-${this.createNonce().slice(0, 8)}`,
        method: 'settings.get',
        params: {},
      });
      if (resp.ok && resp.result && typeof resp.result === 'object') {
        return { ...defaults, ...(resp.result as Record<string, unknown>) };
      }
    } catch {
      // Fallback to manifest defaults
    }
    return defaults;
  }

  private applyStatusBarUpdate(
    extId: string,
    extName: string,
    item: ExtensionStatusBarItemPayload,
  ): void {
    if (item.visible === false || !item.text.trim()) {
      this.clearStatusBarForExtension(extId);
      return;
    }
    const desc = this.descriptors.get(extId);
    const manifestStatusBar = desc?.manifest?.statusBar;
    this.statusBarByExt.set(extId, {
      extId,
      extName,
      id: item.id,
      text: item.text.slice(0, 64),
      tooltip: (item.tooltip ?? manifestStatusBar?.tooltip)?.slice(0, 160),
      tone: item.tone ?? manifestStatusBar?.tone ?? 'neutral',
      command: item.command ?? manifestStatusBar?.command,
      visible: true,
      updatedAtMs: this.now(),
    });
    const list = this.getStatusBarItems();
    this.onStatusBarChangeCb?.(list);
    this.emitChange();
  }

  private clearStatusBarForExtension(extId: string): void {
    if (!this.statusBarByExt.delete(extId)) return;
    const list = this.getStatusBarItems();
    this.onStatusBarChangeCb?.(list);
    this.emitChange();
  }

  private postToPanel(panel: PanelRegistration, envelope: HostToPanelEnvelope): boolean {
    const measured = measureSafeJsonPayload(envelope, MAX_EXT_POST_MESSAGE_BYTES);
    if (!measured.ok) {
      if (envelope.kind === 'rpc.response') {
        try {
          panel.iframeWindow.postMessage(
            {
              channel: EXTENSION_PANEL_CHANNEL,
              nonce: panel.bridgeNonce,
              kind: 'rpc.response',
              requestId: envelope.requestId,
              ok: false,
              error: {
                code: EXT_ERROR_CODES.QUOTA_EXCEEDED,
                message: 'Response payload exceeds 256 KiB postMessage limit',
              },
            } satisfies HostToPanelEnvelope,
            '*',
          );
        } catch {
          // Ignore detached iframe
        }
      }
      return false;
    }
    try {
      // Sandboxed iframe has an opaque null origin, so targetOrigin must be '*';
      // authenticity is enforced by the 128-bit per-panel bridgeNonce and event.source match.
      panel.iframeWindow.postMessage(envelope, '*');
      return true;
    } catch {
      return false;
    }
  }

  private postToWorker(
    record: WorkerInstanceRecord,
    envelope: HostToWorkerEnvelope,
    maxBytes = MAX_EXT_POST_MESSAGE_BYTES,
  ): boolean {
    const measured = measureSafeJsonPayload(envelope, maxBytes);
    if (!measured.ok) {
      if (envelope.kind === 'rpc.response') {
        try {
          record.worker.postMessage({
            channel: EXTENSION_WORKER_CHANNEL,
            kind: 'rpc.response',
            requestId: envelope.requestId,
            ok: false,
            error: {
              code: EXT_ERROR_CODES.QUOTA_EXCEEDED,
              message: `Host response (${measured.byteLength} B) exceeds ${maxBytes} B limit`,
            },
          } satisfies HostToWorkerEnvelope);
        } catch {
          // Ignore closed worker
        }
      }
      return false;
    }
    try {
      record.worker.postMessage(envelope);
      return true;
    } catch {
      return false;
    }
  }
}
