import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import {
  cleanVersionString,
  compareSemver,
  deferReadyUpdate,
  evaluateWhatsNewOnStartup,
  extractChangelogSection,
  hasMeaningfulReleaseNotes,
  hydrateReadyUpdateFromPending,
  isSameVersion,
  isVersionUpgrade,
  parseCategorizedReleaseNotes,
  resolveInstallCompletion,
  resolveVersionReleaseNotes,
  shouldCloseDialogOnEscape,
  summarizeActiveWorkForRestart,
  toSafeHttpUrl,
} from '../src/lib/updaterFlow.ts';

const REPO_ROOT = path.resolve(path.dirname(new URL(import.meta.url).pathname), '..');
const CHANGELOG_MD = fs.readFileSync(path.join(REPO_ROOT, 'CHANGELOG.md'), 'utf8');

test('download completion never auto-relaunches and opens restart confirmation modal when readyToRestart is true', () => {
  const installRes = {
    ok: true,
    version: '0.4.21',
    downloadedPath: '/tmp/updates/0.4.21/Keel_0.4.21_aarch64.app.tar.gz',
    installedPath: '/tmp/updates/0.4.21/staged/Keel.app',
    relaunchTriggered: false,
    readyToRestart: true,
    sha256Verified: true,
    releaseTag: 'v0.4.21',
    releaseName: 'Keel v0.4.21',
    releaseNotes: '### 新增\n- 下载完成后先弹窗确认再重启\n\n### 修复\n- 修复无更新日志提示',
    publishedAt: '2026-12-18T00:00:00Z',
    htmlUrl: 'https://github.com/langchou/keel/releases/tag/v0.4.21',
    message: 'v0.4.21 已下载并校验就绪，等待确认重启以完成更新',
  };

  const outcome = resolveInstallCompletion(installRes, null);
  assert.equal(installRes.relaunchTriggered, false);
  assert.equal(outcome.shouldOpenRestartModal, true);
  assert.ok(outcome.readyUpdate);
  assert.equal(outcome.readyUpdate.version, '0.4.21');
  assert.equal(outcome.readyUpdate.deferred, false);
  assert.equal(outcome.readyUpdate.sha256Verified, true);
  assert.equal(outcome.readyUpdate.pubDate, '2026-12-18T00:00:00Z');
  assert.match(outcome.readyUpdate.notes, /下载完成后先弹窗确认再重启/);

  // Non-ready result (dev mode or DMG) must not open restart modal
  const devOutcome = resolveInstallCompletion(
    {
      ...installRes,
      readyToRestart: false,
    },
    null,
  );
  assert.equal(devOutcome.readyUpdate, null);
  assert.equal(devOutcome.shouldOpenRestartModal, false);

  // Source contract: Rust `updater_install` command must never exit the app directly
  const cmdUpdaterSrc = fs.readFileSync(
    path.join(REPO_ROOT, 'src-tauri/src/commands/updater.rs'),
    'utf8',
  );
  const installFnMatch = cmdUpdaterSrc.match(/pub async fn updater_install[\s\S]*?^}/m);
  assert.ok(installFnMatch, 'updater_install command should exist');
  assert.ok(
    !installFnMatch[0].includes('app_handle.exit') && !installFnMatch[0].includes('.restart('),
    'updater_install must never terminate or restart the app automatically',
  );
});

test('deferring restart retains ready-to-restart state and hydrates cleanly on restart', () => {
  const outcome = resolveInstallCompletion(
    {
      ok: true,
      version: '0.4.21',
      downloadedPath: '/tmp/Keel.app.tar.gz',
      installedPath: '/tmp/staged/Keel.app',
      relaunchTriggered: false,
      readyToRestart: true,
      sha256Verified: true,
      releaseTag: 'v0.4.21',
      releaseName: 'Keel v0.4.21',
      releaseNotes: '### 修复\n- 保留待重启入口',
      publishedAt: '2026-12-18T01:00:00Z',
      htmlUrl: null,
      message: 'ready',
    },
    null,
  );

  const deferred = deferReadyUpdate(outcome.readyUpdate);
  assert.ok(deferred);
  assert.equal(deferred.deferred, true);
  assert.equal(deferred.version, '0.4.21');
  assert.equal(deferred.installedPath, '/tmp/staged/Keel.app');
  // Calling defer again is idempotent (same object reference)
  assert.equal(deferReadyUpdate(deferred), deferred);

  // Hydrate persisted pending update when running older version 0.4.20
  const hydrated = hydrateReadyUpdateFromPending(
    {
      version: '0.4.21',
      releaseTag: 'v0.4.21',
      releaseName: 'Keel v0.4.21',
      notes: '### 修复\n- 保留待重启入口',
      pubDate: '2026-12-18T01:00:00Z',
      htmlUrl: null,
      downloadedPath: '/tmp/Keel.app.tar.gz',
      stagedAppPath: '/tmp/staged/Keel.app',
      targetAppPath: '/Applications/Keel.app',
      readyToRestart: true,
      sha256Verified: true,
      savedAt: '2026-12-18T01:01:00Z',
    },
    '0.4.20',
  );
  assert.ok(hydrated);
  assert.equal(hydrated.version, '0.4.21');
  assert.equal(hydrated.deferred, true);

  // Already running 0.4.21 -> must not hydrate stale restart banner
  const alreadyUpgraded = hydrateReadyUpdateFromPending(
    {
      version: '0.4.21',
      releaseTag: 'v0.4.21',
      releaseName: 'Keel v0.4.21',
      notes: '### 修复\n- 保留待重启入口',
      pubDate: null,
      htmlUrl: null,
      downloadedPath: '',
      stagedAppPath: null,
      targetAppPath: null,
      readyToRestart: true,
      sha256Verified: true,
      savedAt: '',
    },
    '0.4.21',
  );
  assert.equal(alreadyUpgraded, null);
});

test('summarizeActiveWorkForRestart detects active conversations and subtasks without double counting', () => {
  const idle = summarizeActiveWorkForRestart({
    runningThreadIds: new Set(),
    projects: [{ id: 't1', threadSource: 'chat', projectState: 'idle' }],
  });
  assert.equal(idle.hasActiveWork, false);
  assert.equal(idle.label, null);

  const mixed = summarizeActiveWorkForRestart({
    runningThreadIds: new Set(['t1', 'sub1']),
    projects: [
      { id: 't1', threadSource: 'chat', projectState: 'running' },
      { id: 'sub1', threadSource: 'subagent', delegatedStatus: 'running', projectState: 'running' },
      { id: 'sub2', threadSource: 'subagent', delegatedStatus: 'running', projectState: 'idle' },
    ],
  });
  assert.equal(mixed.hasActiveWork, true);
  assert.equal(mixed.conversationCount, 1);
  assert.equal(mixed.subtaskCount, 2);
  assert.match(mixed.label ?? '', /1 个运行中的对话/);
  assert.match(mixed.label ?? '', /2 个运行中的子任务/);
});

test('What’s New triggers once on upgrade, never on fresh install, same version, or downgrade', () => {
  // Fresh install (no lastSeenVersion, no matching pendingUpdate) -> record silently, do NOT show
  const fresh = evaluateWhatsNewOnStartup({
    currentVersion: '0.4.20',
    lastSeenVersion: null,
    pendingUpdate: null,
  });
  assert.deepEqual(fresh, { action: 'record_silent', currentVersion: '0.4.20' });

  // Upgrade from 0.4.19 -> 0.4.20 -> show once
  const upgraded = evaluateWhatsNewOnStartup({
    currentVersion: 'v0.4.20',
    lastSeenVersion: '0.4.19',
    pendingUpdate: null,
  });
  assert.deepEqual(upgraded, {
    action: 'show_whats_new',
    currentVersion: '0.4.20',
    previousVersion: '0.4.19',
  });

  // Prerelease -> stable upgrade triggers once
  assert.equal(isVersionUpgrade('0.4.20-rc.1', '0.4.20'), true);
  assert.equal(compareSemver('0.4.20-beta.10', '0.4.20-beta.2'), 1);

  // Same version after closing dialog -> never pop up again
  const same = evaluateWhatsNewOnStartup({
    currentVersion: '0.4.20',
    lastSeenVersion: '0.4.20',
    pendingUpdate: null,
  });
  assert.deepEqual(same, { action: 'noop', currentVersion: '0.4.20' });

  // Downgrade -> no-op
  const downgrade = evaluateWhatsNewOnStartup({
    currentVersion: '0.4.19',
    lastSeenVersion: '0.4.20',
    pendingUpdate: null,
  });
  assert.deepEqual(downgrade, { action: 'noop', currentVersion: '0.4.19' });

  // Post-updater launch when legacy version had not written lastSeenVersion yet, but pendingUpdate matches
  const postLegacyUpdate = evaluateWhatsNewOnStartup({
    currentVersion: '0.4.20',
    lastSeenVersion: null,
    pendingUpdate: {
      version: '0.4.20',
      releaseTag: 'v0.4.20',
      releaseName: 'Keel v0.4.20',
      notes: '### 新增\n- 更新日志弹窗',
      pubDate: '2026-12-17',
      htmlUrl: null,
      downloadedPath: '',
      stagedAppPath: null,
      targetAppPath: null,
      readyToRestart: false,
      sha256Verified: true,
      savedAt: '2026-12-17T00:00:00Z',
    },
  });
  assert.deepEqual(postLegacyUpdate, {
    action: 'show_whats_new',
    currentVersion: '0.4.20',
    previousVersion: null,
  });
});

test('3-level release notes fallback resolves cached -> bundled CHANGELOG.md -> online -> empty', () => {
  // Level 1: Cached pre-restart notes take priority when meaningful
  const lvl1 = resolveVersionReleaseNotes({
    targetVersion: '0.4.20',
    pendingUpdate: {
      version: '0.4.20',
      releaseTag: 'v0.4.20',
      releaseName: 'Keel v0.4.20',
      notes: '### 新增\n- 来自重启前缓存的更新说明',
      pubDate: '2026-12-17T06:00:00Z',
      htmlUrl: 'https://github.com/langchou/keel/releases/tag/v0.4.20',
      downloadedPath: '',
      stagedAppPath: null,
      targetAppPath: null,
      readyToRestart: false,
      sha256Verified: true,
      savedAt: '2026-12-17T06:01:00Z',
    },
    bundledChangelogMd: CHANGELOG_MD,
    onlineRelease: {
      version: '0.4.20',
      notes: '### 修复\n- 在线版本说明',
    },
  });
  assert.equal(lvl1.source, 'cached');
  assert.equal(lvl1.categories.length, 1);
  assert.equal(lvl1.categories[0].label, '新增');
  assert.match(lvl1.categories[0].items[0], /来自重启前缓存/);

  // Level 2: Blank/boilerplate cached notes fall back cleanly to bundled CHANGELOG.md
  const lvl2 = resolveVersionReleaseNotes({
    targetVersion: '0.4.20',
    pendingUpdate: {
      version: '0.4.20',
      releaseTag: 'v0.4.20',
      releaseName: 'Keel v0.4.20',
      notes: '## Keel v0.4.20\n',
      pubDate: null,
      htmlUrl: null,
      downloadedPath: '',
      stagedAppPath: null,
      targetAppPath: null,
      readyToRestart: false,
      sha256Verified: true,
      savedAt: '',
    },
    bundledChangelogMd: CHANGELOG_MD,
    onlineRelease: null,
  });
  assert.equal(lvl2.source, 'bundled');
  assert.equal(lvl2.pubDate, '2026-12-17');
  assert.deepEqual(
    lvl2.categories.map((c) => c.label),
    ['新增', '修复', '优化'],
  );

  // Also verify v0.4.18 & v0.4.19 exist and parse cleanly in bundled CHANGELOG.md
  for (const ver of ['0.4.18', '0.4.19', '0.4.20']) {
    const sec = extractChangelogSection(CHANGELOG_MD, ver);
    assert.ok(sec, `CHANGELOG.md must contain v${ver}`);
    assert.equal(hasMeaningfulReleaseNotes(sec.body), true);
    const cats = parseCategorizedReleaseNotes(sec.body);
    assert.ok(cats.length >= 2, `v${ver} should contain categorized sections`);
  }

  // Level 3: Version absent from cache and CHANGELOG.md falls back to online Release notes
  const lvl3 = resolveVersionReleaseNotes({
    targetVersion: '0.4.99',
    pendingUpdate: null,
    bundledChangelogMd: CHANGELOG_MD,
    onlineRelease: {
      version: '0.4.99',
      releaseTag: 'v0.4.99',
      notes: '- feat(updater): add two-stage restart confirmation\n- fix(ui): guard IME Escape',
      pubDate: '2026-12-20T00:00:00Z',
      htmlUrl: 'https://github.com/langchou/keel/releases/tag/v0.4.99',
    },
  });
  assert.equal(lvl3.source, 'online');
  assert.deepEqual(
    lvl3.categories.map((c) => c.label),
    ['新增', '修复'],
  );
  assert.match(lvl3.categories[0].items[0], /\*\*updater\*\*/);

  // Empty fallback when all 3 sources lack content
  const empty = resolveVersionReleaseNotes({
    targetVersion: '0.9.9',
    pendingUpdate: null,
    bundledChangelogMd: CHANGELOG_MD,
    onlineRelease: null,
  });
  assert.equal(empty.source, 'empty');
  assert.equal(empty.notes, '');

  // Cross-version isolation: deferred v0.4.21 pendingUpdate must NOT leak htmlUrl/pubDate into v0.4.20 notes
  const isolated = resolveVersionReleaseNotes({
    targetVersion: '0.4.20',
    pendingUpdate: {
      version: '0.4.21',
      releaseTag: 'v0.4.21',
      releaseName: 'Keel v0.4.21',
      notes: '### 新增\n- 下一版本内容',
      pubDate: '2026-12-25',
      htmlUrl: 'https://github.com/langchou/keel/releases/tag/v0.4.21',
      downloadedPath: '',
      stagedAppPath: null,
      targetAppPath: null,
      readyToRestart: true,
      sha256Verified: true,
      savedAt: '2026-12-25T00:00:00Z',
    },
    bundledChangelogMd: CHANGELOG_MD,
    onlineRelease: null,
  });
  assert.equal(isolated.source, 'bundled');
  assert.equal(isolated.htmlUrl, null);
  assert.equal(isolated.pubDate, '2026-12-17');

  // Nested sub-bullets stay attached to parent item; mixed prose falls back to raw Markdown
  const nested = parseCategorizedReleaseNotes(
    '### 新增\n- 主功能\n  - 子项 A\n  - 子项 B\n\n### 修复\n- 单项修复',
  );
  assert.equal(nested.length, 2);
  assert.equal(nested[0].items.length, 1);
  assert.match(nested[0].items[0], /子项 A[\s\S]*子项 B/);

  const mixedProse = parseCategorizedReleaseNotes(
    '### 新增\n- 功能 A\n\n### 升级说明\n升级前请确保本地配置已同步。',
  );
  assert.deepEqual(mixedProse, []);
});

test('toSafeHttpUrl enforces strict http/https protocol allowlist', () => {
  assert.equal(
    toSafeHttpUrl('https://github.com/langchou/keel/releases/tag/v0.4.20'),
    'https://github.com/langchou/keel/releases/tag/v0.4.20',
  );
  assert.equal(
    toSafeHttpUrl('https://git.example.com/acme/keel/releases/tag/v0.4.20'),
    'https://git.example.com/acme/keel/releases/tag/v0.4.20',
  );
  assert.equal(toSafeHttpUrl('http://127.0.0.1:3000/releases'), 'http://127.0.0.1:3000/releases');
  assert.equal(toSafeHttpUrl('javascript:alert(1)'), null);
  assert.equal(toSafeHttpUrl('file:///etc/passwd'), null);
  assert.equal(toSafeHttpUrl('data:text/html,<h1>x</h1>'), null);
  assert.equal(toSafeHttpUrl(''), null);
  assert.equal(toSafeHttpUrl(null), null);
});

test('Escape + IME protection blocks modal close during active or recent CJK composition', () => {
  // Normal Escape closes modal
  assert.equal(shouldCloseDialogOnEscape({ key: 'Escape', isComposing: false, keyCode: 27 }), true);

  // Non-Escape never closes
  assert.equal(shouldCloseDialogOnEscape({ key: 'Enter', isComposing: false, keyCode: 13 }), false);

  // Default-prevented Escape never closes
  assert.equal(
    shouldCloseDialogOnEscape({ key: 'Escape', isComposing: false, defaultPrevented: true }),
    false,
  );

  // Active IME states MUST block Escape dismissal
  assert.equal(shouldCloseDialogOnEscape({ key: 'Escape', isComposing: true }), false);
  assert.equal(shouldCloseDialogOnEscape({ key: 'Escape', keyCode: 229 }), false);
  assert.equal(shouldCloseDialogOnEscape({ key: 'Escape', which: 229 }), false);
  assert.equal(shouldCloseDialogOnEscape({ key: 'Process' }), false);
  assert.equal(shouldCloseDialogOnEscape({ key: 'Escape' }, true), false);

  // Recent compositionend latch (within 280ms) MUST block ghost Escape on macOS WKWebView
  const justEnded = performance.now() - 30;
  assert.equal(shouldCloseDialogOnEscape({ key: 'Escape' }, false, justEnded), false);

  // Expired compositionend latch (> 280ms) allows normal Escape again
  const longAgo = performance.now() - 600;
  assert.equal(shouldCloseDialogOnEscape({ key: 'Escape' }, false, longAgo), true);

  // DialogShell source must wire composition listeners, stack guard, blur reset & shouldCloseDialogOnEscape
  const overlaysSrc = fs.readFileSync(
    path.join(REPO_ROOT, 'src/components/motion/Overlays.tsx'),
    'utf8',
  );
  assert.match(overlaysSrc, /shouldCloseDialogOnEscape/);
  assert.match(overlaysSrc, /compositionstart/);
  assert.match(overlaysSrc, /compositionend/);
  assert.match(overlaysSrc, /openDialogStack/);
  assert.match(overlaysSrc, /stopImmediatePropagation/);
  assert.match(overlaysSrc, /onWindowBlur/);
});

test('generate-release-notes.py extracts CHANGELOG.md, writes latest.json, and falls back to categorized git log', () => {
  const scriptPath = path.join(REPO_ROOT, 'scripts/generate-release-notes.py');
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'keel-relnotes-test-'));
  try {
    // 1. Extract v0.4.20 from real CHANGELOG.md + build latest.json
    const assetsPath = path.join(tmpDir, 'assets.json');
    const sumsPath = path.join(tmpDir, 'SHA256SUMS.txt');
    const bodyOut = path.join(tmpDir, 'release-notes.md');
    const latestJsonOut = path.join(tmpDir, 'latest.json');
    const fakeSha = 'a'.repeat(64);
    fs.writeFileSync(
      assetsPath,
      JSON.stringify([
        {
          name: 'Keel_0.4.20_aarch64.app.tar.gz',
          browser_download_url: 'https://github.com/langchou/keel/releases/download/v0.4.20/Keel_0.4.20_aarch64.app.tar.gz',
          size: 12345678,
        },
        {
          name: 'Keel_0.4.20_x64.msi',
          browser_download_url: 'https://github.com/langchou/keel/releases/download/v0.4.20/Keel_0.4.20_x64.msi',
          size: 22222222,
        },
        {
          name: 'Keel_0.4.20_x64-setup.exe',
          browser_download_url: 'https://github.com/langchou/keel/releases/download/v0.4.20/Keel_0.4.20_x64-setup.exe',
          size: 21111111,
        },
        {
          name: 'SHA256SUMS.txt',
          browser_download_url: 'https://github.com/langchou/keel/releases/download/v0.4.20/SHA256SUMS.txt',
          size: 120,
        },
        {
          name: 'latest.json',
          browser_download_url: 'https://github.com/langchou/keel/releases/download/v0.4.20/latest.json',
          size: 400,
        },
      ]),
    );
    fs.writeFileSync(sumsPath, `${fakeSha}  Keel_0.4.20_aarch64.app.tar.gz\n`);

    execFileSync(
      'python3',
      [
        scriptPath,
        '--tag=v0.4.20',
        `--changelog=${path.join(REPO_ROOT, 'CHANGELOG.md')}`,
        `--assets-json=${assetsPath}`,
        `--checksums-file=${sumsPath}`,
        '--pub-date=2026-12-17T08:00:00Z',
        `--body-out=${bodyOut}`,
        `--latest-json-out=${latestJsonOut}`,
      ],
      { stdio: 'pipe' },
    );

    const bodyMd = fs.readFileSync(bodyOut, 'utf8');
    assert.match(bodyMd, /^## Keel v0\.4\.20/);
    assert.match(bodyMd, /### 新增/);
    assert.match(bodyMd, /### 修复/);
    assert.match(bodyMd, /### 优化/);

    const latest = JSON.parse(fs.readFileSync(latestJsonOut, 'utf8'));
    assert.equal(latest.version, '0.4.20');
    assert.equal(latest.tag, 'v0.4.20');
    assert.equal(latest.pub_date, '2026-12-17T08:00:00Z');
    assert.match(latest.notes, /### 新增/);
    assert.equal(latest.platforms['darwin-aarch64'].sha256, fakeSha);
    assert.equal(latest.platforms['windows-x86_64'].name, 'Keel_0.4.20_x64.msi');
    assert.equal(latest.platforms['windows-x86_64-nsis'].name, 'Keel_0.4.20_x64-setup.exe');
    assert.equal(Object.keys(latest.platforms).length, 3);

    // Leading-dash custom notes work cleanly via `--custom-notes=...`
    const dashOut = path.join(tmpDir, 'dash-custom.md');
    execFileSync(
      'python3',
      [
        scriptPath,
        '--tag=v0.4.20',
        '--custom-notes=--- custom divider\n- 手动补充说明',
        `--body-out=${dashOut}`,
      ],
      { stdio: 'pipe' },
    );
    assert.match(fs.readFileSync(dashOut, 'utf8'), /手动补充说明/);

    // 2. Fallback to categorized git log when version is absent from CHANGELOG.md
    const gitRepo = path.join(tmpDir, 'repo');
    fs.mkdirSync(gitRepo);
    const git = (...args) =>
      execFileSync('git', args, {
        cwd: gitRepo,
        env: {
          ...process.env,
          GIT_AUTHOR_NAME: 'Test',
          GIT_AUTHOR_EMAIL: 'test@example.com',
          GIT_COMMITTER_NAME: 'Test',
          GIT_COMMITTER_EMAIL: 'test@example.com',
        },
        stdio: 'pipe',
      });
    git('init', '-q');
    fs.writeFileSync(path.join(gitRepo, 'a.txt'), '1\n');
    git('add', '.');
    git('commit', '-q', '-m', 'chore: initial commit');
    git('tag', 'v0.4.20');

    fs.writeFileSync(path.join(gitRepo, 'a.txt'), '2\n');
    git('add', '.');
    git('commit', '-q', '-m', 'feat(updater): confirm restart before relaunch');

    fs.writeFileSync(path.join(gitRepo, 'a.txt'), '3\n');
    git('add', '.');
    git('commit', '-q', '-m', 'fix(dialog): guard escape key during IME composition');
    // Tag a prerelease v0.4.21-rc.1 in between to verify SemVer 2.0 tag ordering for stable v0.4.21
    git('tag', 'v0.4.21-rc.1');

    fs.writeFileSync(path.join(gitRepo, 'a.txt'), '4\n');
    git('add', '.');
    git('commit', '-q', '-m', 'perf(changelog): parse sections in single pass');

    fs.writeFileSync(path.join(gitRepo, 'a.txt'), '5\n');
    git('add', '.');
    git('commit', '-q', '-m', 'chore(ci): update release notes pipeline');

    fs.writeFileSync(path.join(gitRepo, 'a.txt'), '6\n');
    git('add', '.');
    git('commit', '-q', '-m', 'chore: release v0.4.21');

    const fallbackOut = path.join(tmpDir, 'fallback.md');
    execFileSync(
      'python3',
      [
        scriptPath,
        '--tag',
        'v0.4.21',
        '--changelog',
        path.join(gitRepo, 'CHANGELOG.md'),
        '--repo-dir',
        gitRepo,
        '--body-out',
        fallbackOut,
      ],
      { stdio: 'pipe' },
    );

    const fallbackMd = fs.readFileSync(fallbackOut, 'utf8');
    assert.match(fallbackMd, /^## Keel v0\.4\.21/);
    assert.match(fallbackMd, /### 新增[\s\S]*\*\*updater\*\*：confirm restart before relaunch/);
    assert.match(fallbackMd, /### 修复[\s\S]*\*\*dialog\*\*：guard escape key during IME composition/);
    assert.match(fallbackMd, /### 优化[\s\S]*\*\*changelog\*\*：parse sections in single pass/);
    assert.match(fallbackMd, /### 其他变更[\s\S]*\*\*ci\*\*：update release notes pipeline/);
    assert.ok(!fallbackMd.includes('release v0.4.21'), 'release bump commit should be excluded');
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('version helpers normalize cleanly and app version files remain untouched', () => {
  assert.equal(cleanVersionString('v0.4.20'), '0.4.20');
  assert.equal(isSameVersion('v0.4.20', '0.4.20'), true);
  assert.equal(isSameVersion('0.4.20+build.1', '0.4.20'), true);

  const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, 'package.json'), 'utf8'));
  const tauriConf = JSON.parse(
    fs.readFileSync(path.join(REPO_ROOT, 'src-tauri/tauri.conf.json'), 'utf8'),
  );
  assert.match(pkg.version, /^\d+\.\d+\.\d+/);
  assert.equal(pkg.version, tauriConf.version);
});

test('public updater defaults target GitHub without hardcoded private Gitea domain', () => {
  const privateHost = ['gitea', 'ss' + 'my', 'net'].join('.');
  const privateRepo = ['jon' + 'ty', 'keel'].join('/');
  const filesToCheck = [
    'src-tauri/src/types.rs',
    'src-tauri/src/store/schema.rs',
    'src-tauri/src/updater.rs',
    'src/components/settings/UpdateSection.tsx',
    'src/components/MeshView.tsx',
    'src/data/seed.ts',
    'src/lib/ipc.ts',
    'scripts/install-keel-server.sh',
  ];
  for (const rel of filesToCheck) {
    const content = fs.readFileSync(path.join(REPO_ROOT, rel), 'utf8');
    assert.ok(!content.includes(privateHost), `${rel} must not hardcode private host`);
    assert.ok(!content.includes(privateRepo), `${rel} must not hardcode private repo`);
  }

  const seedSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/data/seed.ts'), 'utf8');
  assert.match(seedSrc, /updateGiteaUrl:\s*'https:\/\/github\.com'/);
  assert.match(seedSrc, /updateGiteaRepo:\s*'langchou\/keel'/);

  const updateSectionSrc = fs.readFileSync(
    path.join(REPO_ROOT, 'src/components/settings/UpdateSection.tsx'),
    'utf8',
  );
  assert.match(updateSectionSrc, /DEFAULT_UPDATE_URL\s*=\s*'https:\/\/github\.com'/);
  assert.match(updateSectionSrc, /DEFAULT_UPDATE_REPO\s*=\s*'langchou\/keel'/);
  assert.match(updateSectionSrc, /classifyUpdateSource/);
  assert.match(updateSectionSrc, /GitHub 官方/);
  assert.match(updateSectionSrc, /GitHub 镜像/);
  assert.match(updateSectionSrc, /自托管 Gitea/);

  const meshViewSrc = fs.readFileSync(path.join(REPO_ROOT, 'src/components/MeshView.tsx'), 'utf8');
  assert.match(meshViewSrc, /DEFAULT_UPDATE_URL\s*=\s*'https:\/\/github\.com'/);
  assert.match(meshViewSrc, /DEFAULT_UPDATE_REPO\s*=\s*'langchou\/keel'/);
  assert.match(meshViewSrc, /releases\/latest\/download\/install-keel-server\.sh/);
});
