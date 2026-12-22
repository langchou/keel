import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import ts from 'typescript';

const REPO_ROOT = path.resolve(new URL('..', import.meta.url).pathname);

function readFile(relPath) {
  return fs.readFileSync(path.join(REPO_ROOT, relPath), 'utf8');
}

/** Transpile a pure TypeScript module to CommonJS and evaluate in an isolated sandbox. */
function loadTsModule(relPath, customRequire = () => ({})) {
  const source = readFile(relPath);
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: {
      module: ts.ModuleKind.CommonJS,
      target: ts.ScriptTarget.ES2022,
      esModuleInterop: true,
    },
  });
  const mod = { exports: {} };
  const fn = new Function('exports', 'require', 'module', outputText);
  fn(mod.exports, customRequire, mod);
  return mod.exports;
}

const DELETED_REDUNDANT_SECTIONS = [
  'src/components/settings/AppearanceSection.tsx',
  'src/components/settings/BotSettingsSection.tsx',
  'src/components/settings/GitWorktreeSection.tsx',
  'src/components/settings/McpHubSection.tsx',
  'src/components/settings/MemoryFirewallSection.tsx',
  'src/components/settings/MeshSettingsSection.tsx',
  'src/components/settings/NotificationsSection.tsx',
  'src/components/settings/OrchestrationSection.tsx',
  'src/components/settings/RemoteSecuritySection.tsx',
  'src/components/settings/RemoteSyncSection.tsx',
  'src/components/settings/StorageCleanupSection.tsx',
];

const ALL_28_LEGACY_TABS = [
  'general',
  'engines',
  'assistants',
  'tools',
  'security',
  'mesh',
  'updates',
  'account',
  'appearance',
  'notifications',
  'usage',
  'git',
  'keel',
  'mascot',
  'bots',
  'bot',
  'providers',
  'orchestration',
  'memory',
  'mcp',
  'permissions',
  'security-sandbox',
  'mobile',
  'remote',
  'remote-security',
  'storage',
  'system-permissions',
  'diagnostics',
];

test('settingsRoutes: 5 flat canonical tabs, all 28 legacy aliases compatible, and context redirects', () => {
  const routes = loadTsModule('src/components/settings/settingsRoutes.ts');

  const ids = routes.SETTINGS_NAV_ITEMS.map((item) => item.id);
  assert.deepEqual(ids, ['general', 'engines', 'tools', 'security', 'system']);

  const canonicalSet = new Set(ids);
  for (const legacyTab of ALL_28_LEGACY_TABS) {
    const normalized = routes.normalizeSettingsTab(legacyTab, false);
    assert.ok(
      canonicalSet.has(normalized),
      `legacy tab "${legacyTab}" must map to one of the 5 canonical tabs, got "${normalized}"`,
    );
  }
  assert.equal(routes.normalizeSettingsTab('system', false), 'system');
  assert.equal(routes.normalizeSettingsTab('general', true), 'engines');

  // External workspace redirects
  assert.equal(routes.resolveExternalSettingsRedirect('bots', false), 'bots');
  assert.equal(routes.resolveExternalSettingsRedirect('bot', false), 'bots');
  for (const meshAlias of ['mesh', 'mobile', 'remote', 'remote-security', 'storage']) {
    assert.equal(
      routes.resolveExternalSettingsRedirect(meshAlias, false),
      'mesh',
      `legacy tab "${meshAlias}" must redirect to MeshView`,
    );
  }
  assert.equal(routes.resolveExternalSettingsRedirect('general', false), null);
  assert.equal(routes.resolveExternalSettingsRedirect('bots', true), null);

  // Deep-link section auto-expansion targets
  assert.equal(routes.resolveDeepLinkSection('system-permissions'), 'security-advanced');
  assert.equal(routes.resolveDeepLinkSection('diagnostics'), 'diagnostics');
  assert.equal(routes.resolveDeepLinkSection('usage'), 'usage');
  assert.equal(routes.resolveDeepLinkSection('orchestration'), 'orchestration');
  assert.equal(routes.resolveDeepLinkSection('git'), 'git');
});

test('extSettings: strictly 12 active fields, legacy 43-field payload stripped without error', () => {
  const extMod = loadTsModule('src/components/settings/extSettings.ts', (spec) => {
    if (spec === 'react') {
      return { useCallback: (fn) => fn, useEffect: () => {}, useState: (init) => [typeof init === 'function' ? init() : init, () => {}] };
    }
    if (spec === '../../lib/ipc') {
      return { ipc: { getExtendedSettings: async () => ({}), updateExtendedSettings: async () => ({}) } };
    }
    return {};
  });

  assert.equal(extMod.ACTIVE_EXT_SETTINGS_KEYS.length, 12);
  assert.equal(Object.keys(extMod.DEFAULT_EXT_SETTINGS).length, 12);

  const legacy43Payload = {
    enginePermissions: { CLAUDE: 'supervised' },
    enginePreferredModel: { CLAUDE: 'sonnet' },
    enginePreferredEffort: { CLAUDE: 'high' },
    externalMcpServers: [{ id: 'x', name: 'Ctx', transport: 'stdio', commandOrUrl: 'npx', args: '', enabled: true }],
    maxConcurrentSubagents: 8,
    defaultIsolation: 'shared',
    proactiveDelegation: 'auto',
    autoReviewAfterDiff: true,
    autoVerifyTests: true,
    parallelSplitPolicy: 'aggressive',
    subagentModelPolicy: 'fast_preferred',
    autoWakeupSummary: false,
    highRiskTwoStepConfirm: false,
    injectL1: false,
    injectL2: true,
    injectL3: false,
    botPrivateMemoryPolicy: 'isolated',
    crossProjectIsolationGuard: false,
    autoRedactSecretsInMemory: false,
    privateRelayUrl: 'https://relay.example.com',
    preferLanDirect: false,
    clashFakeIpBypass: false,
    autoAdvertiseCapabilities: false,
    hostFreeFloorGb: 20,
    warmCacheTtl: '72h',
    bareMirrorRetentionDays: 30,
    extraShadowWipExcludes: ['*.log'],
    remoteControlledGuardMode: false,
    requireHumanApprovalForControl: false,
    auditRemoteExecLog: false,
    compactDensity: true,
    cjkImeEnterGuard: false,
    defaultWorkspaceDir: '~/work',
    terminalShell: 'fish',
    desktopNotificationsEnabled: false,
    keepAwakeWhileRunning: true,
    showMascotPet: false,
    defaultBaseBranch: 'develop',
    worktreeRootStrategy: 'sibling',
    dirtyWorktreeProtection: false,
    shadowWipRefNamespace: 'refs/custom/*',
    autoPruneStaleWorktrees: false,
    staleWorktreeDays: 7,
  };

  const merged = extMod.mergeExtSettings(legacy43Payload);
  assert.equal(Object.keys(merged).length, 12, 'merged settings must expose strictly 12 active keys');
  assert.deepEqual(merged, {
    proactiveDelegation: 'auto',
    autoReviewAfterDiff: true,
    autoVerifyTests: true,
    subagentModelPolicy: 'fast_preferred',
    injectL1: false,
    injectL2: true,
    injectL3: false,
    compactDensity: true,
    terminalShell: 'fish',
    desktopNotificationsEnabled: false,
    keepAwakeWhileRunning: true,
    defaultBaseBranch: 'develop',
  });

  // Invalid enums fall back safely to defaults
  const sanitized = extMod.mergeExtSettings({
    proactiveDelegation: 'bogus',
    subagentModelPolicy: 'invalid',
    terminalShell: '/bin/evil',
    defaultBaseBranch: '   ',
  });
  assert.equal(sanitized.proactiveDelegation, 'ask');
  assert.equal(sanitized.subagentModelPolicy, 'same_as_parent');
  assert.equal(sanitized.terminalShell, 'system');
  assert.equal(sanitized.defaultBaseBranch, 'main');

  // Search query matching triggers folded advanced disclosures
  const routes = loadTsModule('src/components/settings/settingsRoutes.ts');
  assert.equal(extMod.matchesSearchQuery('webhook', routes.ADVANCED_SEARCH_HAYSTACKS.generalAdvanced), true);
  assert.equal(extMod.matchesSearchQuery('reviewer', routes.ADVANCED_SEARCH_HAYSTACKS.toolsAdvanced), true);
  assert.equal(extMod.matchesSearchQuery('审计', routes.ADVANCED_SEARCH_HAYSTACKS.securityAdvanced), true);
  assert.equal(extMod.matchesSearchQuery('prerelease', routes.ADVANCED_SEARCH_HAYSTACKS.systemAdvanced), true);
  assert.equal(extMod.matchesSearchQuery('devtools', routes.ADVANCED_SEARCH_HAYSTACKS.systemAdvanced), true);
});

test('redundant sections physically deleted and zero stale imports remain across src/', () => {
  for (const rel of DELETED_REDUNDANT_SECTIONS) {
    assert.equal(
      fs.existsSync(path.join(REPO_ROOT, rel)),
      false,
      `${rel} must be physically deleted`,
    );
  }

  const deletedBasenames = DELETED_REDUNDANT_SECTIONS.map((p) => path.basename(p, '.tsx'));
  const walk = (dir) => {
    const files = [];
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) files.push(...walk(full));
      else if (/\.(ts|tsx)$/.test(entry.name)) files.push(full);
    }
    return files;
  };
  for (const file of walk(path.join(REPO_ROOT, 'src'))) {
    const content = fs.readFileSync(file, 'utf8');
    for (const base of deletedBasenames) {
      const re = new RegExp(`\\b${base}\\b`);
      assert.equal(
        re.test(content),
        false,
        `Deleted section "${base}" must not be referenced in ${path.relative(REPO_ROOT, file)}`,
      );
    }
  }
});

test('SettingsView, 5 tabs, defaultEditor, MCP single-source, and App.tsx routes & Cmd+K', () => {
  const settingsView = readFile('src/components/SettingsView.tsx');
  const general = readFile('src/components/settings/GeneralSection.tsx');
  const providers = readFile('src/components/settings/ProvidersSection.tsx');
  const externalMcp = readFile('src/components/settings/ExternalMcpImportSection.tsx');
  const memOrch = readFile('src/components/settings/MemoryAndOrchestrationSection.tsx');
  const secSandbox = readFile('src/components/settings/SecuritySandboxSection.tsx');
  const account = readFile('src/components/settings/AccountSection.tsx');
  const updates = readFile('src/components/settings/UpdateSection.tsx');
  const app = readFile('src/App.tsx');

  // 1. Flat 5-tab rail with zero group headers
  assert.equal(settingsView.includes('SETTINGS_GROUPS'), false);
  assert.equal(settingsView.includes('ks-nav-group-label'), false);
  assert.ok(settingsView.includes('ks-rail-flat'));

  // 2. Tab 1: defaultEditor wired to Zed / Cursor / VS Code; zero placebos / static font rows
  assert.ok(general.includes('defaultEditor: opt.id'));
  assert.ok(general.includes("'Zed'") && general.includes("'Cursor'") && general.includes("'VS Code'"));
  assert.equal(general.includes('cjkImeEnterGuard'), false);
  assert.equal(general.includes('defaultWorkspaceDir'), false);
  assert.equal(general.includes('JetBrains Mono'), false);
  assert.ok(general.includes('SettingsDisclosure') && general.includes('forceOpen={forceOpenAdvanced || advancedMatch'));

  // 3. Tab 2: permissionMode moved out, 3 per-engine placebos removed, custom ACP folded
  assert.equal(providers.includes('enginePermissions'), false);
  assert.equal(providers.includes('enginePreferredModel'), false);
  assert.equal(providers.includes('enginePreferredEffort'), false);
  assert.equal(providers.includes('permissionMode'), false);
  assert.ok(providers.includes('<SettingsDisclosure') && providers.includes('forceOpen={addingCustom || customSearchMatch}'));

  // 4. Tab 3: single authoritative external_mcp_servers via ipc.upsertExternalMcpServer + Hub capsule
  assert.equal(externalMcp.includes('ext.externalMcpServers'), false);
  assert.ok(externalMcp.includes('ks-hub-capsule'));
  assert.ok(externalMcp.includes('onUpsertMcpServer'));
  assert.ok(settingsView.includes('ipc.upsertExternalMcpServer'));
  assert.ok(memOrch.includes('ks-tier-pills') && memOrch.includes("code: 'L1'") && memOrch.includes("code: 'L2'") && memOrch.includes("code: 'L3'"));
  assert.equal(memOrch.includes('crossProjectIsolationGuard'), false);
  assert.equal(memOrch.includes('autoRedactSecretsInMemory'), false);
  assert.equal(memOrch.includes('setRepoFirewall'), false);
  assert.equal(memOrch.includes('maxConcurrentSubagents'), false);
  assert.equal(memOrch.includes('parallelSplitPolicy'), false);
  assert.ok(memOrch.includes('forceOpen={forceOpenAdvanced || advancedMatch}'));

  // 5. Tab 4: permissionMode + hardBlock top card, immediate sandbox save, progressive disclosure, zero risk calculator
  assert.ok(secSandbox.includes('permissionMode: opt.id'));
  assert.ok(secSandbox.includes('hardBlockDestructiveInFullAccess'));
  assert.ok(secSandbox.includes('persistPolicyImmediate'));
  assert.ok(secSandbox.includes('<CollapseRegion open={policy.enabled}>'));
  assert.equal(secSandbox.includes('保存策略'), false);
  assert.equal(secSandbox.includes('命令风险试算器'), false);
  assert.ok(secSandbox.includes('forceOpen={forceOpenAdvanced || advancedMatch}'));

  // 6. Tab 5: compact Account (folded server URL & on-demand Vault) + single-row defaultBaseBranch + 3-state auto-update
  assert.ok(account.includes('setServerOpen') && account.includes('setVaultMode'));
  assert.ok(updates.includes('defaultBaseBranch'));
  assert.ok(
    updates.includes("'manual'") &&
      updates.includes("'auto_notify'") &&
      updates.includes("'auto_download'"),
  );
  assert.ok(updates.includes('forceOpen={forceOpenAdvanced || advancedMatch || sourceDirty}'));

  // 7. App.tsx openSettingsView redirects & slimmed Cmd+K settings entries (<= 7)
  assert.ok(app.includes("if (tab === 'bots' || tab === 'bot')"));
  assert.ok(app.includes("tab === 'mesh' ||") && app.includes("tab === 'storage'"));
  const cmdSettingsMatches = app.match(/\{\s*label:\s*'设置[^']*'/g) ?? [];
  assert.ok(
    cmdSettingsMatches.length <= 7 && cmdSettingsMatches.length >= 6,
    `Cmd+K settings entries must be <= 7 (got ${cmdSettingsMatches.length})`,
  );
});

test('copy cap (<= 48 Chinese chars per .ks-row-desc), zero kubai-icons, zero decorative emoji, zero !important', () => {
  const settingsFiles = [
    'src/components/SettingsView.tsx',
    ...fs
      .readdirSync(path.join(REPO_ROOT, 'src/components/settings'))
      .filter((f) => f.endsWith('.tsx'))
      .map((f) => `src/components/settings/${f}`),
  ];

  // Match decorative emoji ranges (excluding standard UI arrows/symbols like →, ·, −, ✓)
  const emojiRe = /\p{Extended_Pictographic}/u;
  const descRe = /className="ks-row-desc"[^>]*>([\s\S]*?)<\/span>/g;

  for (const rel of settingsFiles) {
    const content = readFile(rel);
    assert.equal(
      content.includes('kubai-icons'),
      false,
      `${rel} must use static lucide-react icons only (0 kubai-icons)`,
    );
    assert.equal(
      emojiRe.test(content),
      false,
      `${rel} must contain 0 decorative emojis`,
    );

    let match;
    while ((match = descRe.exec(content)) !== null) {
      const inner = match[1].replace(/<[^>]+>/g, '').trim();
      // Skip dynamic JSX expressions
      if (inner.includes('{')) continue;
      const normalized = inner.replace(/\s+/g, ' ').trim();
      const charCount = [...normalized].length;
      assert.ok(
        charCount <= 48,
        `${rel} has .ks-row-desc exceeding 48 chars (${charCount}): "${normalized}"`,
      );
    }
  }

  const settingsCss = readFile('src/styles/settings-orca.css').replace(/\/\*[\s\S]*?\*\//g, '');
  assert.equal(settingsCss.includes('!important'), false, 'settings-orca.css must contain 0 !important');
});

test('Rust backend migration, 12-field schema compatibility, and safety hard-locks', () => {
  const permMcp = readFile('src-tauri/src/commands/permissions_mcp.rs');
  const storeMod = readFile('src-tauri/src/store/mod.rs');
  const memPolicy = readFile('src-tauri/src/acp/memory_policy.rs');
  const acpMod = readFile('src-tauri/src/acp/mod.rs');

  assert.ok(permMcp.includes('migrated_ext_mcp_servers_v1'));
  assert.ok(permMcp.includes('pub(crate) fn migrate_legacy_ext_mcp_servers_once'));
  assert.equal(permMcp.includes('deny_unknown_fields'), false);
  assert.ok(storeMod.includes('migrate_legacy_ext_mcp_servers_once'));

  assert.ok(
    memPolicy.includes('cross_project_isolation_guard: true') &&
      memPolicy.includes('auto_redact_secrets_in_memory: true'),
    'MemoryPolicyRuntimeConfig::from_extended_settings must hard-lock safety guards to true',
  );
  assert.equal(
    acpMod.includes('parallel_split_policy'),
    false,
    'acp/mod.rs must not branch on removed parallel_split_policy',
  );
});

test('R1 P0/P1 regression guards: stable refs/callbacks, repo selector, sandbox races, MCP form, no dual writes', () => {
  const secSandbox = readFile('src/components/settings/SecuritySandboxSection.tsx');
  const settingsView = readFile('src/components/SettingsView.tsx');
  const externalMcp = readFile('src/components/settings/ExternalMcpImportSection.tsx');
  const general = readFile('src/components/settings/GeneralSection.tsx');
  const routes = loadTsModule('src/components/settings/settingsRoutes.ts');

  // P0-1: Stable module-level empty defaults, audit refresh decoupled from initialAuditEntries
  assert.ok(secSandbox.includes('EMPTY_REPOS') && secSandbox.includes('EMPTY_AUDIT_ENTRIES'));
  assert.equal(secSandbox.includes('initialAuditEntries = []'), false);
  assert.equal(secSandbox.includes('[initialAuditEntries, onListAuditLog, refreshAuditLog]'), false);

  // P0-2: Repo selector tracks prevRepoIdPropRef so user selection never snaps back
  assert.ok(secSandbox.includes('prevRepoIdPropRef'));

  // P0-3: SettingsView memoizes availableRepoItems and IPC callbacks
  assert.ok(
    settingsView.includes('availableRepoItems = useMemo') &&
      settingsView.includes('handleListMcpServers = useCallback') &&
      settingsView.includes('handleProbeSandbox = useCallback') &&
      settingsView.includes('handleListAuditLog = useCallback') &&
      settingsView.includes('handleListPermissionRules = useCallback'),
  );

  // P1-1: Immediate save guards cross-repo switches & loadingPolicy
  assert.ok(
    secSandbox.includes('committedPolicyRef') &&
      secSandbox.includes('selectedRepoIdRef') &&
      secSandbox.includes('loadingPolicyRef') &&
      secSandbox.includes('targetRepoId === selectedRepoIdRef.current'),
  );

  // P1-2 & R2 P1-1: ExternalMcpImportSection guards toggle/delete/save in UI (no silent drop in SettingsView)
  assert.ok(
    externalMcp.includes('savingServerRef') &&
      externalMcp.includes('togglingIdsRef') &&
      externalMcp.includes('deletingIdsRef') &&
      externalMcp.includes('disabled={togglingIds.has(srv.id) || deletingIds.has(srv.id)}') &&
      externalMcp.includes('useImeGuard') &&
      externalMcp.includes('new URL(target)') &&
      externalMcp.includes('if (ok) {'),
  );
  assert.equal(settingsView.includes('togglingMcpIdsRef'), false);

  // R2 P2-1/P2-2: Serialized sandbox saves & audit log seq/repo decoupling
  assert.ok(
    secSandbox.includes('saveQueueRef') &&
      secSandbox.includes('effectiveAuditRepoId') &&
      secSandbox.includes('auditSeqRef'),
  );

  // P1-4: GeneralSection avoids duplicate SQLite writes when App callbacks are passed
  assert.ok(
    general.includes('if (onToggleDesktopNotifications) {') &&
      general.includes('if (onToggleKeepAwake) {'),
  );

  // P2-2: Every advanced search keyword maps to at least one Settings nav tab
  const allNavKeywords = routes.SETTINGS_NAV_ITEMS.map((i) => i.keywords).join(' ').toLowerCase();
  for (const [group, hay] of Object.entries(routes.ADVANCED_SEARCH_HAYSTACKS)) {
    for (const token of hay.toLowerCase().split(/\s+/)) {
      assert.ok(
        allNavKeywords.includes(token),
        `advanced search token "${token}" (${group}) must be searchable in SETTINGS_NAV_ITEMS`,
      );
    }
  }
});
