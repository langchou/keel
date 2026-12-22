import test from 'node:test';
import assert from 'node:assert/strict';
import {
  isGlobalSpaceRepo,
  isUnsafeWorkspaceScanPath,
  resolveSafeWorkspaceScanPath,
} from '../src/lib/workspacePathGuard.ts';

test('isGlobalSpaceRepo recognizes all unbound free-space sentinels', () => {
  for (const sentinel of [null, undefined, '', '   ', 'global', 'global-space', 'free', '自由空间']) {
    assert.equal(isGlobalSpaceRepo(sentinel), true, `expected global sentinel: ${String(sentinel)}`);
  }
  assert.equal(isGlobalSpaceRepo('keel'), false);
  assert.equal(isGlobalSpaceRepo('my-repo'), false);
});

test('isUnsafeWorkspaceScanPath rejects filesystem root, $HOME root, and macOS TCC media/library dirs', () => {
  const blocked = [
    null,
    undefined,
    '',
    '/',
    '///',
    '~',
    '~/',
    '$HOME',
    '${HOME}',
    '/Users',
    '/Users/dev',
    '/Users/dev/',
    '//Users//dev',
    '/Users/dev/.',
    '/Users/dev/code/..',
    '/Users/dev/./Music',
    '~/.',
    '~/./Pictures',
    '~/code/../Music',
    '~//Music',
    '/Users/dev/Pictures/.',
    '/home',
    '/home/alice',
    'C:\\',
    'C:\\Users\\alice',
    'C:\\Users\\alice\\',
    'C:\\Users\\alice\\code\\..',
    '~/Music',
    '~/Music/Music/Media.localized',
    '~/Pictures',
    '~/Pictures/Photos Library.photoslibrary',
    '~/Movies',
    '~/Library',
    '~/Library/Mail',
    '/Users/dev/Music',
    '/Users/dev/pictures/album',
    '/Users/dev/Movies/TV.tvlibrary',
    '/Users/dev/Library/Containers',
    '/Users/dev/code/keel/Music Library.musiclibrary',
    '/Users/dev/code/keel/Photos Library.PhotosLibrary',
    '/Users/dev/code/keel/TV.tvlibrary',
  ];

  for (const p of blocked) {
    assert.equal(
      isUnsafeWorkspaceScanPath(p),
      true,
      `expected unsafe scan path to be blocked: ${String(p)}`,
    );
  }
});

test('isUnsafeWorkspaceScanPath allows legitimate code repositories and repo-internal Music/Library folders', () => {
  const allowed = [
    '/Users/dev/code/keel',
    '/Users/dev/code/keel/.keel-worktrees/keel-fix-1',
    '/Users/dev/code/app/src/Music',
    '/Users/dev/code/app/src/Pictures',
    '/Users/dev/code/app/Library',
    '/Users/dev/Documents/my-repo',
    '/Users/dev/Desktop/demo-project',
    '/Users/dev/.keel/workspace',
    '/tmp/keel-test-repo',
  ];

  for (const p of allowed) {
    assert.equal(
      isUnsafeWorkspaceScanPath(p),
      false,
      `expected legitimate repo path to be allowed: ${p}`,
    );
  }
});

test('resolveSafeWorkspaceScanPath blocks global-space and unsafe paths while preserving valid repos', () => {
  assert.equal(resolveSafeWorkspaceScanPath('global', '/Users/dev/code/keel'), null);
  assert.equal(resolveSafeWorkspaceScanPath('global-space', '/Users/dev/code/keel'), null);
  assert.equal(resolveSafeWorkspaceScanPath('keel', '/Users/dev'), null);
  assert.equal(resolveSafeWorkspaceScanPath('keel', '/Users/dev/Music'), null);
  assert.equal(resolveSafeWorkspaceScanPath('keel', '~/Pictures'), null);
  assert.equal(
    resolveSafeWorkspaceScanPath('keel', '/Users/dev/code/keel'),
    '/Users/dev/code/keel',
  );
});
