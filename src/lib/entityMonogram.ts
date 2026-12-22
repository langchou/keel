export const ENTITY_MONOGRAM_TONES = [
  'slate',
  'cobalt',
  'teal',
  'emerald',
  'amber',
  'orange',
  'rose',
  'violet',
] as const;

export type EntityMonogramTone = (typeof ENTITY_MONOGRAM_TONES)[number];

export type EntityMonogramStatus =
  | 'idle'
  | 'working'
  | 'starting'
  | 'waiting'
  | 'blocked'
  | 'done'
  | 'error';

export type EntityMonogramVariant = 'default' | 'coordinator';

const CJK_CHAR_RE = /[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\u3040-\u30ff\uac00-\ud7af]/;
const VALID_CHAR_RE = /[A-Za-z0-9\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\u3040-\u30ff\uac00-\ud7af]/;
const DELIMITER_RE = /[-_\s./:]+/;

/**
 * Deterministic 32-bit FNV-1a hash used to map any entity seed consistently to one of 8 palettes.
 * Whitespace-only or empty seeds consistently fall back to `'keel-entity'`.
 */
export function hashEntitySeed(seed: string): number {
  const input = (seed ?? '').trim().toLowerCase() || 'keel-entity';
  let hash = 0x811c9dc5;
  for (let i = 0; i < input.length; i += 1) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return hash >>> 0;
}

/**
 * Resolve one of 8 low-saturation engineering color tones deterministically from `seed`.
 */
export function resolveEntityTone(seed: string): EntityMonogramTone {
  const idx = hashEntitySeed(seed) % ENTITY_MONOGRAM_TONES.length;
  return ENTITY_MONOGRAM_TONES[idx];
}

function firstAlnumChar(segment: string): string | null {
  for (let i = 0; i < segment.length; i += 1) {
    const ch = segment[i];
    if (/[A-Za-z0-9]/.test(ch)) return ch.toUpperCase();
  }
  return null;
}

function deriveFromCandidate(raw?: string | null): string | null {
  const trimmed = (raw ?? '').trim();
  if (!trimmed) return null;

  // Skip leading punctuation, sigils (`@`, `#`, `$`, `—`), or pictographs to reach the first valid glyph.
  const firstValidMatch = VALID_CHAR_RE.exec(trimmed);
  if (!firstValidMatch) return null;

  const effective = trimmed.slice(firstValidMatch.index);
  const firstCodePoint = Array.from(effective)[0] ?? '';
  if (firstCodePoint && CJK_CHAR_RE.test(firstCodePoint)) {
    return firstCodePoint;
  }

  // Split by structural delimiters and discard punctuation/emoji-only tokens.
  const parts = effective
    .split(DELIMITER_RE)
    .filter((part) => VALID_CHAR_RE.test(part));

  if (parts.length >= 2) {
    const firstPartMatch = VALID_CHAR_RE.exec(parts[0]);
    if (firstPartMatch && CJK_CHAR_RE.test(firstPartMatch[0])) {
      return firstPartMatch[0];
    }
    const c1 = firstAlnumChar(parts[0]);
    const c2 = firstAlnumChar(parts[1]);
    if (c1 && c2) return `${c1}${c2}`;
    if (c1) return c1;
  }

  const single = parts[0] ?? effective;

  // CamelCase / PascalCase boundary (e.g. `devLead` -> `DL`, `CodeReview` -> `CR`)
  const camelMatch = /^([A-Za-z])[a-z]+([A-Z])/.exec(single);
  if (camelMatch) {
    return `${camelMatch[1].toUpperCase()}${camelMatch[2].toUpperCase()}`;
  }

  // Alpha prefix + numeric suffix (e.g. `worker1` -> `W1`, `bot2` -> `B2`)
  const alphaNumMatch = /^([A-Za-z])[A-Za-z]*(\d+)$/.exec(single);
  if (alphaNumMatch) {
    return `${alphaNumMatch[1].toUpperCase()}${alphaNumMatch[2][0]}`;
  }

  const alnum = single.replace(/[^A-Za-z0-9]/g, '');
  if (alnum.length >= 2) {
    return alnum.slice(0, 2).toUpperCase();
  }
  if (alnum.length === 1) {
    return alnum.toUpperCase();
  }

  const cjkMatch = CJK_CHAR_RE.exec(effective);
  if (cjkMatch) {
    return cjkMatch[0];
  }

  return null;
}

/**
 * Derive a deterministic 1-2 character engineering monogram from a handle or name:
 * - `@chief` -> `CH`
 * - `@dev-lead` -> `DL`
 * - `@prd` -> `PR`
 * - `@ops-hk` -> `OH`
 * - `worker-1` -> `W1`
 * - `总管` -> `总`
 * Punctuation-only, symbol-only, or emoji-only labels fall back cleanly to `fallbackSeed` then `'BT'`.
 */
export function deriveEntityMonogram(
  label?: string | null,
  fallbackSeed?: string | null,
): string {
  return deriveFromCandidate(label) ?? deriveFromCandidate(fallbackSeed) ?? 'BT';
}

export function computeEntityMonogramFontSize(size: number, glyphCount: number): number {
  const ratio = glyphCount <= 1 ? 0.52 : 0.42;
  return Math.max(8.5, Math.round(size * ratio * 2) / 2);
}
