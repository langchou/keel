export interface AuthProvidersResponse {
  ok: boolean;
  publicUrl: string;
  googleEnabled: boolean;
  emailAuthEnabled: boolean;
  devLoginEnabled: boolean;
  version: string;
}

export interface AccountUser {
  id: string;
  email: string;
  emailVerified: boolean;
  displayName: string;
  avatarUrl: string | null;
  hasPassword: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface LinkedProvider {
  provider: string;
  providerEmail: string | null;
  providerName: string | null;
  providerAvatar: string | null;
  linkedAt: string;
}

export interface AccountSession {
  id: string;
  clientType: string;
  deviceName: string | null;
  deviceOs: string | null;
  meshNodeId: string | null;
  createdAt: string;
  lastSeenAt: string;
  expiresAt: string;
  isCurrent: boolean;
}

export interface MeshDevice {
  id: string;
  meshId: string;
  nodeId: string;
  deviceName: string;
  role: string;
  os: string | null;
  arch: string | null;
  relayUrl: string | null;
  capabilities: string[];
  lastSeenAt: string;
  createdAt: string;
}

export interface RecoveryVaultMeta {
  meshId: string;
  meshFingerprint: string;
  meshName: string;
  vaultVersion: number;
  kdfAlg: string;
  kdfIterations: number;
  cipherAlg: string;
  updatedAt: string;
}

export interface AccountMeResponse {
  ok: boolean;
  user: AccountUser;
  currentSessionId: string;
  providers: LinkedProvider[];
  meshDevicesCount: number;
  hasRecoveryVault: boolean;
  recoveryVaultMeta: RecoveryVaultMeta | null;
}

export interface AuthSessionResponse {
  ok: boolean;
  token?: string;
  session: AccountSession;
  user: AccountUser;
  providers: LinkedProvider[];
}

export interface SessionsResponse {
  ok: boolean;
  currentSessionId: string;
  sessions: AccountSession[];
}

export interface MeshDevicesResponse {
  ok: boolean;
  devices: MeshDevice[];
}

export interface ProfileUpdateResponse {
  ok: boolean;
  user: AccountUser;
}

export interface ProvidersUpdateResponse {
  ok: boolean;
  providers: LinkedProvider[];
}

export class ApiError extends Error {
  status: number;
  code?: string;

  constructor(message: string, status: number, code?: string) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
  }
}

const FALLBACK_TOKEN_KEY = 'keel.web.sessionToken';

function getStoredBearerToken(): string | null {
  try {
    return sessionStorage.getItem(FALLBACK_TOKEN_KEY);
  } catch {
    return null;
  }
}

function setStoredBearerToken(token: string | null): void {
  try {
    if (token) {
      sessionStorage.setItem(FALLBACK_TOKEN_KEY, token);
    } else {
      sessionStorage.removeItem(FALLBACK_TOKEN_KEY);
    }
  } catch {
    // ignore storage errors in restricted contexts
  }
}

export function detectBrowserDeviceName(): string {
  if (typeof navigator === 'undefined') return 'Keel Web Browser';
  const ua = navigator.userAgent;
  let browser = 'Browser';
  if (/Edg\//i.test(ua)) browser = 'Edge';
  else if (/Chrome\//i.test(ua) && !/Edg\//i.test(ua)) browser = 'Chrome';
  else if (/Safari\//i.test(ua) && !/Chrome\//i.test(ua)) browser = 'Safari';
  else if (/Firefox\//i.test(ua)) browser = 'Firefox';

  let os = 'Web';
  if (/Macintosh|Mac OS X/i.test(ua)) os = 'macOS';
  else if (/Windows/i.test(ua)) os = 'Windows';
  else if (/iPhone|iPad/i.test(ua)) os = 'iOS';
  else if (/Android/i.test(ua)) os = 'Android';
  else if (/Linux/i.test(ua)) os = 'Linux';

  return `${browser} on ${os}`;
}

export function detectBrowserOs(): string {
  if (typeof navigator === 'undefined') return 'web';
  const ua = navigator.userAgent;
  if (/Macintosh|Mac OS X/i.test(ua)) return 'macos';
  if (/Windows/i.test(ua)) return 'windows';
  if (/iPhone|iPad/i.test(ua)) return 'ios';
  if (/Android/i.test(ua)) return 'android';
  if (/Linux/i.test(ua)) return 'linux';
  return 'web';
}

export interface GoogleStartOptions {
  client?: string;
  redirectUri?: string;
  deviceName?: string;
  deviceOs?: string;
  meshNodeId?: string;
}

export function buildGoogleAuthStartUrl(options: GoogleStartOptions = {}): string {
  const params = new URLSearchParams();
  params.set('client', options.client || 'web');
  params.set('redirect_uri', options.redirectUri || '/account');
  if (options.deviceName) {
    params.set('device_name', options.deviceName);
  } else if (!options.client || options.client === 'web') {
    params.set('device_name', detectBrowserDeviceName());
  }
  if (options.deviceOs) {
    params.set('device_os', options.deviceOs);
  } else if (!options.client || options.client === 'web') {
    params.set('device_os', detectBrowserOs());
  }
  if (options.meshNodeId) {
    params.set('mesh_node_id', options.meshNodeId);
  }
  return `/api/auth/google/start?${params.toString()}`;
}

function normalizeServerError(status: number, body: unknown): string {
  if (body && typeof body === 'object') {
    const rec = body as Record<string, unknown>;
    const raw =
      (typeof rec.message === 'string' && rec.message.trim()) ||
      (typeof rec.error === 'string' && rec.error.trim()) ||
      '';
    if (raw) {
      if (/invalid credentials|wrong password|invalid email or password/i.test(raw)) {
        return '邮箱或密码不正确，请检查后重试。';
      }
      if (/email already|already exists|duplicate/i.test(raw)) {
        return '该邮箱已注册，请直接登录或使用 Google 账号继续。';
      }
      if (/password.*short|at least 8/i.test(raw)) {
        return '密码长度至少需要 8 位字符。';
      }
      if (/cannot unlink|last sign-in|no password/i.test(raw)) {
        return '当前账号未设置本地密码且仅剩这一登录方式，为防止账号锁定，无法解除关联。';
      }
      if (/dev login.*disabled|forbidden/i.test(raw) && status === 403) {
        return '当前服务器未开启本地开发快捷登录。';
      }
      return raw;
    }
  }
  if (status === 401) return '登录状态已过期，请重新登录。';
  if (status === 403) return '当前操作未被授权。';
  if (status === 404) return '请求的资源不存在或已被移除。';
  if (status === 502 || status === 503 || status === 504) {
    return '无法连接到 Keel 账号服务，请确认 keel-server account-serve 正在运行。';
  }
  return `请求失败（HTTP ${status}），请稍后重试。`;
}

async function requestJson<T>(path: string, init: RequestInit = {}): Promise<T> {
  const headers = new Headers(init.headers);
  headers.set('Accept', 'application/json');
  if (init.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json');
  }
  const token = getStoredBearerToken();
  if (token && !headers.has('Authorization')) {
    headers.set('Authorization', `Bearer ${token}`);
  }

  let res: Response;
  try {
    res = await fetch(path, {
      ...init,
      headers,
      credentials: 'include',
    });
  } catch {
    throw new ApiError(
      '无法连接到 Keel 账号服务，请检查网络或确认 keel-server account-serve 已启动。',
      0,
      'NETWORK_ERROR',
    );
  }

  const contentType = res.headers.get('content-type') || '';
  let parsed: unknown = null;
  if (contentType.includes('application/json')) {
    try {
      parsed = await res.json();
    } catch {
      parsed = null;
    }
  } else {
    const text = await res.text().catch(() => '');
    parsed = text ? { message: text } : null;
  }

  if (!res.ok) {
    if (res.status === 401) {
      setStoredBearerToken(null);
    }
    const code =
      parsed && typeof parsed === 'object' && typeof (parsed as Record<string, unknown>).code === 'string'
        ? ((parsed as Record<string, unknown>).code as string)
        : undefined;
    throw new ApiError(normalizeServerError(res.status, parsed), res.status, code);
  }

  return parsed as T;
}

export const accountApi = {
  getProviders(): Promise<AuthProvidersResponse> {
    return requestJson<AuthProvidersResponse>('/api/auth/providers');
  },

  async register(input: {
    email: string;
    password: string;
    displayName?: string;
  }): Promise<AuthSessionResponse> {
    const res = await requestJson<AuthSessionResponse>('/api/auth/register', {
      method: 'POST',
      body: JSON.stringify({
        email: input.email.trim(),
        password: input.password,
        displayName: input.displayName?.trim() || undefined,
        clientType: 'web',
        deviceName: detectBrowserDeviceName(),
        deviceOs: detectBrowserOs(),
      }),
    });
    if (res.token) setStoredBearerToken(res.token);
    return res;
  },

  async login(input: { email: string; password: string }): Promise<AuthSessionResponse> {
    const res = await requestJson<AuthSessionResponse>('/api/auth/login', {
      method: 'POST',
      body: JSON.stringify({
        email: input.email.trim(),
        password: input.password,
        clientType: 'web',
        deviceName: detectBrowserDeviceName(),
        deviceOs: detectBrowserOs(),
      }),
    });
    if (res.token) setStoredBearerToken(res.token);
    return res;
  },

  async devLogin(input?: {
    email?: string;
    displayName?: string;
    simulateGoogle?: boolean;
  }): Promise<AuthSessionResponse> {
    const res = await requestJson<AuthSessionResponse>('/api/auth/dev-login', {
      method: 'POST',
      body: JSON.stringify({
        email: input?.email,
        displayName: input?.displayName,
        clientType: 'web',
        deviceName: detectBrowserDeviceName(),
        deviceOs: detectBrowserOs(),
        simulateGoogle: input?.simulateGoogle ?? true,
      }),
    });
    if (res.token) setStoredBearerToken(res.token);
    return res;
  },

  async logout(): Promise<{ ok: boolean }> {
    try {
      return await requestJson<{ ok: boolean }>('/api/auth/logout', {
        method: 'POST',
      });
    } finally {
      setStoredBearerToken(null);
    }
  },

  getMe(): Promise<AccountMeResponse> {
    return requestJson<AccountMeResponse>('/api/account/me');
  },

  updateProfile(displayName: string): Promise<ProfileUpdateResponse> {
    return requestJson<ProfileUpdateResponse>('/api/account/profile', {
      method: 'PATCH',
      body: JSON.stringify({ displayName: displayName.trim() }),
    });
  },

  getSessions(): Promise<SessionsResponse> {
    return requestJson<SessionsResponse>('/api/account/sessions');
  },

  revokeSession(sessionId: string): Promise<{ ok: boolean; revoked: boolean }> {
    return requestJson<{ ok: boolean; revoked: boolean }>(
      `/api/account/sessions/${encodeURIComponent(sessionId)}`,
      { method: 'DELETE' },
    );
  },

  unlinkProvider(provider: string): Promise<ProvidersUpdateResponse> {
    return requestJson<ProvidersUpdateResponse>(
      `/api/account/providers/${encodeURIComponent(provider)}`,
      { method: 'DELETE' },
    );
  },

  getMeshDevices(): Promise<MeshDevicesResponse> {
    return requestJson<MeshDevicesResponse>('/api/account/mesh/devices');
  },

  removeMeshDevice(nodeId: string): Promise<{ ok: boolean; deleted: boolean }> {
    return requestJson<{ ok: boolean; deleted: boolean }>(
      `/api/account/mesh/devices/${encodeURIComponent(nodeId)}`,
      { method: 'DELETE' },
    );
  },

  deleteRecoveryVault(): Promise<{ ok: boolean; deleted: boolean }> {
    return requestJson<{ ok: boolean; deleted: boolean }>('/api/account/mesh/recovery-vault', {
      method: 'DELETE',
    });
  },
};
