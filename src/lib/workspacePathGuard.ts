/**
 * Frontend defense-in-depth guards preventing Keel UI panels (file watcher, file explorer tree,
 * code search) from ever invoking recursive scans against global/free-space sentinels, filesystem
 * roots, `$HOME` root, or macOS TCC-protected media/library directories (`~/Music`, `~/Pictures`,
 * `~/Movies`, `~/Library`, `*.musiclibrary`, `*.photoslibrary`, `*.tvlibrary`).
 */

const FREE_SPACE_SENTINELS = new Set(['global', 'global-space', 'free', '自由空间']);

const MACOS_TCC_PROTECTED_HOME_SUBDIRS = new Set(['music', 'pictures', 'movies', 'library']);

const MACOS_TCC_MEDIA_BUNDLE_EXTENSIONS = new Set([
  'musiclibrary',
  'photoslibrary',
  'tvlibrary',
  'photolibrary',
  'migratedphotolibrary',
  'aplibrary',
  'ituneslibrary',
]);

/** Returns true when a thread's `repo` field denotes the unbound global/free space. */
export function isGlobalSpaceRepo(repo: string | null | undefined): boolean {
  if (!repo) return true;
  const trimmed = repo.trim().toLowerCase();
  return trimmed.length === 0 || FREE_SPACE_SENTINELS.has(trimmed);
}

/**
 * Lexically resolves `.` and `..` segments in a slash-normalized path while preserving any
 * leading `/`, `~`, `$HOME`, `${HOME}`, or Windows drive anchor (`C:`).
 */
function normalizeLexicalSlashPath(rawPath: string): string {
  const collapsed = rawPath.trim().replace(/\\/g, '/').replace(/\/+/g, '/');
  if (!collapsed) return '';

  let prefix = '';
  let rest = collapsed;
  if (collapsed.startsWith('/')) {
    prefix = '/';
    rest = collapsed.slice(1);
  } else if (collapsed === '~' || collapsed.startsWith('~/')) {
    prefix = '~';
    rest = collapsed.startsWith('~/') ? collapsed.slice(2) : '';
  } else if (/^\$home(\/|$)/i.test(collapsed)) {
    prefix = '$home';
    rest = collapsed.length > 5 ? collapsed.slice(6) : '';
  } else if (/^\$\{home\}(\/|$)/i.test(collapsed)) {
    prefix = '${home}';
    rest = collapsed.length > 7 ? collapsed.slice(8) : '';
  } else if (/^[a-zA-Z]:/.test(collapsed)) {
    prefix = collapsed.slice(0, 2);
    rest = collapsed.slice(2).replace(/^\/+/, '');
  }

  const hasAnchor = prefix.length > 0;
  const stack: string[] = [];
  for (const seg of rest.split('/')) {
    if (!seg || seg === '.') continue;
    if (seg === '..') {
      if (stack.length > 0 && stack[stack.length - 1] !== '..') {
        stack.pop();
      } else if (!hasAnchor) {
        stack.push('..');
      }
    } else {
      stack.push(seg);
    }
  }

  if (prefix === '/') {
    return stack.length === 0 ? '/' : `/${stack.join('/')}`;
  }
  if (prefix) {
    return stack.length === 0 ? prefix : `${prefix}/${stack.join('/')}`;
  }
  return stack.join('/');
}

/**
 * Returns true if `rawPath` is a filesystem root (`/` or `C:\`), `$HOME` root (`~`, `/Users/<name>`,
 * `/home/<name>`, `C:\Users\<name>`), `/Users` / `/home`, or a macOS TCC-protected media/library
 * directory (`~/Music`, `~/Pictures`, `~/Movies`, `~/Library`, `*.musiclibrary`, `*.photoslibrary`,
 * `*.tvlibrary`, etc.).
 *
 * Project subdirectories named `Music` or `Library` inside a normal repository (e.g.
 * `/Users/alice/code/app/src/Library`) remain allowed.
 */
export function isUnsafeWorkspaceScanPath(rawPath: string | null | undefined): boolean {
  if (!rawPath) return true;
  const trimmed = normalizeLexicalSlashPath(rawPath);
  if (!trimmed) return true;

  // Bare filesystem roots: `/`, `C:`
  if (trimmed === '/' || /^[a-zA-Z]:$/.test(trimmed)) {
    return true;
  }
  const lower = trimmed.toLowerCase();

  // Explicit home root tokens
  if (
    lower === '~' ||
    lower === '$home' ||
    lower === '${home}' ||
    lower === '/users' ||
    lower === '/home' ||
    /^[a-z]:\/users$/i.test(lower)
  ) {
    return true;
  }

  // Any macOS media library bundle segment anywhere in the path
  const segments = lower.split('/').filter(Boolean);
  for (const seg of segments) {
    const dotIdx = seg.lastIndexOf('.');
    if (dotIdx > 0 && dotIdx < seg.length - 1) {
      const ext = seg.slice(dotIdx + 1);
      if (MACOS_TCC_MEDIA_BUNDLE_EXTENSIONS.has(ext)) {
        return true;
      }
    }
  }

  // Exact home root: `/Users/<user>`, `/home/<user>`, `C:/Users/<user>`
  if (
    (lower.startsWith('/users/') || lower.startsWith('/home/')) &&
    segments.length === 2
  ) {
    return true;
  }
  if (/^[a-z]:\/users\/[^/]+$/i.test(lower)) {
    return true;
  }

  // Home-anchored macOS TCC protected media/library subdirs:
  // `~/Music`, `$HOME/Pictures`, `/Users/<user>/Movies`, `/Users/<user>/Library/...`
  let homeRelativeFirstSeg: string | null = null;
  if (lower.startsWith('~/')) {
    homeRelativeFirstSeg = lower.slice(2).split('/')[0] ?? null;
  } else if (lower.startsWith('$home/')) {
    homeRelativeFirstSeg = lower.slice(6).split('/')[0] ?? null;
  } else if (lower.startsWith('${home}/')) {
    homeRelativeFirstSeg = lower.slice(8).split('/')[0] ?? null;
  } else if (lower.startsWith('/users/') && segments.length >= 3) {
    homeRelativeFirstSeg = segments[2] ?? null;
  }

  if (homeRelativeFirstSeg && MACOS_TCC_PROTECTED_HOME_SUBDIRS.has(homeRelativeFirstSeg)) {
    return true;
  }

  return false;
}

/** Returns a safe workspace scan root or `null` if the path is unsafe/unbound. */
export function resolveSafeWorkspaceScanPath(
  repo: string | null | undefined,
  candidatePath: string | null | undefined,
): string | null {
  if (isGlobalSpaceRepo(repo)) return null;
  if (!candidatePath) return null;
  const trimmed = candidatePath.trim();
  if (!trimmed || isUnsafeWorkspaceScanPath(trimmed)) {
    return null;
  }
  return trimmed;
}
