import { isImeComposingEvent } from './ime.ts';
import type {
  PendingUpdateRecord,
  UpdateCheckResult,
  UpdateInstallResult,
} from '../types/ipc.ts';

export interface ParsedSemver {
  major: number;
  minor: number;
  patch: number;
  prerelease: string | null;
}

export function cleanVersionString(raw?: string | null): string {
  const trimmed = (raw ?? '').trim();
  if (!trimmed) return '';
  const parsed = parseSemver(trimmed);
  if (parsed) {
    return parsed.prerelease
      ? `${parsed.major}.${parsed.minor}.${parsed.patch}-${parsed.prerelease}`
      : `${parsed.major}.${parsed.minor}.${parsed.patch}`;
  }
  return trimmed.replace(/^v/i, '');
}

export function parseSemver(raw?: string | null): ParsedSemver | null {
  const trimmed = (raw ?? '').trim();
  if (!trimmed) return null;
  const stripped = trimmed.replace(/^v/i, '');
  const withoutBuild = stripped.split('+')[0]?.trim() ?? '';
  if (!withoutBuild) return null;

  const dashIdx = withoutBuild.indexOf('-');
  const core = dashIdx >= 0 ? withoutBuild.slice(0, dashIdx) : withoutBuild;
  const preRaw = dashIdx >= 0 ? withoutBuild.slice(dashIdx + 1).trim() : null;
  if (dashIdx >= 0 && !preRaw) return null;

  const parts = core.split('.');
  if (parts.length < 2 || parts.length > 3) return null;
  if (!parts.every((p) => /^\d+$/.test(p))) return null;

  const major = Number(parts[0]);
  const minor = Number(parts[1]);
  const patch = parts.length === 3 ? Number(parts[2]) : 0;
  if (!Number.isSafeInteger(major) || !Number.isSafeInteger(minor) || !Number.isSafeInteger(patch)) {
    return null;
  }

  return { major, minor, patch, prerelease: preRaw || null };
}

function comparePrerelease(a: string, b: string): number {
  const aParts = a.split('.');
  const bParts = b.split('.');
  const len = Math.max(aParts.length, bParts.length);
  for (let i = 0; i < len; i += 1) {
    const ai = aParts[i];
    const bi = bParts[i];
    if (ai === undefined) return -1;
    if (bi === undefined) return 1;
    if (ai === bi) continue;
    const aNum = /^\d+$/.test(ai);
    const bNum = /^\d+$/.test(bi);
    if (aNum && bNum) {
      const diff = Number(ai) - Number(bi);
      if (diff !== 0) return diff < 0 ? -1 : 1;
    } else if (aNum) {
      return -1;
    } else if (bNum) {
      return 1;
    } else {
      return ai < bi ? -1 : 1;
    }
  }
  return 0;
}

export function compareSemver(aRaw?: string | null, bRaw?: string | null): number | null {
  const a = parseSemver(aRaw);
  const b = parseSemver(bRaw);
  if (!a || !b) return null;
  if (a.major !== b.major) return a.major < b.major ? -1 : 1;
  if (a.minor !== b.minor) return a.minor < b.minor ? -1 : 1;
  if (a.patch !== b.patch) return a.patch < b.patch ? -1 : 1;
  if (a.prerelease === null && b.prerelease === null) return 0;
  if (a.prerelease === null) return 1;
  if (b.prerelease === null) return -1;
  return comparePrerelease(a.prerelease, b.prerelease);
}

export function isSameVersion(aRaw?: string | null, bRaw?: string | null): boolean {
  const cmp = compareSemver(aRaw, bRaw);
  if (cmp !== null) return cmp === 0;
  const ca = cleanVersionString(aRaw);
  const cb = cleanVersionString(bRaw);
  return Boolean(ca && cb && ca.toLowerCase() === cb.toLowerCase());
}

/**
 * Returns true strictly when `currentVersion > previousVersion` according to SemVer 2.0.
 */
export function isVersionUpgrade(
  previousVersion?: string | null,
  currentVersion?: string | null,
): boolean {
  if (!previousVersion || !currentVersion) return false;
  const cmp = compareSemver(currentVersion, previousVersion);
  return cmp !== null && cmp > 0;
}

/* ── Two-Stage Download & Deferred Restart State Machine ── */

export interface ReadyUpdateState {
  version: string;
  releaseTag: string;
  releaseName: string;
  notes: string;
  pubDate: string | null;
  htmlUrl: string | null;
  downloadedPath: string;
  installedPath: string | null;
  sha256Verified: boolean;
  deferred: boolean;
}

export interface InstallCompletionOutcome {
  readyUpdate: ReadyUpdateState | null;
  shouldOpenRestartModal: boolean;
}

/**
 * Derive UI state transition when `updater_install` resolves.
 * Never triggers an automatic restart; when `readyToRestart` is true, surfaces the confirmation modal.
 */
export function resolveInstallCompletion(
  installResult: UpdateInstallResult,
  updateInfo?: UpdateCheckResult | null,
): InstallCompletionOutcome {
  if (!installResult.ok || !installResult.readyToRestart) {
    return { readyUpdate: null, shouldOpenRestartModal: false };
  }

  const version = cleanVersionString(installResult.version || updateInfo?.latestVersion);
  const releaseTag =
    installResult.releaseTag?.trim() ||
    updateInfo?.releaseTag?.trim() ||
    (version ? `v${version}` : '');
  const releaseName =
    installResult.releaseName?.trim() ||
    updateInfo?.releaseName?.trim() ||
    (version ? `Keel v${version}` : 'Keel 更新');
  const notes =
    (installResult.releaseNotes && installResult.releaseNotes.trim()) ||
    (updateInfo && isSameVersion(updateInfo.latestVersion, version)
      ? updateInfo.releaseNotes?.trim() ?? ''
      : '');
  const pubDate =
    installResult.publishedAt ??
    (updateInfo && isSameVersion(updateInfo.latestVersion, version)
      ? updateInfo.publishedAt ?? null
      : null);
  const htmlUrl =
    installResult.htmlUrl ??
    (updateInfo && isSameVersion(updateInfo.latestVersion, version)
      ? updateInfo.htmlUrl ?? null
      : null);

  return {
    readyUpdate: {
      version,
      releaseTag,
      releaseName,
      notes,
      pubDate,
      htmlUrl,
      downloadedPath: installResult.downloadedPath,
      installedPath: installResult.installedPath ?? null,
      sha256Verified: installResult.sha256Verified,
      deferred: false,
    },
    shouldOpenRestartModal: true,
  };
}

/**
 * Hydrate a deferred ready-to-restart entry on startup from persisted disk state.
 */
export function hydrateReadyUpdateFromPending(
  pending: PendingUpdateRecord | null | undefined,
  currentVersion: string,
): ReadyUpdateState | null {
  if (!pending || !pending.readyToRestart) return null;
  if (!isVersionUpgrade(currentVersion, pending.version)) return null;
  const version = cleanVersionString(pending.version);
  if (!version) return null;
  return {
    version,
    releaseTag: pending.releaseTag?.trim() || `v${version}`,
    releaseName: pending.releaseName?.trim() || `Keel v${version}`,
    notes: pending.notes ?? '',
    pubDate: pending.pubDate ?? null,
    htmlUrl: pending.htmlUrl ?? null,
    downloadedPath: pending.downloadedPath ?? '',
    installedPath: pending.stagedAppPath ?? null,
    sha256Verified: Boolean(pending.sha256Verified),
    deferred: true,
  };
}

/**
 * Keep the downloaded update ready after the user chooses "稍后重启".
 */
export function deferReadyUpdate(state: ReadyUpdateState | null): ReadyUpdateState | null {
  if (!state) return null;
  return state.deferred ? state : { ...state, deferred: true };
}

export interface ActiveWorkRestartSummary {
  hasActiveWork: boolean;
  conversationCount: number;
  subtaskCount: number;
  label: string | null;
}

export const IDLE_ACTIVE_WORK: ActiveWorkRestartSummary = Object.freeze({
  hasActiveWork: false,
  conversationCount: 0,
  subtaskCount: 0,
  label: null,
});

/**
 * Strict protocol allowlist for external release/token URLs rendered in updater UI.
 * Rejects `javascript:`, `data:`, `file:`, and malformed URLs.
 */
export function toSafeHttpUrl(raw?: string | null): string | null {
  const trimmed = (raw ?? '').trim();
  if (!trimmed) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
      return null;
    }
    return parsed.toString();
  } catch {
    return null;
  }
}

export function summarizeActiveWorkForRestart(params: {
  runningThreadIds: ReadonlySet<string>;
  projects: ReadonlyArray<{
    id: string;
    threadSource?: string | null;
    delegatedStatus?: string | null;
    projectState?: string | null;
  }>;
}): ActiveWorkRestartSummary {
  const { runningThreadIds, projects } = params;
  const subagentIds = new Set<string>();
  const activeSubagentIds = new Set<string>();

  for (const p of projects) {
    if (p.threadSource === 'subagent') {
      subagentIds.add(p.id);
      if (
        p.delegatedStatus === 'running' ||
        p.projectState === 'running' ||
        runningThreadIds.has(p.id)
      ) {
        activeSubagentIds.add(p.id);
      }
    }
  }

  let conversationCount = 0;
  for (const tid of runningThreadIds) {
    if (!subagentIds.has(tid)) {
      conversationCount += 1;
    }
  }

  const subtaskCount = activeSubagentIds.size;
  const hasActiveWork = conversationCount > 0 || subtaskCount > 0;
  if (!hasActiveWork) {
    return IDLE_ACTIVE_WORK;
  }

  const parts: string[] = [];
  if (conversationCount > 0) parts.push(`${conversationCount} 个运行中的对话`);
  if (subtaskCount > 0) parts.push(`${subtaskCount} 个运行中的子任务`);

  return {
    hasActiveWork: true,
    conversationCount,
    subtaskCount,
    label: `当前有 ${parts.join('和 ')}，立即重启会中断正在进行的执行，建议等待完成或先选择「稍后重启」。`,
  };
}

/* ── Startup What's New Trigger Policy ── */

export type StartupWhatsNewDecision =
  | { action: 'record_silent'; currentVersion: string }
  | { action: 'show_whats_new'; currentVersion: string; previousVersion: string | null }
  | { action: 'noop'; currentVersion: string };

/**
 * Determine whether to show the post-upgrade What's New dialog on startup:
 * - Fresh install (no `lastSeenVersion` and no matching `pendingUpdate`): silently record `currentVersion`, do not show.
 * - Upgraded (`currentVersion > lastSeenVersion`, or `pendingUpdate.version === currentVersion` when `lastSeenVersion` was absent): show once.
 * - Same version or downgrade: no-op.
 */
export function evaluateWhatsNewOnStartup(params: {
  currentVersion: string;
  lastSeenVersion?: string | null;
  pendingUpdate?: PendingUpdateRecord | null;
}): StartupWhatsNewDecision {
  const current = cleanVersionString(params.currentVersion);
  if (!current || !parseSemver(current)) {
    return { action: 'noop', currentVersion: current };
  }

  const lastSeen = cleanVersionString(params.lastSeenVersion);
  if (!lastSeen) {
    if (params.pendingUpdate && isSameVersion(params.pendingUpdate.version, current)) {
      return {
        action: 'show_whats_new',
        currentVersion: current,
        previousVersion: null,
      };
    }
    return { action: 'record_silent', currentVersion: current };
  }

  if (isVersionUpgrade(lastSeen, current)) {
    return {
      action: 'show_whats_new',
      currentVersion: current,
      previousVersion: lastSeen,
    };
  }

  return { action: 'noop', currentVersion: current };
}

/* ── Changelog Extraction, Categorization & 3-Level Release Notes Fallback ── */

export interface ExtractedChangelogSection {
  version: string;
  date: string | null;
  body: string;
}

const SECTION_HEADING_RE = /^##\s+\[?v?([0-9]+\.[0-9]+(?:\.[0-9]+)?(?:-[0-9A-Za-z.-]+)?)\]?(?:\s*[-—–]\s*(\d{4}-\d{2}-\d{2}))?\s*$/;

/**
 * Extract the exact `## [vX.Y.Z]` / `## X.Y.Z` section from a Keep-a-Changelog style Markdown file.
 * Runs in a single linear O(n) pass over lines.
 */
export function extractChangelogSection(
  changelogMd: string,
  targetVersion: string,
): ExtractedChangelogSection | null {
  const targetClean = cleanVersionString(targetVersion);
  if (!targetClean || !changelogMd) return null;

  const lines = changelogMd.replace(/\r\n?/g, '\n').split('\n');
  let capturing = false;
  let matchedVersion = targetClean;
  let matchedDate: string | null = null;
  const collected: string[] = [];

  for (const line of lines) {
    if (line.startsWith('## ')) {
      if (capturing) break;
      const m = SECTION_HEADING_RE.exec(line.trim());
      if (m && isSameVersion(m[1], targetClean)) {
        capturing = true;
        matchedVersion = cleanVersionString(m[1]);
        matchedDate = m[2] ?? null;
      }
      continue;
    }
    if (capturing) {
      collected.push(line);
    }
  }

  if (!capturing) return null;
  const body = collected.join('\n').trim();
  if (!body) return null;
  return {
    version: matchedVersion,
    date: matchedDate,
    body,
  };
}

/**
 * Returns true if release notes contain meaningful body lines beyond an empty version heading or placeholder.
 */
export function hasMeaningfulReleaseNotes(raw?: string | null): boolean {
  if (!raw) return false;
  const meaningfulLines = raw
    .replace(/\r\n?/g, '\n')
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => {
      if (!line) return false;
      if (/^#{1,3}\s*(?:Keel\s+)?\[?v?\d+\.\d+(?:\.\d+)?(?:-[0-9A-Za-z.-]+)?\]?(?:\s*[-—–]\s*\d{4}-\d{2}-\d{2})?\s*$/i.test(line)) {
        return false;
      }
      if (/^[-*]\s*(?:Maintenance release|Initial release|暂无更新说明|无更新日志)\.?$/i.test(line)) {
        return false;
      }
      return true;
    });
  return meaningfulLines.length > 0;
}

export type ReleaseNoteCategoryKey = 'added' | 'fixed' | 'improved' | 'other';

export interface ReleaseNoteCategory {
  key: ReleaseNoteCategoryKey;
  label: string;
  items: string[];
}

const CATEGORY_LABELS: Record<ReleaseNoteCategoryKey, string> = {
  added: '新增',
  fixed: '修复',
  improved: '优化',
  other: '其他变更',
};

const CATEGORY_ORDER: readonly ReleaseNoteCategoryKey[] = ['added', 'fixed', 'improved', 'other'];

function mapHeadingToCategory(headingText: string): ReleaseNoteCategoryKey | null {
  const normalized = headingText.trim().toLowerCase();
  if (
    normalized.includes('新增') ||
    normalized.includes('新功能') ||
    normalized.includes('added') ||
    normalized.includes('feature')
  ) {
    return 'added';
  }
  if (
    normalized.includes('修复') ||
    normalized.includes('问题修复') ||
    normalized.includes('bug') ||
    normalized.includes('fix')
  ) {
    return 'fixed';
  }
  if (
    normalized.includes('优化') ||
    normalized.includes('改进') ||
    normalized.includes('性能') ||
    normalized.includes('improv') ||
    normalized.includes('perf') ||
    normalized.includes('refactor') ||
    normalized.includes('polish')
  ) {
    return 'improved';
  }
  if (
    normalized.includes('其他') ||
    normalized.includes('变更') ||
    normalized.includes('维护') ||
    normalized.includes('other') ||
    normalized.includes('changed') ||
    normalized.includes('chore') ||
    normalized.includes('maintenance')
  ) {
    return 'other';
  }
  return null;
}

const CONVENTIONAL_BULLET_RE = /^(feat|feature|fix|bugfix|perf|refactor|style|improve|chore|ci|docs|test|build)(?:\(([^)]+)\))?(!)?:\s*(.+)$/i;

function classifyConventionalBullet(text: string): {
  key: ReleaseNoteCategoryKey;
  cleaned: string;
} | null {
  const m = CONVENTIONAL_BULLET_RE.exec(text.trim());
  if (!m) return null;
  const kind = m[1].toLowerCase();
  const scope = m[2]?.trim();
  const body = m[4].trim();
  let key: ReleaseNoteCategoryKey = 'other';
  if (kind === 'feat' || kind === 'feature') key = 'added';
  else if (kind === 'fix' || kind === 'bugfix') key = 'fixed';
  else if (kind === 'perf' || kind === 'refactor' || kind === 'style' || kind === 'improve') {
    key = 'improved';
  }
  const cleaned = scope ? `**${scope}**：${body}` : body;
  return { key, cleaned };
}

/**
 * Parse release notes Markdown into categorized「新增 / 修复 / 优化 / 其他变更」groups.
 * Supports both explicit `### 新增 / ### 修复 / ### 优化` sections and flat Conventional Commit bullet lists.
 */
export function parseCategorizedReleaseNotes(markdown?: string | null): ReleaseNoteCategory[] {
  if (!markdown || !markdown.trim()) return [];

  const buckets: Record<ReleaseNoteCategoryKey, string[]> = {
    added: [],
    fixed: [],
    improved: [],
    other: [],
  };

  const lines = markdown.replace(/\r\n?/g, '\n').split('\n');
  let activeCategory: ReleaseNoteCategoryKey | null = null;
  let sawExplicitCategoryHeading = false;
  const uncategorizedBullets: string[] = [];

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (!trimmed) continue;

    // Skip top-level version heading like "## Keel v0.4.20"
    if (/^##\s+/.test(trimmed)) continue;

    const subHeading = /^###+\s+(.+)$/.exec(trimmed);
    if (subHeading) {
      const mapped = mapHeadingToCategory(subHeading[1]);
      if (mapped) {
        activeCategory = mapped;
        sawExplicitCategoryHeading = true;
      } else {
        activeCategory = 'other';
      }
      continue;
    }

    const indentMatch = /^(\s*)[-*+]\s+(.+)$/.exec(rawLine);
    if (indentMatch) {
      const indentLen = indentMatch[1].replace(/\t/g, '  ').length;
      const itemText = indentMatch[2].trim();
      if (!itemText) continue;

      // Indented sub-bullet attaches to the parent bullet instead of flattening counts
      if (indentLen >= 2) {
        if (activeCategory && buckets[activeCategory].length > 0) {
          const arr = buckets[activeCategory];
          arr[arr.length - 1] = `${arr[arr.length - 1]}\n  - ${itemText}`;
          continue;
        }
        if (!activeCategory && uncategorizedBullets.length > 0) {
          const lastIdx = uncategorizedBullets.length - 1;
          uncategorizedBullets[lastIdx] = `${uncategorizedBullets[lastIdx]}\n  - ${itemText}`;
          continue;
        }
      }

      if (activeCategory) {
        buckets[activeCategory].push(itemText);
      } else {
        uncategorizedBullets.push(itemText);
      }
      continue;
    }

    // Continuation line for the last bullet in current category
    if (activeCategory && buckets[activeCategory].length > 0 && /^\s{2,}/.test(rawLine)) {
      const arr = buckets[activeCategory];
      arr[arr.length - 1] = `${arr[arr.length - 1]} ${trimmed}`;
      continue;
    }

    // Mixed non-bullet prose paragraph (e.g. migration guide / callout): fall back to full
    // Markdown rendering so no explanatory paragraph is ever silently dropped.
    return [];
  }

  if (uncategorizedBullets.length > 0) {
    let classifiedAny = false;
    for (const item of uncategorizedBullets) {
      const conv = classifyConventionalBullet(item);
      if (conv) {
        buckets[conv.key].push(conv.cleaned);
        classifiedAny = true;
      } else {
        buckets.other.push(item);
      }
    }
    if (!sawExplicitCategoryHeading && !classifiedAny) {
      // Plain unstructured bullet list: still surface under "其他变更" only if we have categories;
      // otherwise let caller render full Markdown directly without forcing an artificial label.
      return [];
    }
  }

  return CATEGORY_ORDER.filter((key) => buckets[key].length > 0).map((key) => ({
    key,
    label: CATEGORY_LABELS[key],
    items: buckets[key],
  }));
}

export type ReleaseNotesSource = 'cached' | 'bundled' | 'online' | 'empty';

export interface ResolvedVersionReleaseNotes {
  version: string;
  releaseTag: string;
  releaseName: string;
  notes: string;
  categories: ReleaseNoteCategory[];
  pubDate: string | null;
  htmlUrl: string | null;
  source: ReleaseNotesSource;
}

export interface OnlineReleaseCandidate {
  version: string;
  releaseTag?: string | null;
  releaseName?: string | null;
  notes?: string | null;
  pubDate?: string | null;
  htmlUrl?: string | null;
}

/**
 * 3-level fallback for version release notes:
 * 1. Cached pre-restart update package notes (`pendingUpdate`)
 * 2. Bundled `CHANGELOG.md` section matching `targetVersion`
 * 3. Online Gitea Release notes matching `targetVersion` (if available)
 */
export function resolveVersionReleaseNotes(params: {
  targetVersion: string;
  pendingUpdate?: PendingUpdateRecord | null;
  bundledChangelogMd: string;
  onlineRelease?: OnlineReleaseCandidate | null;
}): ResolvedVersionReleaseNotes {
  const version = cleanVersionString(params.targetVersion);
  const defaultTag = version ? `v${version}` : '';
  const defaultName = version ? `Keel v${version}` : 'Keel';

  const matchingPending =
    params.pendingUpdate && isSameVersion(params.pendingUpdate.version, version)
      ? params.pendingUpdate
      : null;

  const matchingOnline =
    params.onlineRelease && isSameVersion(params.onlineRelease.version, version)
      ? params.onlineRelease
      : null;

  // Level 1: Cached pre-restart update notes
  if (matchingPending && hasMeaningfulReleaseNotes(matchingPending.notes)) {
    const notes = matchingPending.notes.trim();
    return {
      version,
      releaseTag: matchingPending.releaseTag?.trim() || defaultTag,
      releaseName: matchingPending.releaseName?.trim() || defaultName,
      notes,
      categories: parseCategorizedReleaseNotes(notes),
      pubDate: matchingPending.pubDate ?? matchingOnline?.pubDate ?? null,
      htmlUrl: matchingPending.htmlUrl ?? matchingOnline?.htmlUrl ?? null,
      source: 'cached',
    };
  }

  // Level 2: Bundled CHANGELOG.md
  const bundled = extractChangelogSection(params.bundledChangelogMd, version);
  if (bundled && hasMeaningfulReleaseNotes(bundled.body)) {
    return {
      version,
      releaseTag: matchingOnline?.releaseTag?.trim() || defaultTag,
      releaseName: matchingOnline?.releaseName?.trim() || defaultName,
      notes: bundled.body,
      categories: parseCategorizedReleaseNotes(bundled.body),
      pubDate: bundled.date ?? matchingOnline?.pubDate ?? matchingPending?.pubDate ?? null,
      htmlUrl: matchingOnline?.htmlUrl ?? matchingPending?.htmlUrl ?? null,
      source: 'bundled',
    };
  }

  // Level 3: Online Release notes
  if (matchingOnline && hasMeaningfulReleaseNotes(matchingOnline.notes)) {
    const notes = matchingOnline.notes!.trim();
    return {
      version,
      releaseTag: matchingOnline.releaseTag?.trim() || defaultTag,
      releaseName: matchingOnline.releaseName?.trim() || defaultName,
      notes,
      categories: parseCategorizedReleaseNotes(notes),
      pubDate: matchingOnline.pubDate ?? matchingPending?.pubDate ?? null,
      htmlUrl: matchingOnline.htmlUrl ?? matchingPending?.htmlUrl ?? null,
      source: 'online',
    };
  }

  return {
    version,
    releaseTag: matchingOnline?.releaseTag?.trim() || defaultTag,
    releaseName: matchingOnline?.releaseName?.trim() || defaultName,
    notes: '',
    categories: [],
    pubDate: matchingOnline?.pubDate ?? matchingPending?.pubDate ?? null,
    htmlUrl: matchingOnline?.htmlUrl ?? matchingPending?.htmlUrl ?? null,
    source: 'empty',
  };
}

/* ── Escape + IME Modal Dismissal Protection ── */

export interface EscapeKeyEventLike {
  key: string;
  isComposing?: boolean;
  keyCode?: number;
  which?: number;
  defaultPrevented?: boolean;
}

/**
 * Guards modal Escape dismissal so CJK IME candidate cancellation never closes a dialog prematurely.
 */
export function shouldCloseDialogOnEscape(
  e: EscapeKeyEventLike,
  imeComposing = false,
  lastCompositionEndTs = 0,
  postLatch = false,
): boolean {
  if (e.defaultPrevented) return false;
  if (e.key !== 'Escape') return false;
  if (isImeComposingEvent(e as KeyboardEvent, imeComposing, lastCompositionEndTs, postLatch)) {
    return false;
  }
  return true;
}
