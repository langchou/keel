import React, { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Marked, type Token, type Tokens, type TokenizerAndRendererExtension } from 'marked';
import {
  ArrowUpRight,
  Check,
  Code,
  Copy,
  FileText,
  Maximize,
  Table,
  Workflow,
  WrapText,
  X,
} from 'lucide-react';
import { ipc } from '../lib/ipc';
import {
  highlightCodeHtml,
  parseTodoLinkRef,
  preprocessMarkdownSource,
  STREAMING_EXT_HREF,
  STREAMING_FILE_HREF,
  STREAMING_PENDING_HREF,
  STREAMING_TODO_HREF,
} from '../lib/markdownHighlight';
import { InlineHtmlVisualCard, isInlineVisualLanguage } from './InlineHtmlVisualCard';
import { DialogShell } from './motion/Overlays';
import '../styles/composer-chat-orca.css';

/* ============================================================================
   1. CommonMark / GFM AST Lexer (`marked`) + LaTeX Math Extensions
   ============================================================================ */

interface BlockMathToken {
  type: 'blockMath';
  raw: string;
  text: string;
}

interface InlineMathToken {
  type: 'inlineMath';
  raw: string;
  text: string;
}

type KeelMarkdownToken = Token | BlockMathToken | InlineMathToken;

const blockMathExtension: TokenizerAndRendererExtension = {
  name: 'blockMath',
  level: 'block',
  start(src) {
    return src.indexOf('$$');
  },
  tokenizer(src) {
    const single = /^\$\$([^\n$]+?)\$\$(?:[ \t]*\n|$)/.exec(src);
    if (single) {
      return {
        type: 'blockMath',
        raw: single[0],
        text: single[1].trim(),
      };
    }
    const multi = /^\$\$[ \t]*\n([\s\S]+?)\n[ \t]*\$\$(?:[ \t]*\n|$)/.exec(src);
    if (multi) {
      return {
        type: 'blockMath',
        raw: multi[0],
        text: multi[1].trim(),
      };
    }
    return undefined;
  },
};

const inlineMathExtension: TokenizerAndRendererExtension = {
  name: 'inlineMath',
  level: 'inline',
  start(src) {
    return src.indexOf('$');
  },
  tokenizer(src) {
    if (src.startsWith('$$')) return undefined;
    const m = /^\$(?!\s)((?:\\\$|[^$\n])+?)\$(?!\$)/.exec(src);
    if (!m) return undefined;
    const inner = m[1];
    if (!inner.trim() || /\s$/.test(inner)) return undefined;
    const nextChar = src[m[0].length] ?? '';
    if (/[0-9]/.test(nextChar)) return undefined;
    return {
      type: 'inlineMath',
      raw: m[0],
      text: inner.trim(),
    };
  },
};

const keelMarked = new Marked({
  gfm: true,
  breaks: true,
  extensions: [blockMathExtension, inlineMathExtension],
});

function decodeFileHref(href: string): string {
  const withoutScheme = href.replace(/^file:\/\//i, '');
  const hashIdx = withoutScheme.indexOf('#');
  const rawPath = hashIdx >= 0 ? withoutScheme.slice(0, hashIdx) : withoutScheme;
  const hashPart = hashIdx >= 0 ? withoutScheme.slice(hashIdx) : '';
  try {
    return `${decodeURIComponent(rawPath)}${hashPart}`;
  } catch {
    return `${rawPath}${hashPart}`;
  }
}

export function lexKeelMarkdown(source: string, streaming = false): KeelMarkdownToken[] {
  const prepared = preprocessMarkdownSource(source, streaming);
  if (!prepared.trim()) return [];
  const rawTokens = keelMarked.lexer(prepared) as KeelMarkdownToken[];
  return rawTokens.filter((tok) => tok.type !== 'space');
}

/* ============================================================================
   2. Zero-CDN Pure-React Typographic LaTeX Math Renderer ($...$ & $$...$$)
   ============================================================================ */

const LATEX_SYMBOLS: Record<string, string> = {
  // Lowercase Greek
  alpha: 'α',
  beta: 'β',
  gamma: 'γ',
  delta: 'δ',
  epsilon: 'ϵ',
  varepsilon: 'ε',
  zeta: 'ζ',
  eta: 'η',
  theta: 'θ',
  vartheta: 'ϑ',
  iota: 'ι',
  kappa: 'κ',
  lambda: 'λ',
  mu: 'μ',
  nu: 'ν',
  xi: 'ξ',
  pi: 'π',
  varpi: 'ϖ',
  rho: 'ρ',
  varrho: 'ϱ',
  sigma: 'σ',
  varsigma: 'ς',
  tau: 'τ',
  upsilon: 'υ',
  phi: 'ϕ',
  varphi: 'φ',
  chi: 'χ',
  psi: 'ψ',
  omega: 'ω',
  // Uppercase Greek
  Gamma: 'Γ',
  Delta: 'Δ',
  Theta: 'Θ',
  Lambda: 'Λ',
  Xi: 'Ξ',
  Pi: 'Π',
  Sigma: 'Σ',
  Upsilon: 'Υ',
  Phi: 'Φ',
  Psi: 'Ψ',
  Omega: 'Ω',
  // Operators, relations & arrows
  pm: '±',
  mp: '∓',
  times: '×',
  div: '÷',
  cdot: '·',
  cdots: '⋯',
  ldots: '…',
  dots: '…',
  vdots: '⋮',
  ddots: '⋱',
  ast: '∗',
  star: '⋆',
  circ: '∘',
  bullet: '•',
  oplus: '⊕',
  otimes: '⊗',
  odot: '⊙',
  neq: '≠',
  ne: '≠',
  le: '≤',
  leq: '≤',
  ge: '≥',
  geq: '≥',
  ll: '≪',
  gg: '≫',
  approx: '≈',
  simeq: '≃',
  sim: '∼',
  equiv: '≡',
  cong: '≅',
  propto: '∝',
  in: '∈',
  notin: '∉',
  ni: '∋',
  subset: '⊂',
  subseteq: '⊆',
  supset: '⊃',
  supseteq: '⊇',
  cup: '∪',
  cap: '∩',
  setminus: '∖',
  emptyset: '∅',
  varnothing: '∅',
  forall: '∀',
  exists: '∃',
  nexists: '∄',
  neg: '¬',
  lnot: '¬',
  land: '∧',
  wedge: '∧',
  lor: '∨',
  vee: '∨',
  implies: '⟹',
  iff: '⟺',
  to: '→',
  rightarrow: '→',
  leftarrow: '←',
  leftrightarrow: '↔',
  Rightarrow: '⇒',
  Leftarrow: '⇐',
  Leftrightarrow: '⇔',
  mapsto: '↦',
  uparrow: '↑',
  downarrow: '↓',
  infty: '∞',
  partial: '∂',
  nabla: '∇',
  aleph: 'ℵ',
  hbar: 'ℏ',
  ell: 'ℓ',
  Re: 'ℜ',
  Im: 'ℑ',
  angle: '∠',
  perp: '⊥',
  parallel: '∥',
  triangle: '△',
  therefore: '∴',
  because: '∵',
  degree: '°',
  prime: '′',
  dagger: '†',
  ddagger: '‡',
  langle: '⟨',
  rangle: '⟩',
  lfloor: '⌊',
  rfloor: '⌋',
  lceil: '⌈',
  rceil: '⌉',
  mid: '∣',
  vert: '|',
  Vert: '∥',
  '|': '∥',
  '{': '{',
  '}': '}',
  '%': '%',
  _: '_',
  '&': '&',
  '#': '#',
  $: '$',
  ',': '\u2009',
  ';': '\u2005',
  ':': '\u2005',
  '!': '',
  ' ': '\u00A0',
  quad: '\u2003',
  qquad: '\u2003\u2003',
};

const LATEX_BIG_OPS: Record<string, string> = {
  sum: '∑',
  prod: '∏',
  coprod: '∐',
  int: '∫',
  iint: '∬',
  iiint: '∭',
  oint: '∮',
  bigcup: '⋃',
  bigcap: '⋂',
  bigoplus: '⨁',
  bigotimes: '⨂',
  lim: 'lim',
  limsup: 'lim sup',
  liminf: 'lim inf',
  sup: 'sup',
  inf: 'inf',
  max: 'max',
  min: 'min',
  argmax: 'arg max',
  argmin: 'arg min',
};

const LATEX_ROMAN_FUNCS = new Set([
  'sin',
  'cos',
  'tan',
  'cot',
  'sec',
  'csc',
  'arcsin',
  'arccos',
  'arctan',
  'sinh',
  'cosh',
  'tanh',
  'log',
  'ln',
  'exp',
  'det',
  'dim',
  'gcd',
  'lcm',
  'hom',
  'ker',
  'deg',
  'arg',
  'Pr',
  'mod',
  'bmod',
  'pmod',
  'rank',
  'tr',
  'diag',
  'sgn',
  'softmax',
  'sigmoid',
]);

const BLACKBOARD_MAP: Record<string, string> = {
  C: 'ℂ',
  E: '𝔼',
  F: '𝔽',
  H: 'ℍ',
  N: 'ℕ',
  P: 'ℙ',
  Q: 'ℚ',
  R: 'ℝ',
  Z: 'ℤ',
  '1': '𝟙',
};

const ACCENT_MARKS: Record<string, string> = {
  hat: '^',
  widehat: '^',
  tilde: '~',
  widetilde: '~',
  vec: '→',
  bar: '¯',
  dot: '˙',
  ddot: '¨',
};

const REL_SYMBOLS = new Set([
  '=',
  '<',
  '>',
  '≠',
  '≤',
  '≥',
  '≪',
  '≫',
  '≈',
  '≃',
  '∼',
  '≡',
  '≅',
  '∝',
  '∈',
  '∉',
  '⊂',
  '⊆',
  '⊃',
  '⊇',
  '→',
  '←',
  '↔',
  '⇒',
  '⇐',
  '⇔',
  '⟹',
  '⟺',
  '↦',
]);

const BIN_SYMBOLS = new Set(['+', '-', '±', '∓', '×', '÷', '·', '∗', '⊕', '⊗', '∪', '∩', '∧', '∨']);

const MAX_MATH_DEPTH = 14;

interface MathCursor {
  src: string;
  pos: number;
}

function skipSpaces(cur: MathCursor): void {
  while (cur.pos < cur.src.length && /\s/.test(cur.src[cur.pos])) {
    cur.pos += 1;
  }
}

function readBracedGroup(cur: MathCursor): string {
  skipSpaces(cur);
  if (cur.pos >= cur.src.length) return '';
  if (cur.src[cur.pos] !== '{') {
    if (cur.src[cur.pos] === '\\') {
      const start = cur.pos;
      cur.pos += 1;
      if (cur.pos < cur.src.length && /[a-zA-Z]/.test(cur.src[cur.pos])) {
        while (cur.pos < cur.src.length && /[a-zA-Z]/.test(cur.src[cur.pos])) cur.pos += 1;
      } else if (cur.pos < cur.src.length) {
        cur.pos += 1;
      }
      return cur.src.slice(start, cur.pos);
    }
    const ch = cur.src[cur.pos];
    cur.pos += 1;
    return ch;
  }

  cur.pos += 1; // skip '{'
  let depth = 1;
  const start = cur.pos;
  while (cur.pos < cur.src.length && depth > 0) {
    const ch = cur.src[cur.pos];
    if (ch === '\\' && cur.pos + 1 < cur.src.length) {
      cur.pos += 2;
      continue;
    }
    if (ch === '{') depth += 1;
    else if (ch === '}') depth -= 1;
    if (depth > 0) cur.pos += 1;
  }
  const inner = cur.src.slice(start, cur.pos);
  if (cur.pos < cur.src.length && cur.src[cur.pos] === '}') {
    cur.pos += 1;
  }
  return inner;
}

function readOptionalBracketGroup(cur: MathCursor): string | null {
  skipSpaces(cur);
  if (cur.pos >= cur.src.length || cur.src[cur.pos] !== '[') return null;
  cur.pos += 1;
  let depth = 1;
  const start = cur.pos;
  while (cur.pos < cur.src.length && depth > 0) {
    const ch = cur.src[cur.pos];
    if (ch === '[') depth += 1;
    else if (ch === ']') depth -= 1;
    if (depth > 0) cur.pos += 1;
  }
  const inner = cur.src.slice(start, cur.pos);
  if (cur.pos < cur.src.length && cur.src[cur.pos] === ']') cur.pos += 1;
  return inner;
}

function splitTopLevel(src: string, delimiter: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let start = 0;
  let i = 0;
  while (i < src.length) {
    if (src[i] === '{') {
      depth += 1;
      i += 1;
      continue;
    }
    if (src[i] === '}') {
      depth = Math.max(0, depth - 1);
      i += 1;
      continue;
    }
    if (depth === 0 && src.startsWith(delimiter, i)) {
      parts.push(src.slice(start, i));
      i += delimiter.length;
      start = i;
      continue;
    }
    if (src[i] === '\\' && delimiter !== '\\\\' && i + 1 < src.length) {
      i += 2;
      continue;
    }
    i += 1;
  }
  parts.push(src.slice(start));
  return parts;
}

function parseMathToNodes(
  src: string,
  display: boolean,
  keyPrefix: string,
  depth = 0,
): React.ReactNode[] {
  if (!src || depth > MAX_MATH_DEPTH) {
    return src ? [<span key={`${keyPrefix}-lim`}>{src}</span>] : [];
  }

  const cur: MathCursor = { src, pos: 0 };
  const out: React.ReactNode[] = [];
  let seq = 0;

  const parseAtom = (): { node: React.ReactNode; isBigOp?: boolean } | null => {
    skipSpaces(cur);
    if (cur.pos >= cur.src.length) return null;
    const ch = cur.src[cur.pos];
    const k = `${keyPrefix}-${seq++}`;

    if (ch === '{') {
      const inner = readBracedGroup(cur);
      return {
        node: <span key={k}>{parseMathToNodes(inner, display, `${k}g`, depth + 1)}</span>,
      };
    }

    if (ch === '\\') {
      cur.pos += 1;
      if (cur.pos >= cur.src.length) return { node: <span key={k}>\</span> };

      // Single-char escaped command (`\\`, `\,`, `\{`, etc.)
      if (!/[a-zA-Z]/.test(cur.src[cur.pos])) {
        const esc = cur.src[cur.pos];
        cur.pos += 1;
        if (esc === '\\') {
          return { node: <br key={k} /> };
        }
        const mapped = LATEX_SYMBOLS[esc] ?? esc;
        return { node: <span key={k} className="md-math-rm">{mapped}</span> };
      }

      const cmdStart = cur.pos;
      while (cur.pos < cur.src.length && /[a-zA-Z]/.test(cur.src[cur.pos])) {
        cur.pos += 1;
      }
      const cmd = cur.src.slice(cmdStart, cur.pos);

      // Environments: \begin{env} ... \end{env}
      if (cmd === 'begin') {
        const env = readBracedGroup(cur).trim();
        const endToken = `\\end{${env}}`;
        const endIdx = cur.src.indexOf(endToken, cur.pos);
        const body = endIdx >= 0 ? cur.src.slice(cur.pos, endIdx) : cur.src.slice(cur.pos);
        cur.pos = endIdx >= 0 ? endIdx + endToken.length : cur.src.length;

        const rawRows = splitTopLevel(body.trim(), '\\\\').filter((r) => r.trim().length > 0);
        const gridRows = rawRows.map((r) => splitTopLevel(r, '&'));
        const cols = Math.max(1, ...gridRows.map((r) => r.length));

        const delims: Record<string, [string, string]> = {
          pmatrix: ['(', ')'],
          bmatrix: ['[', ']'],
          Bmatrix: ['{', '}'],
          vmatrix: ['|', '|'],
          Vmatrix: ['‖', '‖'],
          cases: ['{', ''],
        };
        const [leftD, rightD] = delims[env] ?? ['', ''];
        const alignLeft = env === 'cases' || env === 'aligned' || env === 'align';

        return {
          node: (
            <span key={k} className="md-math-matrix-wrap">
              {leftD && (
                <span className="md-math-matrix-delim" aria-hidden="true">
                  {leftD}
                </span>
              )}
              <span
                className={`md-math-matrix ${alignLeft ? 'align-left' : ''}`}
                style={{ gridTemplateColumns: `repeat(${cols}, auto)` }}
              >
                {gridRows.flatMap((row, ri) =>
                  Array.from({ length: cols }, (_, ci) => (
                    <span key={`${k}-c${ri}-${ci}`}>
                      {parseMathToNodes((row[ci] ?? '').trim(), false, `${k}-m${ri}-${ci}`, depth + 1)}
                    </span>
                  )),
                )}
              </span>
              {rightD && (
                <span className="md-math-matrix-delim" aria-hidden="true">
                  {rightD}
                </span>
              )}
            </span>
          ),
        };
      }

      // Fractions & Binomials
      if (cmd === 'frac' || cmd === 'dfrac' || cmd === 'tfrac') {
        const num = readBracedGroup(cur);
        const den = readBracedGroup(cur);
        return {
          node: (
            <span key={k} className="md-math-frac">
              <span className="md-math-num">
                {parseMathToNodes(num, false, `${k}n`, depth + 1)}
              </span>
              <span className="md-math-den">
                {parseMathToNodes(den, false, `${k}d`, depth + 1)}
              </span>
            </span>
          ),
        };
      }

      if (cmd === 'binom') {
        const top = readBracedGroup(cur);
        const bot = readBracedGroup(cur);
        return {
          node: (
            <span key={k} className="md-math-matrix-wrap">
              <span className="md-math-matrix-delim">(</span>
              <span className="md-math-frac">
                <span>{parseMathToNodes(top, false, `${k}t`, depth + 1)}</span>
                <span>{parseMathToNodes(bot, false, `${k}b`, depth + 1)}</span>
              </span>
              <span className="md-math-matrix-delim">)</span>
            </span>
          ),
        };
      }

      // Square / n-th root
      if (cmd === 'sqrt') {
        const rootIdx = readOptionalBracketGroup(cur);
        const radicand = readBracedGroup(cur);
        return {
          node: (
            <span key={k} className="md-math-sqrt">
              {rootIdx && (
                <span className="md-math-sqrt-root">
                  {parseMathToNodes(rootIdx, false, `${k}r`, depth + 1)}
                </span>
              )}
              <span className="md-math-sqrt-sign" aria-hidden="true">
                √
              </span>
              <span className="md-math-sqrt-body">
                {parseMathToNodes(radicand, false, `${k}s`, depth + 1)}
              </span>
            </span>
          ),
        };
      }

      // Text / Roman / Bold / Blackboard Bold
      if (cmd === 'text' || cmd === 'textrm' || cmd === 'mathrm' || cmd === 'operatorname' || cmd === 'mathsf' || cmd === 'texttt') {
        const inner = readBracedGroup(cur);
        return { node: <span key={k} className="md-math-rm">{inner}</span> };
      }

      if (cmd === 'mathbf' || cmd === 'textbf' || cmd === 'boldsymbol' || cmd === 'bm') {
        const inner = readBracedGroup(cur);
        return {
          node: (
            <span key={k} className="md-math-bf">
              {parseMathToNodes(inner, false, `${k}bf`, depth + 1)}
            </span>
          ),
        };
      }

      if (cmd === 'mathbb') {
        const inner = readBracedGroup(cur);
        const mapped = inner
          .split('')
          .map((c) => BLACKBOARD_MAP[c] ?? c)
          .join('');
        return { node: <span key={k} className="md-math-rm">{mapped}</span> };
      }

      if (cmd === 'mathcal' || cmd === 'mathit') {
        const inner = readBracedGroup(cur);
        return { node: <span key={k} className="md-math-var">{inner}</span> };
      }

      if (cmd === 'overline') {
        const inner = readBracedGroup(cur);
        return {
          node: (
            <span key={k} className="md-math-overline">
              {parseMathToNodes(inner, false, `${k}ov`, depth + 1)}
            </span>
          ),
        };
      }

      if (cmd === 'underline') {
        const inner = readBracedGroup(cur);
        return {
          node: (
            <span key={k} style={{ textDecoration: 'underline' }}>
              {parseMathToNodes(inner, false, `${k}ul`, depth + 1)}
            </span>
          ),
        };
      }

      if (cmd in ACCENT_MARKS) {
        const inner = readBracedGroup(cur);
        return {
          node: (
            <span key={k} className="md-math-accent">
              <span className="md-math-accent-mark" aria-hidden="true">
                {ACCENT_MARKS[cmd]}
              </span>
              <span>{parseMathToNodes(inner, false, `${k}ac`, depth + 1)}</span>
            </span>
          ),
        };
      }

      // Sizing prefixes (\left, \right, \big, \Big, \displaystyle, \limits)
      if (
        cmd === 'left' ||
        cmd === 'right' ||
        cmd === 'big' ||
        cmd === 'Big' ||
        cmd === 'bigg' ||
        cmd === 'Bigg'
      ) {
        skipSpaces(cur);
        if (cur.pos < cur.src.length && cur.src[cur.pos] === '.') {
          cur.pos += 1;
          return { node: null };
        }
        return parseAtom();
      }
      if (cmd === 'displaystyle' || cmd === 'textstyle' || cmd === 'limits' || cmd === 'nolimits') {
        return { node: null };
      }

      // Large operators (\sum, \int, \prod, \lim, ...)
      if (cmd in LATEX_BIG_OPS) {
        const sym = LATEX_BIG_OPS[cmd];
        return {
          node: (
            <span key={k} className="md-math-bigop-sym">
              {sym}
            </span>
          ),
          isBigOp: true,
        };
      }

      // Standard upright function names (\sin, \log, \max, ...)
      if (LATEX_ROMAN_FUNCS.has(cmd)) {
        return {
          node: (
            <span key={k} className="md-math-fn">
              {cmd}
            </span>
          ),
        };
      }

      // Known symbols & Greek letters
      if (cmd in LATEX_SYMBOLS) {
        const sym = LATEX_SYMBOLS[cmd];
        if (!sym) return { node: null };
        if (REL_SYMBOLS.has(sym)) {
          return { node: <span key={k} className="md-math-rel">{sym}</span> };
        }
        if (BIN_SYMBOLS.has(sym)) {
          return { node: <span key={k} className="md-math-op-bin">{sym}</span> };
        }
        return { node: <span key={k} className="md-math-rm">{sym}</span> };
      }

      // Fallback unknown command: render cleanly as upright text
      return { node: <span key={k} className="md-math-rm">{cmd}</span> };
    }

    // Numbers
    if (/[0-9]/.test(ch)) {
      const start = cur.pos;
      while (cur.pos < cur.src.length && /[0-9.]/.test(cur.src[cur.pos])) {
        cur.pos += 1;
      }
      return { node: <span key={k} className="md-math-rm">{cur.src.slice(start, cur.pos)}</span> };
    }

    // Single Latin variable letter -> italic
    if (/[a-zA-Z]/.test(ch)) {
      cur.pos += 1;
      return { node: <span key={k} className="md-math-var">{ch}</span> };
    }

    // Minus / operators / relations / punctuation
    cur.pos += 1;
    if (ch === '-') {
      return { node: <span key={k} className="md-math-op-bin">−</span> };
    }
    if (BIN_SYMBOLS.has(ch)) {
      return { node: <span key={k} className="md-math-op-bin">{ch}</span> };
    }
    if (REL_SYMBOLS.has(ch)) {
      return { node: <span key={k} className="md-math-rel">{ch}</span> };
    }
    if (ch === "'") {
      return { node: <span key={k} className="md-math-rm">′</span> };
    }
    return { node: <span key={k} className="md-math-rm">{ch}</span> };
  };

  while (cur.pos < cur.src.length) {
    skipSpaces(cur);
    if (cur.pos >= cur.src.length) break;

    const ch = cur.src[cur.pos];
    if (ch === '^' || ch === '_') {
      // Orphan script without base
      const kind = ch;
      cur.pos += 1;
      const arg = readBracedGroup(cur);
      const k = `${keyPrefix}-os-${seq++}`;
      out.push(
        kind === '^' ? (
          <sup key={k} className="md-math-sup">
            {parseMathToNodes(arg, false, `${k}p`, depth + 1)}
          </sup>
        ) : (
          <sub key={k} className="md-math-sub">
            {parseMathToNodes(arg, false, `${k}b`, depth + 1)}
          </sub>
        ),
      );
      continue;
    }

    const atom = parseAtom();
    if (!atom || atom.node === null) continue;

    // Collect optional trailing superscript and/or subscript in either order
    let supSrc: string | null = null;
    let subSrc: string | null = null;
    for (let s = 0; s < 2; s += 1) {
      skipSpaces(cur);
      if (cur.pos < cur.src.length && cur.src[cur.pos] === '^' && supSrc === null) {
        cur.pos += 1;
        supSrc = readBracedGroup(cur);
      } else if (cur.pos < cur.src.length && cur.src[cur.pos] === '_' && subSrc === null) {
        cur.pos += 1;
        subSrc = readBracedGroup(cur);
      } else {
        break;
      }
    }

    const k = `${keyPrefix}-sc-${seq++}`;
    if (supSrc !== null || subSrc !== null) {
      if (atom.isBigOp && display) {
        out.push(
          <span key={k} className="md-math-bigop">
            {supSrc !== null && (
              <span className="md-math-bigop-lim">
                {parseMathToNodes(supSrc, false, `${k}u`, depth + 1)}
              </span>
            )}
            {atom.node}
            {subSrc !== null && (
              <span className="md-math-bigop-lim">
                {parseMathToNodes(subSrc, false, `${k}l`, depth + 1)}
              </span>
            )}
          </span>,
        );
      } else if (supSrc !== null && subSrc !== null) {
        out.push(
          <span key={k} className="md-math-script">
            {atom.node}
            <span className="md-math-supsub">
              <span>{parseMathToNodes(supSrc, false, `${k}u`, depth + 1)}</span>
              <span>{parseMathToNodes(subSrc, false, `${k}l`, depth + 1)}</span>
            </span>
          </span>,
        );
      } else if (supSrc !== null) {
        out.push(
          <span key={k} className="md-math-script">
            {atom.node}
            <sup className="md-math-sup">
              {parseMathToNodes(supSrc, false, `${k}u`, depth + 1)}
            </sup>
          </span>,
        );
      } else if (subSrc !== null) {
        out.push(
          <span key={k} className="md-math-script">
            {atom.node}
            <sub className="md-math-sub">
              {parseMathToNodes(subSrc, false, `${k}l`, depth + 1)}
            </sub>
          </span>,
        );
      }
    } else {
      out.push(atom.node);
    }
  }

  return out;
}

function InlineMathView({ expr, keyPrefix }: { expr: string; keyPrefix: string }) {
  const nodes = useMemo(
    () => parseMathToNodes(expr, false, keyPrefix),
    [expr, keyPrefix],
  );
  return (
    <span className="md-math-inline" title={expr}>
      {nodes}
    </span>
  );
}

function MathBlockView({ expr }: { expr: string }) {
  const [copied, setCopied] = useState(false);
  const nodes = useMemo(() => parseMathToNodes(expr, true, 'mb'), [expr]);

  const handleCopy = () => {
    navigator.clipboard?.writeText(expr).catch(() => {});
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1600);
  };

  return (
    <div className="md-math-block" role="figure" aria-label={`数学公式 ${expr}`}>
      <div className="md-math-block-expr">{nodes}</div>
      <button
        type="button"
        className="md-code-copy md-math-block-copy"
        onClick={handleCopy}
        title="复制 LaTeX 源码"
        aria-label="复制 LaTeX 源码"
      >
        {copied ? (
          <>
            <Check size={11} strokeWidth={1.7} />
            <span>已复制</span>
          </>
        ) : (
          <>
            <Copy size={11} strokeWidth={1.6} />
            <span>LaTeX</span>
          </>
        )}
      </button>
    </div>
  );
}

/* ============================================================================
   3. Zero-CDN Pure-SVG Mermaid Diagram Renderer
   ============================================================================ */

type FlowchartShape =
  | 'rect'
  | 'round'
  | 'stadium'
  | 'diamond'
  | 'circle'
  | 'cylinder'
  | 'subroutine'
  | 'hexagon'
  | 'state_dot';

interface FlowNode {
  id: string;
  label: string;
  shape: FlowchartShape;
  subgraph?: string;
}

interface FlowEdge {
  from: string;
  to: string;
  label?: string;
  style: 'solid' | 'dashed' | 'thick';
  directed: boolean;
}

interface FlowSubgraph {
  id: string;
  title: string;
}

interface ParsedFlowchart {
  kind: 'flowchart';
  diagramLabel: string;
  direction: 'TD' | 'BT' | 'LR' | 'RL';
  nodes: FlowNode[];
  edges: FlowEdge[];
  subgraphs: FlowSubgraph[];
}

interface SeqMessage {
  kind: 'message' | 'note';
  from: string;
  to: string;
  label: string;
  dashed?: boolean;
}

interface ParsedSequence {
  kind: 'sequence';
  diagramLabel: string;
  actors: Array<{ id: string; label: string }>;
  messages: SeqMessage[];
}

interface ParsedPie {
  kind: 'pie';
  diagramLabel: string;
  title: string;
  slices: Array<{ label: string; value: number }>;
}

interface ParsedStructuredFallback {
  kind: 'structured';
  diagramLabel: string;
  entities: Array<{ name: string; lines: string[] }>;
  relations: string[];
}

type ParsedMermaidDiagram =
  | ParsedFlowchart
  | ParsedSequence
  | ParsedPie
  | ParsedStructuredFallback;

function stripQuotes(s: string): string {
  const t = s.trim();
  if ((t.startsWith('"') && t.endsWith('"')) || (t.startsWith("'") && t.endsWith("'"))) {
    return t.slice(1, -1);
  }
  return t;
}

function estimateTextPx(text: string): number {
  let px = 0;
  for (const ch of text) {
    px += /[\u2E80-\u9FFF\uF900-\uFAFF\uFF00-\uFFEF]/.test(ch) ? 12.6 : 7.2;
  }
  return px;
}

function wrapDiagramLabel(text: string, maxChars = 18): string[] {
  const clean = text.replace(/<br\s*\/?>/gi, '\n').trim();
  if (!clean) return [''];
  const rawLines = clean.split('\n');
  const out: string[] = [];
  for (const raw of rawLines) {
    const t = raw.trim();
    if (estimateTextPx(t) <= maxChars * 7.8) {
      out.push(t);
      continue;
    }
    let line = '';
    for (const ch of t) {
      if (estimateTextPx(line + ch) > maxChars * 8.2 && line.length > 0) {
        out.push(line.trim());
        line = ch;
      } else {
        line += ch;
      }
    }
    if (line.trim()) out.push(line.trim());
  }
  return out.slice(0, 3);
}

function parseFlowNodeToken(rawToken: string): FlowNode | null {
  const token = rawToken.trim().replace(/;$/, '').trim();
  if (!token) return null;

  // Strip trailing `:::className`
  const cleaned = token.replace(/:::[A-Za-z0-9_-]+$/, '').trim();
  if (!cleaned) return null;

  const patterns: Array<{ re: RegExp; shape: FlowchartShape }> = [
    { re: /^([A-Za-z0-9_.-]+)\(\[([\s\S]+)\]\)$/, shape: 'stadium' },
    { re: /^([A-Za-z0-9_.-]+)\[\(([\s\S]+)\)\]$/, shape: 'cylinder' },
    { re: /^([A-Za-z0-9_.-]+)\(\(([\s\S]+)\)\)$/, shape: 'circle' },
    { re: /^([A-Za-z0-9_.-]+)\{\{([\s\S]+)\}\}$/, shape: 'hexagon' },
    { re: /^([A-Za-z0-9_.-]+)\[\[([\s\S]+)\]\]$/, shape: 'subroutine' },
    { re: /^([A-Za-z0-9_.-]+)\{([\s\S]+)\}$/, shape: 'diamond' },
    { re: /^([A-Za-z0-9_.-]+)\(([\s\S]+)\)$/, shape: 'round' },
    { re: /^([A-Za-z0-9_.-]+)\[([\s\S]+)\]$/, shape: 'rect' },
  ];

  for (const p of patterns) {
    const m = p.re.exec(cleaned);
    if (m) {
      return {
        id: m[1],
        label: stripQuotes(m[2]),
        shape: p.shape,
      };
    }
  }

  const idMatch = /^([A-Za-z0-9_.-]+)$/.exec(cleaned);
  if (idMatch) {
    return { id: idMatch[1], label: idMatch[1], shape: 'rect' };
  }
  return null;
}

function upsertFlowNode(
  map: Map<string, FlowNode>,
  candidate: FlowNode,
  currentSubgraph?: string,
): void {
  const existing = map.get(candidate.id);
  if (!existing) {
    map.set(candidate.id, {
      ...candidate,
      subgraph: candidate.subgraph ?? currentSubgraph,
    });
    return;
  }
  const hasRicherLabel =
    candidate.label !== candidate.id && existing.label === existing.id;
  const hasRicherShape = candidate.shape !== 'rect' && existing.shape === 'rect';
  map.set(candidate.id, {
    ...existing,
    label: hasRicherLabel ? candidate.label : existing.label,
    shape: hasRicherShape ? candidate.shape : existing.shape,
    subgraph: existing.subgraph ?? currentSubgraph,
  });
}

function parseFlowchartDiagram(
  lines: string[],
  header: string,
  diagramLabel: string,
): ParsedFlowchart {
  const dirMatch = /\b(TD|TB|BT|LR|RL)\b/i.exec(header);
  const rawDir = (dirMatch?.[1] ?? 'TD').toUpperCase();
  const direction: 'TD' | 'BT' | 'LR' | 'RL' =
    rawDir === 'TB' ? 'TD' : (rawDir as 'TD' | 'BT' | 'LR' | 'RL');

  const nodeMap = new Map<string, FlowNode>();
  const edges: FlowEdge[] = [];
  const subgraphs: FlowSubgraph[] = [];
  const subgraphStack: string[] = [];

  // Match Mermaid edges including optional inline or pipe labels
  const edgeOpRe =
    /(<-->|<==>|-\.-\s*([^.\n]+?)\s*\.->|-\.->|==\s*([^=\n]+?)\s*==>|==>|---\s*\|([^|\n]+)\||--+\s*\|([^|\n]+)\||--\s+([^-<\n>]+?)\s+-->|-->|---|---)/;

  const isIgnoredDirective = (l: string) =>
    /^(%%|style\s|classDef\s|class\s|linkStyle\s|click\s|direction\s)/i.test(l);

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (!trimmed || isIgnoredDirective(trimmed)) continue;

    if (/^subgraph\b/i.test(trimmed)) {
      const rest = trimmed.replace(/^subgraph\b/i, '').trim();
      const bracketTitle = /^([A-Za-z0-9_.-]+)\s*\[(.+)\]$/.exec(rest);
      const id = bracketTitle ? bracketTitle[1] : `sg_${subgraphs.length + 1}`;
      const title = stripQuotes(bracketTitle ? bracketTitle[2] : rest || `分组 ${subgraphs.length + 1}`);
      subgraphs.push({ id, title });
      subgraphStack.push(id);
      continue;
    }

    if (/^end$/i.test(trimmed)) {
      subgraphStack.pop();
      continue;
    }

    const activeSg = subgraphStack[subgraphStack.length - 1];

    // Iteratively split chained edges on the same line: A --> B -->|ok| C
    let remaining = trimmed;
    let matchedEdge = false;
    let leftTokens: string[] = [];

    while (remaining.length > 0) {
      // Find earliest edge operator
      const opRe =
        /(-\.\s*([^.\n]+?)\s*\.->|-\.->|==\s*([^=\n]+?)\s*==>|==>|-->\|([^|\n]+)\||--\|([^|\n]+)\||--\s+([^-\n>]+?)\s+-->|<-->|-->|---)/;
      const m = opRe.exec(remaining);
      if (!m || m.index === undefined) break;

      const leftChunk = remaining.slice(0, m.index).trim();
      const opFull = m[0];
      const label = stripQuotes(m[2] ?? m[3] ?? m[4] ?? m[5] ?? m[6] ?? '');
      const style: FlowEdge['style'] = opFull.startsWith('-.')
        ? 'dashed'
        : opFull.startsWith('==')
        ? 'thick'
        : 'solid';
      const directed = opFull !== '---';

      const afterOp = remaining.slice(m.index + opFull.length).trim();
      const nextOp = opRe.exec(afterOp);
      const rightChunk = nextOp ? afterOp.slice(0, nextOp.index).trim() : afterOp;

      const sources = leftChunk
        ? leftChunk.split('&').map((s) => s.trim()).filter(Boolean)
        : leftTokens;
      const targets = rightChunk
        .split('&')
        .map((s) => s.trim())
        .filter(Boolean);

      const parsedSrcIds: string[] = [];
      for (const sTok of sources) {
        const pn = parseFlowNodeToken(sTok);
        if (pn) {
          upsertFlowNode(nodeMap, pn, activeSg);
          parsedSrcIds.push(pn.id);
        }
      }

      const parsedTgtIds: string[] = [];
      for (const tTok of targets) {
        const pn = parseFlowNodeToken(tTok);
        if (pn) {
          upsertFlowNode(nodeMap, pn, activeSg);
          parsedTgtIds.push(pn.id);
        }
      }

      for (const sId of parsedSrcIds) {
        for (const tId of parsedTgtIds) {
          edges.push({
            from: sId,
            to: tId,
            label: label || undefined,
            style,
            directed,
          });
        }
      }

      matchedEdge = true;
      leftTokens = parsedTgtIds;
      remaining = nextOp ? afterOp.slice(nextOp.index) : '';
    }

    if (!matchedEdge && !edgeOpRe.test(trimmed)) {
      const solo = parseFlowNodeToken(trimmed);
      if (solo) {
        upsertFlowNode(nodeMap, solo, activeSg);
      }
    }
  }

  return {
    kind: 'flowchart',
    diagramLabel,
    direction,
    nodes: Array.from(nodeMap.values()),
    edges,
    subgraphs,
  };
}

function parseStateDiagram(lines: string[]): ParsedFlowchart {
  const nodeMap = new Map<string, FlowNode>();
  const edges: FlowEdge[] = [];
  let starCounter = 0;

  const resolveStateId = (raw: string, isSource: boolean): string => {
    const t = raw.trim();
    if (t === '[*]') {
      const id = isSource ? '__start__' : `__end_${++starCounter}__`;
      if (!nodeMap.has(id)) {
        nodeMap.set(id, {
          id,
          label: isSource ? '开始' : '结束',
          shape: 'state_dot',
        });
      }
      return id;
    }
    if (!nodeMap.has(t)) {
      nodeMap.set(t, { id: t, label: t, shape: 'round' });
    }
    return t;
  };

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith('%%') || trimmed.startsWith('direction ')) continue;

    const alias = /^state\s+"([^"]+)"\s+as\s+([A-Za-z0-9_.-]+)$/i.exec(trimmed);
    if (alias) {
      nodeMap.set(alias[2], { id: alias[2], label: alias[1], shape: 'round' });
      continue;
    }

    const trans = /^(\[\*\]|[A-Za-z0-9_.-]+)\s*-->\s*(\[\*\]|[A-Za-z0-9_.-]+)(?:\s*:\s*(.+))?$/.exec(
      trimmed,
    );
    if (trans) {
      const from = resolveStateId(trans[1], true);
      const to = resolveStateId(trans[2], false);
      edges.push({
        from,
        to,
        label: trans[3]?.trim() || undefined,
        style: 'solid',
        directed: true,
      });
    }
  }

  return {
    kind: 'flowchart',
    diagramLabel: 'stateDiagram',
    direction: 'TD',
    nodes: Array.from(nodeMap.values()),
    edges,
    subgraphs: [],
  };
}

function parseSequenceDiagram(lines: string[]): ParsedSequence {
  const actorMap = new Map<string, string>();
  const messages: SeqMessage[] = [];

  const ensureActor = (id: string, label?: string) => {
    const clean = id.trim();
    if (!clean) return;
    if (!actorMap.has(clean)) {
      actorMap.set(clean, label?.trim() || clean);
    } else if (label?.trim()) {
      actorMap.set(clean, label.trim());
    }
  };

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith('%%') || /^(autonumber|loop|alt|else|opt|par|and|end|rect|activate|deactivate)\b/i.test(trimmed)) {
      continue;
    }

    const decl = /^(?:participant|actor)\s+([A-Za-z0-9_.-]+)(?:\s+as\s+(.+))?$/i.exec(trimmed);
    if (decl) {
      ensureActor(decl[1], decl[2] ? stripQuotes(decl[2]) : decl[1]);
      continue;
    }

    const note = /^Note\s+(?:over|left of|right of)\s+([^:]+):\s*(.+)$/i.exec(trimmed);
    if (note) {
      const targets = note[1].split(',').map((s) => s.trim()).filter(Boolean);
      const from = targets[0] ?? '';
      const to = targets[targets.length - 1] ?? from;
      if (from) ensureActor(from);
      if (to) ensureActor(to);
      messages.push({
        kind: 'note',
        from,
        to,
        label: note[2].trim(),
      });
      continue;
    }

    const msg = /^([A-Za-z0-9_.-]+)\s*(-->>|->>|-->|->|--x|-x|-\))\s*[+-]?([A-Za-z0-9_.-]+)\s*:\s*(.*)$/.exec(
      trimmed,
    );
    if (msg) {
      const [, from, op, to, label] = msg;
      ensureActor(from);
      ensureActor(to);
      messages.push({
        kind: 'message',
        from,
        to,
        label: label.trim(),
        dashed: op.startsWith('--'),
      });
    }
  }

  return {
    kind: 'sequence',
    diagramLabel: 'sequenceDiagram',
    actors: Array.from(actorMap.entries()).map(([id, label]) => ({ id, label })),
    messages,
  };
}

function parsePieDiagram(lines: string[], header: string): ParsedPie {
  let title = header.replace(/^pie\b(\s+showData)?/i, '').replace(/^title\s+/i, '').trim();
  const slices: Array<{ label: string; value: number }> = [];

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith('%%')) continue;
    if (/^title\s+/i.test(trimmed)) {
      title = trimmed.replace(/^title\s+/i, '').trim();
      continue;
    }
    const m = /^"([^"]+)"\s*:\s*([0-9.]+)$/.exec(trimmed);
    if (m) {
      const val = Number.parseFloat(m[2]);
      if (Number.isFinite(val) && val > 0) {
        slices.push({ label: m[1], value: val });
      }
    }
  }

  return {
    kind: 'pie',
    diagramLabel: 'pie',
    title,
    slices,
  };
}

function parseStructuredFallback(
  lines: string[],
  diagramLabel: string,
): ParsedStructuredFallback {
  const entities: Array<{ name: string; lines: string[] }> = [];
  const relations: string[] = [];
  let activeEntity: { name: string; lines: string[] } | null = null;

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith('%%')) continue;

    if (activeEntity) {
      if (trimmed === '}') {
        entities.push(activeEntity);
        activeEntity = null;
      } else {
        activeEntity.lines.push(trimmed);
      }
      continue;
    }

    const blockStart = /^(?:class\s+)?([A-Za-z0-9_.-]+)\s*\{$/.exec(trimmed);
    if (blockStart) {
      activeEntity = { name: blockStart[1], lines: [] };
      continue;
    }

    if (/[<>|o*]{1,2}--|--[<>|o*]{1,2}|-->|\.\.>|<\|--/.test(trimmed)) {
      relations.push(trimmed);
    }
  }
  if (activeEntity) entities.push(activeEntity);

  return {
    kind: 'structured',
    diagramLabel,
    entities,
    relations,
  };
}

function parseMermaidSource(source: string): ParsedMermaidDiagram {
  const allLines = source
    .replace(/\r\n/g, '\n')
    .split('\n')
    .filter((l) => l.trim().length > 0);
  const firstIdx = allLines.findIndex((l) => !l.trim().startsWith('%%'));
  if (firstIdx < 0) {
    return {
      kind: 'structured',
      diagramLabel: 'mermaid',
      entities: [],
      relations: [],
    };
  }

  const header = allLines[firstIdx].trim();
  const body = allLines.slice(firstIdx + 1);

  if (/^(flowchart|graph)\b/i.test(header)) {
    return parseFlowchartDiagram(body, header, header.split(/\s+/)[0] ?? 'flowchart');
  }
  if (/^sequenceDiagram\b/i.test(header)) {
    return parseSequenceDiagram(body);
  }
  if (/^stateDiagram(?:-v2)?\b/i.test(header)) {
    return parseStateDiagram(body);
  }
  if (/^pie\b/i.test(header)) {
    return parsePieDiagram(body, header);
  }
  return parseStructuredFallback(body, header.split(/\s+/)[0] ?? 'mermaid');
}

function FlowchartSvg({
  diagram,
  markerId,
}: {
  diagram: ParsedFlowchart;
  markerId: string;
}) {
  const isHorizontal = diagram.direction === 'LR' || diagram.direction === 'RL';
  const isReverse = diagram.direction === 'RL' || diagram.direction === 'BT';

  const layout = useMemo(() => {
    const nodes = diagram.nodes;
    const edges = diagram.edges;
    const adj = new Map<string, string[]>();
    const inDeg = new Map<string, number>();

    for (const n of nodes) {
      adj.set(n.id, []);
      inDeg.set(n.id, 0);
    }
    for (const e of edges) {
      if (e.from === e.to) continue;
      adj.get(e.from)?.push(e.to);
      inDeg.set(e.to, (inDeg.get(e.to) ?? 0) + 1);
    }

    // Cycle-safe layered rank assignment (Kahn topological walk + fallback)
    const rank = new Map<string, number>();
    const queue: string[] = [];
    for (const n of nodes) {
      if ((inDeg.get(n.id) ?? 0) === 0) {
        rank.set(n.id, 0);
        queue.push(n.id);
      }
    }
    if (queue.length === 0 && nodes.length > 0) {
      rank.set(nodes[0].id, 0);
      queue.push(nodes[0].id);
    }

    let safety = 0;
    const maxSteps = Math.max(100, nodes.length * (edges.length + 2));
    while (queue.length > 0 && safety < maxSteps) {
      safety += 1;
      const u = queue.shift()!;
      const uRank = rank.get(u) ?? 0;
      for (const v of adj.get(u) ?? []) {
        const nextRank = uRank + 1;
        if (!rank.has(v) || (nextRank > (rank.get(v) ?? 0) && nextRank <= nodes.length)) {
          rank.set(v, nextRank);
          queue.push(v);
        }
      }
    }
    for (const n of nodes) {
      if (!rank.has(n.id)) rank.set(n.id, 0);
    }

    const maxRank = Math.max(0, ...Array.from(rank.values()));
    const layers = new Map<number, FlowNode[]>();
    for (const n of nodes) {
      const r = isReverse ? maxRank - (rank.get(n.id) ?? 0) : (rank.get(n.id) ?? 0);
      const bucket = layers.get(r);
      if (bucket) bucket.push(n);
      else layers.set(r, [n]);
    }

    // Compute per-node box dimensions
    const dims = new Map<string, { w: number; h: number; lines: string[] }>();
    for (const n of nodes) {
      if (n.shape === 'state_dot') {
        dims.set(n.id, { w: 22, h: 22, lines: [] });
        continue;
      }
      const wrapped = wrapDiagramLabel(n.label, 20);
      const maxLinePx = Math.max(40, ...wrapped.map(estimateTextPx));
      const padX = n.shape === 'diamond' ? 38 : n.shape === 'circle' ? 28 : 26;
      const w = Math.min(220, Math.max(82, Math.ceil(maxLinePx + padX)));
      const h =
        n.shape === 'diamond'
          ? Math.max(52, wrapped.length * 17 + 26)
          : n.shape === 'circle'
          ? Math.max(54, Math.min(92, w))
          : Math.max(38, wrapped.length * 17 + 18);
      dims.set(n.id, { w: n.shape === 'circle' ? h : w, h, lines: wrapped });
    }

    const pad = 26;
    const layerGap = isHorizontal ? 62 : 52;
    const siblingGap = isHorizontal ? 24 : 28;

    const sortedRanks = Array.from(layers.keys()).sort((a, b) => a - b);
    const layerPrimarySize = new Map<number, number>();
    const layerCrossSize = new Map<number, number>();

    for (const r of sortedRanks) {
      const list = layers.get(r) ?? [];
      let maxPrimary = 0;
      let totalCross = 0;
      list.forEach((n, idx) => {
        const d = dims.get(n.id)!;
        maxPrimary = Math.max(maxPrimary, isHorizontal ? d.w : d.h);
        totalCross += (isHorizontal ? d.h : d.w) + (idx > 0 ? siblingGap : 0);
      });
      layerPrimarySize.set(r, maxPrimary);
      layerCrossSize.set(r, totalCross);
    }

    const maxCross = Math.max(120, ...Array.from(layerCrossSize.values()));
    const pos = new Map<
      string,
      { x: number; y: number; cx: number; cy: number; w: number; h: number; lines: string[]; node: FlowNode }
    >();

    let primaryOffset = pad;
    for (const r of sortedRanks) {
      const list = layers.get(r) ?? [];
      const pSize = layerPrimarySize.get(r) ?? 40;
      const cSize = layerCrossSize.get(r) ?? 100;
      let crossOffset = pad + (maxCross - cSize) / 2;

      for (const n of list) {
        const d = dims.get(n.id)!;
        const x = isHorizontal ? primaryOffset + (pSize - d.w) / 2 : crossOffset;
        const y = isHorizontal ? crossOffset : primaryOffset + (pSize - d.h) / 2;
        pos.set(n.id, {
          x,
          y,
          cx: x + d.w / 2,
          cy: y + d.h / 2,
          w: d.w,
          h: d.h,
          lines: d.lines,
          node: n,
        });
        crossOffset += (isHorizontal ? d.h : d.w) + siblingGap;
      }
      primaryOffset += pSize + layerGap;
    }

    const totalPrimary = Math.max(120, primaryOffset - layerGap + pad);
    const width = Math.ceil(isHorizontal ? totalPrimary : maxCross + pad * 2);
    const height = Math.ceil(isHorizontal ? maxCross + pad * 2 : totalPrimary);

    // Compute subgraph bounding boxes
    const sgBoxes = diagram.subgraphs
      .map((sg) => {
        const members = Array.from(pos.values()).filter((p) => p.node.subgraph === sg.id);
        if (members.length === 0) return null;
        const minX = Math.min(...members.map((m) => m.x)) - 14;
        const minY = Math.min(...members.map((m) => m.y)) - 26;
        const maxX = Math.max(...members.map((m) => m.x + m.w)) + 14;
        const maxY = Math.max(...members.map((m) => m.y + m.h)) + 14;
        return {
          ...sg,
          x: Math.max(6, minX),
          y: Math.max(6, minY),
          w: maxX - Math.max(6, minX),
          h: maxY - Math.max(6, minY),
        };
      })
      .filter((b): b is NonNullable<typeof b> => Boolean(b));

    return { pos, sgBoxes, width, height };
  }, [diagram, isHorizontal, isReverse]);

  return (
    <svg
      className="md-mermaid-svg"
      viewBox={`0 0 ${layout.width} ${layout.height}`}
      width={layout.width}
      height={layout.height}
      role="img"
      aria-label={`Mermaid ${diagram.diagramLabel} 流程图`}
    >
      <defs>
        <marker
          id={markerId}
          viewBox="0 0 10 10"
          refX="8.5"
          refY="5"
          markerWidth="6.5"
          markerHeight="6.5"
          orient="auto-start-reverse"
        >
          <path d="M 1 1.5 L 8.5 5 L 1 8.5 z" fill="var(--ink-muted)" />
        </marker>
      </defs>

      {/* Subgraph Containers */}
      {layout.sgBoxes.map((sg) => (
        <g key={sg.id}>
          <rect
            x={sg.x}
            y={sg.y}
            width={sg.w}
            height={sg.h}
            rx={10}
            fill="var(--surface-recessed)"
            fillOpacity={0.55}
            stroke="var(--line-mid)"
            strokeWidth={1}
            strokeDasharray="4 3"
          />
          <text
            x={sg.x + 10}
            y={sg.y + 16}
            fill="var(--ink-muted)"
            fontSize={11}
            fontWeight={500}
          >
            {sg.title}
          </text>
        </g>
      ))}

      {/* Edges */}
      {diagram.edges.map((edge, idx) => {
        const s = layout.pos.get(edge.from);
        const t = layout.pos.get(edge.to);
        if (!s || !t) return null;

        let pathD: string;
        let lx: number;
        let ly: number;

        if (edge.from === edge.to) {
          const sx = s.x + s.w;
          const sy = s.cy - 6;
          const ex = s.x + s.w;
          const ey = s.cy + 6;
          pathD = `M ${sx} ${sy} C ${sx + 34} ${sy - 18}, ${ex + 34} ${ey + 18}, ${ex} ${ey}`;
          lx = sx + 34;
          ly = s.cy;
        } else if (isHorizontal) {
          const forward = t.cx >= s.cx;
          const sx = forward ? s.x + s.w : s.x;
          const sy = s.cy;
          const ex = forward ? t.x : t.x + t.w;
          const ey = t.cy;
          const dx = Math.max(24, Math.abs(ex - sx) * 0.45);
          pathD = `M ${sx} ${sy} C ${forward ? sx + dx : sx - dx} ${sy}, ${
            forward ? ex - dx : ex + dx
          } ${ey}, ${ex} ${ey}`;
          lx = (sx + ex) / 2;
          ly = (sy + ey) / 2;
        } else {
          const forward = t.cy >= s.cy;
          const sx = s.cx;
          const sy = forward ? s.y + s.h : s.y;
          const ex = t.cx;
          const ey = forward ? t.y : t.y + t.h;
          const dy = Math.max(22, Math.abs(ey - sy) * 0.45);
          pathD = `M ${sx} ${sy} C ${sx} ${forward ? sy + dy : sy - dy}, ${ex} ${
            forward ? ey - dy : ey + dy
          }, ${ex} ${ey}`;
          lx = (sx + ex) / 2;
          ly = (sy + ey) / 2;
        }

        const labelW = edge.label ? Math.max(28, estimateTextPx(edge.label) + 12) : 0;

        return (
          <g key={`e-${idx}`}>
            <path
              d={pathD}
              fill="none"
              stroke="var(--ink-muted)"
              strokeOpacity={0.78}
              strokeWidth={edge.style === 'thick' ? 2 : 1.35}
              strokeDasharray={edge.style === 'dashed' ? '4.5 3.5' : undefined}
              markerEnd={edge.directed ? `url(#${markerId})` : undefined}
            />
            {edge.label && (
              <g>
                <rect
                  x={lx - labelW / 2}
                  y={ly - 9.5}
                  width={labelW}
                  height={19}
                  rx={5}
                  fill="var(--surface-panel)"
                  stroke="var(--line-soft)"
                  strokeWidth={1}
                />
                <text
                  x={lx}
                  y={ly + 3.5}
                  textAnchor="middle"
                  fill="var(--ink-secondary)"
                  fontSize={10.5}
                >
                  {edge.label}
                </text>
              </g>
            )}
          </g>
        );
      })}

      {/* Nodes */}
      {Array.from(layout.pos.values()).map((box) => {
        const { node, x, y, w, h, cx, cy, lines } = box;
        if (node.shape === 'state_dot') {
          const isStart = node.id === '__start__';
          return (
            <g key={node.id}>
              <circle
                cx={cx}
                cy={cy}
                r={isStart ? 7 : 9}
                fill={isStart ? 'var(--ink-primary)' : 'none'}
                stroke="var(--ink-primary)"
                strokeWidth={1.6}
              />
              {!isStart && <circle cx={cx} cy={cy} r={5} fill="var(--ink-primary)" />}
            </g>
          );
        }

        const shapeEl = (() => {
          switch (node.shape) {
            case 'diamond':
              return (
                <polygon
                  points={`${cx},${y} ${x + w},${cy} ${cx},${y + h} ${x},${cy}`}
                  fill="var(--surface-recessed)"
                  stroke="var(--line-strong)"
                  strokeWidth={1.15}
                />
              );
            case 'circle':
              return (
                <circle
                  cx={cx}
                  cy={cy}
                  r={w / 2}
                  fill="var(--surface-elevated)"
                  stroke="var(--line-mid)"
                  strokeWidth={1.15}
                />
              );
            case 'stadium':
              return (
                <rect
                  x={x}
                  y={y}
                  width={w}
                  height={h}
                  rx={h / 2}
                  fill="var(--surface-elevated)"
                  stroke="var(--accent-border)"
                  strokeWidth={1.25}
                />
              );
            case 'hexagon': {
              const inset = 12;
              return (
                <polygon
                  points={`${x + inset},${y} ${x + w - inset},${y} ${x + w},${cy} ${x + w - inset},${y + h} ${x + inset},${y + h} ${x},${cy}`}
                  fill="var(--surface-recessed)"
                  stroke="var(--line-mid)"
                  strokeWidth={1.15}
                />
              );
            }
            case 'cylinder':
              return (
                <g>
                  <path
                    d={`M ${x} ${y + 7} L ${x} ${y + h - 7} A ${w / 2} 7 0 0 0 ${x + w} ${
                      y + h - 7
                    } L ${x + w} ${y + 7}`}
                    fill="var(--surface-recessed)"
                    stroke="var(--line-mid)"
                    strokeWidth={1.15}
                  />
                  <ellipse
                    cx={cx}
                    cy={y + 7}
                    rx={w / 2}
                    ry={7}
                    fill="var(--surface-panel)"
                    stroke="var(--line-mid)"
                    strokeWidth={1.15}
                  />
                </g>
              );
            case 'round':
              return (
                <rect
                  x={x}
                  y={y}
                  width={w}
                  height={h}
                  rx={10}
                  fill="var(--surface-elevated)"
                  stroke="var(--line-mid)"
                  strokeWidth={1.15}
                />
              );
            case 'subroutine':
              return (
                <g>
                  <rect
                    x={x}
                    y={y}
                    width={w}
                    height={h}
                    rx={6}
                    fill="var(--surface-elevated)"
                    stroke="var(--line-mid)"
                    strokeWidth={1.15}
                  />
                  <line
                    x1={x + 7}
                    y1={y}
                    x2={x + 7}
                    y2={y + h}
                    stroke="var(--line-soft)"
                    strokeWidth={1}
                  />
                  <line
                    x1={x + w - 7}
                    y1={y}
                    x2={x + w - 7}
                    y2={y + h}
                    stroke="var(--line-soft)"
                    strokeWidth={1}
                  />
                </g>
              );
            case 'rect':
            default:
              return (
                <rect
                  x={x}
                  y={y}
                  width={w}
                  height={h}
                  rx={7}
                  fill="var(--surface-elevated)"
                  stroke="var(--line-mid)"
                  strokeWidth={1.15}
                />
              );
          }
        })();

        const startY = cy - ((lines.length - 1) * 16) / 2 + 4;
        return (
          <g key={node.id}>
            {shapeEl}
            {lines.map((line, li) => (
              <text
                key={li}
                x={cx}
                y={startY + li * 16}
                textAnchor="middle"
                fill="var(--ink-primary)"
                fontSize={12}
                fontWeight={500}
              >
                {line}
              </text>
            ))}
          </g>
        );
      })}
    </svg>
  );
}

function SequenceSvg({
  diagram,
  markerId,
}: {
  diagram: ParsedSequence;
  markerId: string;
}) {
  const colW = 148;
  const padX = 28;
  const headerH = 34;
  const rowH = 40;
  const topY = 18;

  const actors = diagram.actors;
  const actorX = new Map<string, number>();
  actors.forEach((a, idx) => {
    actorX.set(a.id, padX + colW / 2 + idx * colW);
  });

  const width = Math.max(260, padX * 2 + actors.length * colW);
  const bodyTop = topY + headerH + 22;
  const bodyBottom = bodyTop + Math.max(1, diagram.messages.length) * rowH + 10;
  const height = bodyBottom + 20;

  return (
    <svg
      className="md-mermaid-svg"
      viewBox={`0 0 ${width} ${height}`}
      width={width}
      height={height}
      role="img"
      aria-label="Mermaid 时序图"
    >
      <defs>
        <marker
          id={markerId}
          viewBox="0 0 10 10"
          refX="8.5"
          refY="5"
          markerWidth="6.5"
          markerHeight="6.5"
          orient="auto-start-reverse"
        >
          <path d="M 1 1.5 L 8.5 5 L 1 8.5 z" fill="var(--ink-secondary)" />
        </marker>
      </defs>

      {/* Actor Header Boxes & Lifelines */}
      {actors.map((actor) => {
        const cx = actorX.get(actor.id) ?? padX;
        const boxW = Math.min(132, Math.max(76, estimateTextPx(actor.label) + 24));
        return (
          <g key={actor.id}>
            <line
              x1={cx}
              y1={topY + headerH}
              x2={cx}
              y2={bodyBottom}
              stroke="var(--line-mid)"
              strokeWidth={1.1}
              strokeDasharray="4 4"
            />
            <rect
              x={cx - boxW / 2}
              y={topY}
              width={boxW}
              height={headerH}
              rx={7}
              fill="var(--surface-elevated)"
              stroke="var(--line-mid)"
              strokeWidth={1.15}
            />
            <text
              x={cx}
              y={topY + 21}
              textAnchor="middle"
              fill="var(--ink-primary)"
              fontSize={12}
              fontWeight={550}
            >
              {actor.label}
            </text>
          </g>
        );
      })}

      {/* Messages & Notes */}
      {diagram.messages.map((msg, idx) => {
        const y = bodyTop + idx * rowH + 14;
        const x1 = actorX.get(msg.from) ?? padX;
        const x2 = actorX.get(msg.to) ?? x1;

        if (msg.kind === 'note') {
          const cx = (x1 + x2) / 2;
          const noteW = Math.min(220, Math.max(90, estimateTextPx(msg.label) + 20));
          return (
            <g key={`m-${idx}`}>
              <rect
                x={cx - noteW / 2}
                y={y - 13}
                width={noteW}
                height={24}
                rx={6}
                fill="var(--surface-recessed)"
                stroke="var(--line-mid)"
                strokeWidth={1}
              />
              <text
                x={cx}
                y={y + 3}
                textAnchor="middle"
                fill="var(--ink-secondary)"
                fontSize={11}
              >
                {msg.label}
              </text>
            </g>
          );
        }

        if (msg.from === msg.to) {
          return (
            <g key={`m-${idx}`}>
              <path
                d={`M ${x1} ${y - 6} C ${x1 + 38} ${y - 6}, ${x1 + 38} ${y + 14}, ${x1 + 4} ${y + 14}`}
                fill="none"
                stroke="var(--ink-secondary)"
                strokeWidth={1.25}
                strokeDasharray={msg.dashed ? '4 3' : undefined}
                markerEnd={`url(#${markerId})`}
              />
              <text x={x1 + 42} y={y + 7} fill="var(--ink-primary)" fontSize={11}>
                {msg.label}
              </text>
            </g>
          );
        }

        const dir = x2 > x1 ? 1 : -1;
        return (
          <g key={`m-${idx}`}>
            <line
              x1={x1}
              y1={y + 6}
              x2={x2 - dir * 5}
              y2={y + 6}
              stroke="var(--ink-secondary)"
              strokeWidth={1.25}
              strokeDasharray={msg.dashed ? '4.5 3' : undefined}
              markerEnd={`url(#${markerId})`}
            />
            <text
              x={(x1 + x2) / 2}
              y={y - 1}
              textAnchor="middle"
              fill="var(--ink-primary)"
              fontSize={11}
            >
              {msg.label}
            </text>
          </g>
        );
      })}
    </svg>
  );
}

const PIE_PALETTE = [
  'var(--accent-signal)',
  'var(--ok)',
  'var(--warn)',
  'var(--ink-secondary)',
  'var(--danger)',
  'var(--ink-muted)',
];

function PieSvg({ diagram }: { diagram: ParsedPie }) {
  const total = diagram.slices.reduce((sum, s) => sum + s.value, 0);
  const r = 64;
  const cx = 86;
  const cy = 86;
  let angle = -Math.PI / 2;

  const arcs = diagram.slices.map((slice, idx) => {
    const frac = total > 0 ? slice.value / total : 0;
    const sweep = frac * Math.PI * 2;
    const startAngle = angle;
    const endAngle = angle + sweep;
    angle = endAngle;

    const x1 = cx + r * Math.cos(startAngle);
    const y1 = cy + r * Math.sin(startAngle);
    const x2 = cx + r * Math.cos(endAngle);
    const y2 = cy + r * Math.sin(endAngle);
    const largeArc = sweep > Math.PI ? 1 : 0;

    return {
      ...slice,
      pct: (frac * 100).toFixed(1),
      color: PIE_PALETTE[idx % PIE_PALETTE.length],
      d:
        frac >= 0.999
          ? `M ${cx} ${cy - r} A ${r} ${r} 0 1 1 ${cx - 0.01} ${cy - r} Z`
          : `M ${cx} ${cy} L ${x1} ${y1} A ${r} ${r} 0 ${largeArc} 1 ${x2} ${y2} Z`,
    };
  });

  const height = Math.max(176, 36 + arcs.length * 24);
  const width = 380;

  return (
    <svg
      className="md-mermaid-svg"
      viewBox={`0 0 ${width} ${height}`}
      width={width}
      height={height}
      role="img"
      aria-label={diagram.title || 'Mermaid 饼图'}
    >
      {arcs.map((arc, idx) => (
        <path
          key={idx}
          d={arc.d}
          fill={arc.color}
          fillOpacity={0.85}
          stroke="var(--surface-panel)"
          strokeWidth={1.5}
        />
      ))}
      <circle cx={cx} cy={cy} r={34} fill="var(--surface-panel)" />
      {diagram.title && (
        <text
          x={182}
          y={26}
          fill="var(--ink-primary)"
          fontSize={12.5}
          fontWeight={600}
        >
          {diagram.title}
        </text>
      )}
      {arcs.map((arc, idx) => {
        const y = (diagram.title ? 48 : 30) + idx * 22;
        return (
          <g key={`leg-${idx}`}>
            <rect x={182} y={y - 8} width={9} height={9} rx={2.5} fill={arc.color} />
            <text x={198} y={y} fill="var(--ink-primary)" fontSize={11.5}>
              {arc.label}
            </text>
            <text
              x={366}
              y={y}
              textAnchor="end"
              fill="var(--ink-muted)"
              fontSize={11}
              fontFamily="var(--font-mono)"
            >
              {arc.pct}%
            </text>
          </g>
        );
      })}
    </svg>
  );
}

function MermaidBlockView({ code }: { code: string }) {
  const [viewMode, setViewMode] = useState<'diagram' | 'source'>('diagram');
  const [copied, setCopied] = useState(false);
  const markerId = useId().replace(/[^a-zA-Z0-9_-]/g, '');

  const parsed = useMemo(() => parseMermaidSource(code), [code]);

  const hasVisualDiagram =
    (parsed.kind === 'flowchart' && parsed.nodes.length > 0) ||
    (parsed.kind === 'sequence' && parsed.actors.length > 0) ||
    (parsed.kind === 'pie' && parsed.slices.length > 0) ||
    (parsed.kind === 'structured' &&
      (parsed.entities.length > 0 || parsed.relations.length > 0));

  const effectiveMode = hasVisualDiagram ? viewMode : 'source';

  const handleCopy = () => {
    navigator.clipboard?.writeText(code).catch(() => {});
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1600);
  };

  return (
    <div className="md-mermaid-card">
      <div className="md-mermaid-head">
        <span className="md-mermaid-title">
          <Workflow size={13} strokeWidth={1.6} />
          <span>mermaid · {parsed.diagramLabel}</span>
        </span>

        <div className="md-mermaid-controls">
          <div className="md-mermaid-seg" role="tablist" aria-label="Mermaid 视图切换">
            <button
              type="button"
              role="tab"
              aria-selected={effectiveMode === 'diagram'}
              className={`md-mermaid-seg-btn ${effectiveMode === 'diagram' ? 'active' : ''}`}
              disabled={!hasVisualDiagram}
              onClick={() => setViewMode('diagram')}
            >
              <Workflow size={11} strokeWidth={1.6} />
              <span>流程图视图</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={effectiveMode === 'source'}
              className={`md-mermaid-seg-btn ${effectiveMode === 'source' ? 'active' : ''}`}
              onClick={() => setViewMode('source')}
            >
              <Code size={11} strokeWidth={1.6} />
              <span>源码</span>
            </button>
          </div>

          <button
            type="button"
            className="md-code-copy"
            onClick={handleCopy}
            aria-label="复制 Mermaid 源码"
          >
            {copied ? (
              <>
                <Check size={12} strokeWidth={1.7} />
                <span>已复制</span>
              </>
            ) : (
              <>
                <Copy size={12} strokeWidth={1.6} />
                <span>复制</span>
              </>
            )}
          </button>
        </div>
      </div>

      {effectiveMode === 'source' ? (
        <pre className="md-pre">
          <code>{code}</code>
        </pre>
      ) : (
        <div className="md-mermaid-stage">
          {parsed.kind === 'flowchart' && (
            <FlowchartSvg diagram={parsed} markerId={`mk-${markerId}`} />
          )}
          {parsed.kind === 'sequence' && (
            <SequenceSvg diagram={parsed} markerId={`mk-${markerId}`} />
          )}
          {parsed.kind === 'pie' && <PieSvg diagram={parsed} />}
          {parsed.kind === 'structured' && (
            <div className="md-mermaid-fallback">
              {parsed.entities.length > 0 && (
                <div className="md-mermaid-fallback-grid">
                  {parsed.entities.map((ent, idx) => (
                    <div key={idx} className="md-mermaid-entity-card">
                      <div className="md-mermaid-entity-head">{ent.name}</div>
                      {ent.lines.length > 0 && (
                        <div className="md-mermaid-entity-body">
                          {ent.lines.map((line, li) => (
                            <span key={li}>{line}</span>
                          ))}
                        </div>
                      )}
                    </div>
                  ))}
                </div>
              )}
              {parsed.relations.length > 0 && (
                <div className="md-mermaid-rel-list">
                  {parsed.relations.map((rel, idx) => (
                    <span key={idx} className="md-mermaid-rel-pill">
                      {rel}
                    </span>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/* ============================================================================
   4. Standard GFM Token Renderer (Inline + Nested Blocks + Syntax Highlight)
   ============================================================================ */

interface RenderCallbacks {
  onOpenFile?: (localPath: string) => void;
  onOpenUrl?: (url: string) => void;
  onOpenTodo?: (todoRef: string) => void;
}

function unescapeHtmlEntities(text: string): string {
  if (!text.includes('&')) return text;
  return text
    .replace(/&amp;/g, '&')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&#x27;/gi, "'");
}

const STREAM_FADE_SEGMENT_RE =
  /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]|[A-Za-z0-9_]{1,8}|\s+|[^\s]/gu;
const STREAM_FADE_WINDOW = 180;
const STREAM_FADE_BUCKET = 96;
const STREAM_CODE_HIGHLIGHT_MAX_CHARS = 16_000;

/**
 * Split active streaming text into key-stable inline fade-in segments (`opacity: 0 -> 1`).
 *
 * Guarantees:
 * - Every Unicode code point is preserved verbatim (`\s+` + `[^\s]` partition).
 * - Each span is keyed by its immutable absolute character offset (`${keyPrefix}-f${start}`)
 *   so already-visible text never remounts or replays its animation when new characters arrive.
 * - Long paragraphs collapse text more than ~180 chars behind the live head on quantized
 *   boundaries so DOM span count stays tiny and bounded.
 */
function renderStreamingFadeText(text: string, keyPrefix: string): React.ReactNode {
  if (!text) return null;

  const rawCutoff =
    text.length > STREAM_FADE_WINDOW + STREAM_FADE_BUCKET
      ? Math.floor((text.length - STREAM_FADE_WINDOW) / STREAM_FADE_BUCKET) *
        STREAM_FADE_BUCKET
      : 0;

  const nodes: React.ReactNode[] = [];
  let prefixEnd = 0;
  let match: RegExpExecArray | null;
  STREAM_FADE_SEGMENT_RE.lastIndex = 0;

  while ((match = STREAM_FADE_SEGMENT_RE.exec(text)) !== null) {
    const start = match.index;
    const chunk = match[0];
    if (rawCutoff > 0 && start < rawCutoff) {
      prefixEnd = start + chunk.length;
      continue;
    }
    if (prefixEnd > 0 && nodes.length === 0) {
      nodes.push(
        <React.Fragment key={`${keyPrefix}-pre`}>{text.slice(0, prefixEnd)}</React.Fragment>,
      );
    }
    nodes.push(
      <span key={`${keyPrefix}-f${start}`} className="md-stream-seg">
        {chunk}
      </span>,
    );
  }

  if (nodes.length === 0 && prefixEnd > 0) {
    return text.slice(0, prefixEnd);
  }
  return nodes;
}

function pushRenderNodes(target: React.ReactNode[], node: React.ReactNode): void {
  if (node == null || typeof node === 'boolean') return;
  if (Array.isArray(node)) {
    for (const child of node) {
      target.push(child);
    }
  } else {
    target.push(node);
  }
}

/**
 * Render plain text while highlighting `@mentions` and gracefully handling any
 * CJK-punctuation-flanked `**bold**` spans that CommonMark flanking rules left literal.
 */
function renderPlainTextSegment(
  text: string,
  keyPrefix: string,
  animateStream = false,
): React.ReactNode {
  const decoded = unescapeHtmlEntities(text);
  const renderRun = (run: string, runKey: string): React.ReactNode =>
    animateStream ? renderStreamingFadeText(run, runKey) : run;

  if (!decoded.includes('@') && !decoded.includes('**')) {
    return renderRun(decoded, `${keyPrefix}-p0`);
  }
  const nodes: React.ReactNode[] = [];
  const re = /(\*\*([^*\n]+?)\*\*)|((?:^|[\s（(「【[《,，;；])@[a-zA-Z][\w-]*)/g;
  let lastIdx = 0;
  let match: RegExpExecArray | null;
  let seq = 0;

  while ((match = re.exec(decoded)) !== null) {
    if (match.index > lastIdx) {
      pushRenderNodes(
        nodes,
        renderRun(decoded.slice(lastIdx, match.index), `${keyPrefix}-p${lastIdx}`),
      );
    }
    const key = `${keyPrefix}-t${seq++}`;
    if (match[1]) {
      const inner = match[2].trim();
      if (inner) {
        nodes.push(<strong key={key}>{renderRun(inner, `${key}b`)}</strong>);
      } else {
        pushRenderNodes(nodes, renderRun(match[1], `${key}r`));
      }
    } else if (match[3]) {
      const full = match[3];
      const atIdx = full.indexOf('@');
      if (atIdx > 0) {
        pushRenderNodes(nodes, renderRun(full.slice(0, atIdx), `${key}-sp`));
      }
      nodes.push(
        <span key={key} className={animateStream ? 'mention-ink md-stream-seg' : 'mention-ink'}>
          {full.slice(atIdx)}
        </span>,
      );
    }
    lastIdx = match.index + match[0].length;
  }

  if (seq === 0) {
    return renderRun(decoded, `${keyPrefix}-p0`);
  }
  if (lastIdx < decoded.length) {
    pushRenderNodes(nodes, renderRun(decoded.slice(lastIdx), `${keyPrefix}-p${lastIdx}`));
  }
  return nodes.length === 1 ? nodes[0] : nodes;
}

function renderLinkToken(
  href: string,
  children: React.ReactNode,
  labelText: string,
  key: string,
  cb: RenderCallbacks,
): React.ReactNode {
  if (href === STREAMING_FILE_HREF) {
    return (
      <span key={key} className="md-file-link" aria-busy="true">
        <FileText size={12} strokeWidth={1.6} />
        <span>{children}</span>
      </span>
    );
  }
  if (href === STREAMING_EXT_HREF) {
    return (
      <span key={key} className="md-link md-link-ext" aria-busy="true">
        <span>{children}</span>
        <ArrowUpRight
          size={11}
          strokeWidth={1.7}
          className="md-link-ext-icon"
        />
      </span>
    );
  }
  if (href === STREAMING_TODO_HREF) {
    return (
      <span key={key} className="md-todo-link is-streaming" aria-busy="true">
        {children}
      </span>
    );
  }
  if (href === STREAMING_PENDING_HREF) {
    return (
      <span key={key} className="md-link" aria-busy="true">
        {children}
      </span>
    );
  }
  const todoRef = parseTodoLinkRef(href);
  if (todoRef) {
    return (
      <button
        key={key}
        type="button"
        className="md-todo-link"
        data-todo-ref={todoRef}
        title={`在右侧面板查看事项 #${todoRef}`}
        onClick={(e) => {
          if (typeof window !== 'undefined' && window.getSelection()?.toString()) {
            return;
          }
          e.preventDefault();
          e.stopPropagation();
          cb.onOpenTodo?.(todoRef);
        }}
      >
        <span>{children}</span>
      </button>
    );
  }
  if (href.startsWith('file://')) {
    const localPath = decodeFileHref(href);
    return (
      <button
        key={key}
        type="button"
        className="md-file-link"
        data-file-path={localPath}
        title={cb.onOpenFile ? `在右侧栏查看 ${labelText}` : labelText}
        onClick={() => cb.onOpenFile?.(localPath)}
      >
        <FileText size={12} strokeWidth={1.6} />
        <span>{children}</span>
      </button>
    );
  }
  if (/^https?:\/\//i.test(href) && cb.onOpenUrl) {
    return (
      <a
        key={key}
        href={href}
        className="md-link md-link-ext"
        title={`在系统浏览器中打开 ${href}`}
        onClick={(e) => {
          if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) {
            return;
          }
          e.preventDefault();
          cb.onOpenUrl?.(href);
        }}
      >
        <span>{children}</span>
        <ArrowUpRight
          size={11}
          strokeWidth={1.7}
          className="md-link-ext-icon"
        />
      </a>
    );
  }
  return (
    <a
      key={key}
      href={href}
      target="_blank"
      rel="noreferrer"
      className="md-link"
    >
      {children}
    </a>
  );
}

function renderInlineTokens(
  tokens: readonly KeelMarkdownToken[] | undefined,
  keyPrefix: string,
  cb: RenderCallbacks,
  animateStream = false,
): React.ReactNode[] {
  if (!tokens || tokens.length === 0) return [];
  const out: React.ReactNode[] = [];

  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i];
    const key = `${keyPrefix}-${i}`;

    switch (tok.type) {
      case 'text': {
        const textTok = tok as Tokens.Text;
        if (textTok.tokens && textTok.tokens.length > 0) {
          out.push(
            <React.Fragment key={key}>
              {renderInlineTokens(
                textTok.tokens as KeelMarkdownToken[],
                `${key}x`,
                cb,
                animateStream,
              )}
            </React.Fragment>,
          );
        } else {
          out.push(
            <React.Fragment key={key}>
              {renderPlainTextSegment(textTok.text, key, animateStream)}
            </React.Fragment>,
          );
        }
        break;
      }

      case 'escape': {
        const escTok = tok as Tokens.Escape;
        const text = unescapeHtmlEntities(escTok.text);
        out.push(
          animateStream ? (
            <span key={key} className="md-stream-seg">
              {text}
            </span>
          ) : (
            text
          ),
        );
        break;
      }

      case 'codespan': {
        const codeTok = tok as Tokens.Codespan;
        const decodedCode = unescapeHtmlEntities(codeTok.text);
        out.push(
          <code key={key} className={animateStream ? 'md-stream-seg' : undefined}>
            {animateStream ? renderStreamingFadeText(decodedCode, `${key}c`) : decodedCode}
          </code>,
        );
        break;
      }

      case 'strong': {
        const strongTok = tok as Tokens.Strong;
        out.push(
          <strong key={key}>
            {renderInlineTokens(
              strongTok.tokens as KeelMarkdownToken[],
              `${key}b`,
              cb,
              animateStream,
            )}
          </strong>,
        );
        break;
      }

      case 'em': {
        const emTok = tok as Tokens.Em;
        out.push(
          <em key={key}>
            {renderInlineTokens(
              emTok.tokens as KeelMarkdownToken[],
              `${key}i`,
              cb,
              animateStream,
            )}
          </em>,
        );
        break;
      }

      case 'del': {
        const delTok = tok as Tokens.Del;
        out.push(
          <del key={key}>
            {renderInlineTokens(
              delTok.tokens as KeelMarkdownToken[],
              `${key}s`,
              cb,
              animateStream,
            )}
          </del>,
        );
        break;
      }

      case 'br':
        out.push(<br key={key} />);
        break;

      case 'link': {
        const linkTok = tok as Tokens.Link;
        const inner =
          linkTok.tokens && linkTok.tokens.length > 0
            ? renderInlineTokens(
                linkTok.tokens as KeelMarkdownToken[],
                `${key}a`,
                cb,
                animateStream,
              )
            : animateStream
            ? renderStreamingFadeText(unescapeHtmlEntities(linkTok.text), `${key}a`)
            : unescapeHtmlEntities(linkTok.text);
        out.push(
          renderLinkToken(
            linkTok.href,
            inner,
            unescapeHtmlEntities(linkTok.text || linkTok.href),
            key,
            cb,
          ),
        );
        break;
      }

      case 'image': {
        const imgTok = tok as Tokens.Image;
        out.push(
          <img
            key={key}
            src={imgTok.href}
            alt={unescapeHtmlEntities(imgTok.text || '')}
            title={imgTok.title ? unescapeHtmlEntities(imgTok.title) : undefined}
            className="md-inline-img"
            loading="lazy"
          />,
        );
        break;
      }

      case 'inlineMath': {
        const mathTok = tok as InlineMathToken;
        out.push(<InlineMathView key={key} expr={mathTok.text} keyPrefix={`${key}m`} />);
        break;
      }

      case 'html': {
        const htmlTok = tok as Tokens.HTML;
        out.push(
          <React.Fragment key={key}>{htmlTok.raw}</React.Fragment>,
        );
        break;
      }

      default: {
        if ('raw' in tok && typeof tok.raw === 'string') {
          out.push(<React.Fragment key={key}>{tok.raw}</React.Fragment>);
        }
        break;
      }
    }
  }

  return out;
}

/**
 * Split highlight.js HTML output into line-aligned fragments with balanced `<span ...>` tags
 * using O(N) chunk slicing so every line mounts inside its own stable `<span className="md-code-line">`
 * without leaking unclosed tags across multi-line comments, template strings, or EOF.
 */
export function splitHtmlIntoBalancedLines(html: string): string[] {
  if (!html) return [];
  const lines: string[] = [];
  const openTags: string[] = [];
  const len = html.length;
  let current = '';
  let i = 0;

  while (i < len) {
    const nextLt = html.indexOf('<', i);
    const nextNl = html.indexOf('\n', i);

    let nextSpecial = len;
    if (nextLt >= 0 && nextLt < nextSpecial) nextSpecial = nextLt;
    if (nextNl >= 0 && nextNl < nextSpecial) nextSpecial = nextNl;

    if (nextSpecial > i) {
      current += html.slice(i, nextSpecial);
      i = nextSpecial;
    }
    if (i >= len) break;

    if (html[i] === '<') {
      const closeIdx = html.indexOf('>', i + 1);
      if (closeIdx < 0) {
        current += html.slice(i);
        break;
      }
      const tag = html.slice(i, closeIdx + 1);
      if (/^<\/span\s*>$/i.test(tag)) {
        if (openTags.length > 0) openTags.pop();
      } else if (/^<span\b/i.test(tag) && !tag.endsWith('/>')) {
        openTags.push(tag);
      }
      current += tag;
      i = closeIdx + 1;
      continue;
    }

    // Newline: close open tags on this line and reopen on the next line
    if (openTags.length > 0) {
      current += '</span>'.repeat(openTags.length);
    }
    lines.push(current);
    current = openTags.length > 0 ? openTags.join('') : '';
    i += 1;
  }

  if (openTags.length > 0) {
    current += '</span>'.repeat(openTags.length);
  }
  lines.push(current);
  return lines;
}

export interface CodeBlockLineDescriptor {
  plainText: string;
  html: string | null;
  hasNewline: boolean;
}

const STREAM_HIGHLIGHT_BUCKET_THRESHOLD_CHARS = 4_096;
const STREAM_HIGHLIGHT_BUCKET_LINES = 8;

/**
 * Deterministic, strictly monotonic prefix slice for streaming syntax highlighting:
 * - Splits only on completed lines (never depends on trailing active line characters).
 * - Above 4KB, preserves EVERY line that fit inside the initial 4KB window (`baseLines`)
 *   and quantizes additional lines to 8-line buckets so crossing 4KB (including <8 long lines)
 *   NEVER rolls back previously highlighted lines to plain text.
 * - Above `STREAM_CODE_HIGHLIGHT_MAX_CHARS`, freezes the highlighted prefix deterministically
 *   so earlier highlighted lines NEVER roll back and lose user selection.
 */
export function resolveStreamingHighlightSource(completedPart: string): string {
  if (!completedPart) return '';
  if (completedPart.length <= STREAM_HIGHLIGHT_BUCKET_THRESHOLD_CHARS) {
    return completedPart;
  }

  let bounded = completedPart;
  if (bounded.length > STREAM_CODE_HIGHLIGHT_MAX_CHARS) {
    const safeCut = bounded.lastIndexOf('\n', STREAM_CODE_HIGHLIGHT_MAX_CHARS);
    bounded = safeCut >= 0 ? bounded.slice(0, safeCut) : '';
  }
  if (!bounded) return '';
  if (bounded.length <= STREAM_HIGHLIGHT_BUCKET_THRESHOLD_CHARS) {
    return bounded;
  }

  // Compute exact number of completed lines that fit within the initial 4KB threshold so
  // crossing 4KB is strictly monotonic (never rolls back lines that were already highlighted).
  const baseCut = bounded.lastIndexOf('\n', STREAM_HIGHLIGHT_BUCKET_THRESHOLD_CHARS);
  let baseLines = 0;
  if (baseCut >= 0) {
    baseLines = 1;
    for (let i = 0; i < baseCut; i += 1) {
      if (bounded.charCodeAt(i) === 10) baseLines += 1;
    }
  }

  let totalBreaks = 0;
  for (let i = 0; i < bounded.length; i += 1) {
    if (bounded.charCodeAt(i) === 10) totalBreaks += 1;
  }
  const completedCount = totalBreaks + 1;
  const bucketLines =
    Math.floor(completedCount / STREAM_HIGHLIGHT_BUCKET_LINES) * STREAM_HIGHLIGHT_BUCKET_LINES;
  const targetLines = Math.max(baseLines, bucketLines);
  if (targetLines <= 0) return '';
  if (targetLines >= completedCount) return bounded;

  let seen = 0;
  for (let i = 0; i < bounded.length; i += 1) {
    if (bounded.charCodeAt(i) === 10) {
      seen += 1;
      if (seen === targetLines) {
        return bounded.slice(0, i);
      }
    }
  }
  return bounded;
}

/**
 * Highlight completed code lines into balanced per-line HTML fragments.
 * Separated from trailing active line assembly so 60/120fps character updates remain O(1).
 */
export function highlightCodeToLines(source: string, lang: string): string[] | null {
  if (!source) return null;
  const html = highlightCodeHtml(source, lang);
  return html ? splitHtmlIntoBalancedLines(html) : null;
}

/**
 * Assemble per-line descriptors from raw code + precomputed line-level HTML fragments.
 */
export function assembleCodeBlockLines(
  code: string,
  highlightedLines: readonly string[] | null,
  streaming: boolean,
): { lines: CodeBlockLineDescriptor[]; hasHighlight: boolean } {
  const rawLines = code.split('\n');
  const lastIdx = rawLines.length - 1;
  const lines: CodeBlockLineDescriptor[] = rawLines.map((plainText, idx) => {
    const isTrailingActive = streaming && idx === lastIdx;
    const html =
      !isTrailingActive && highlightedLines && idx < highlightedLines.length
        ? highlightedLines[idx]
        : null;
    return {
      plainText,
      html,
      hasNewline: idx < lastIdx,
    };
  });
  return { lines, hasHighlight: Boolean(highlightedLines && highlightedLines.length > 0) };
}

/**
 * Convenience helper for tests and settled rendering combining highlight + assembly.
 */
export function buildCodeBlockLines(
  code: string,
  lang: string,
  streaming: boolean,
): { lines: CodeBlockLineDescriptor[]; hasHighlight: boolean } {
  if (streaming) {
    const lastNl = code.lastIndexOf('\n');
    const completedPart = lastNl >= 0 ? code.slice(0, lastNl) : '';
    const highlightSource = resolveStreamingHighlightSource(completedPart);
    const completedHtmlLines = highlightCodeToLines(highlightSource, lang);
    return assembleCodeBlockLines(code, completedHtmlLines, true);
  }
  const fullHtmlLines = highlightCodeToLines(code, lang);
  return assembleCodeBlockLines(code, fullHtmlLines, false);
}

/**
 * Merge newly computed line descriptors with a selection-frozen snapshot so any line
 * already mounted when the user started selecting preserves its exact DOM node kind
 * (never swapping plain-text <-> innerHTML while selected), while newly appended lines
 * still stream in cleanly underneath.
 */
export function mergeSelectionProtectedLines(
  lockedLines: readonly CodeBlockLineDescriptor[],
  nextLines: readonly CodeBlockLineDescriptor[],
): CodeBlockLineDescriptor[] {
  return nextLines.map((nextLine, idx) => {
    const prev = idx < lockedLines.length ? lockedLines[idx] : null;
    if (!prev) return nextLine;
    // If the line was plain text when selected, keep plain text (in-place textNode update)
    // instead of switching to dangerouslySetInnerHTML which would destroy the Range anchor.
    if (prev.html === null) {
      return {
        plainText: nextLine.plainText,
        html: null,
        hasNewline: nextLine.hasNewline,
      };
    }
    // If the line was highlighted and its text didn't change, preserve exact previous HTML
    if (prev.plainText === nextLine.plainText) {
      return {
        plainText: prev.plainText,
        html: prev.html,
        hasNewline: nextLine.hasNewline,
      };
    }
    return nextLine;
  });
}

function isSelectionInsideNode(node: Node | null): boolean {
  if (!node || typeof window === 'undefined') return false;
  const sel = window.getSelection();
  if (!sel || sel.isCollapsed || sel.rangeCount === 0) return false;
  if (!sel.toString()) return false;
  return (
    (sel.anchorNode !== null && node.contains(sel.anchorNode)) ||
    (sel.focusNode !== null && node.contains(sel.focusNode))
  );
}

const CodeLine = React.memo(function CodeLine({
  html,
  plainText,
  hasNewline,
}: CodeBlockLineDescriptor) {
  if (html !== null) {
    return (
      <span
        className="md-code-line"
        // highlight.js escapes all source characters into safe <span class="hljs-*"> tokens
        dangerouslySetInnerHTML={{ __html: hasNewline ? `${html}\n` : html }}
      />
    );
  }
  return <span className="md-code-line">{hasNewline ? `${plainText}\n` : plainText}</span>;
});

export function CodeBlockView({
  lang,
  code,
  streaming = false,
}: {
  lang: string;
  code: string;
  streaming?: boolean;
}) {
  const [copied, setCopied] = useState(false);
  const [wrapped, setWrapped] = useState(false);
  // Pure state snapshot of line descriptors captured while user holds a selection inside `<code>`.
  // Kept strictly outside render-phase DOM/Ref side effects (React StrictMode / Concurrent safe).
  const [lockedSelectionLines, setLockedSelectionLines] = useState<
    readonly CodeBlockLineDescriptor[] | null
  >(null);

  const codeRef = useRef<HTMLElement | null>(null);
  const copyTimerRef = useRef<number | null>(null);
  // Permanently tracks whether this block ever streamed (always renders single <code> root + <CodeLine>).
  const hasStreamedRef = useRef<boolean>(streaming);
  useEffect(() => {
    if (streaming) {
      hasStreamedRef.current = true;
    }
  }, [streaming]);
  const isStreamLocked = streaming || hasStreamedRef.current;

  // Stage 1: isolate completed lines first so trailing character frames only run O(1) lastIndexOf
  // and skip the >4KB bucket scan altogether until a newline actually arrives.
  const completedPart = useMemo(() => {
    if (!streaming) return code;
    const lastNl = code.lastIndexOf('\n');
    return lastNl >= 0 ? code.slice(0, lastNl) : '';
  }, [code, streaming]);

  // Stage 2: compute monotonic highlight slice strictly on `completedPart` changes
  const highlightSource = useMemo(
    () => (streaming ? resolveStreamingHighlightSource(completedPart) : completedPart),
    [completedPart, streaming],
  );

  const highlightedLines = useMemo(
    () => highlightCodeToLines(highlightSource, lang),
    [highlightSource, lang],
  );

  const computed = useMemo(
    () => assembleCodeBlockLines(code, highlightedLines, streaming),
    [code, highlightedLines, streaming],
  );

  const activeLines = useMemo(() => {
    if (!lockedSelectionLines) return computed.lines;
    return mergeSelectionProtectedLines(lockedSelectionLines, computed.lines);
  }, [lockedSelectionLines, computed.lines]);

  const activeHasHighlight = useMemo(
    () => computed.hasHighlight || activeLines.some((l) => l.html !== null),
    [computed.hasHighlight, activeLines],
  );

  const latestRenderedLinesRef = useRef<readonly CodeBlockLineDescriptor[]>(activeLines);
  useEffect(() => {
    latestRenderedLinesRef.current = activeLines;
  }, [activeLines]);

  // Attach lightweight selectionchange listener ONLY while streaming or while a selection lock is held
  // (0 listeners on idle settled code blocks). Re-verifies selection on mount/update so cleared
  // selections between render and commit immediately unlock and apply final highlighting.
  const shouldWatchSelection = streaming || lockedSelectionLines !== null;
  useEffect(() => {
    if (!shouldWatchSelection || typeof document === 'undefined') return undefined;

    const syncSelectionLock = () => {
      const selectedInside = isSelectionInsideNode(codeRef.current);
      if (selectedInside) {
        setLockedSelectionLines((prev) =>
          prev && prev.length >= latestRenderedLinesRef.current.length
            ? prev
            : latestRenderedLinesRef.current,
        );
      } else {
        setLockedSelectionLines((prev) => (prev !== null ? null : prev));
      }
    };

    syncSelectionLock();
    document.addEventListener('selectionchange', syncSelectionLock);
    return () => {
      document.removeEventListener('selectionchange', syncSelectionLock);
    };
  }, [shouldWatchSelection, lang]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
        copyTimerRef.current = null;
      }
    };
  }, []);

  const handleCopy = useCallback(() => {
    void ipc
      .writeClipboardText(code)
      .catch(() => navigator.clipboard?.writeText(code))
      .then(() => {
        setCopied(true);
        if (copyTimerRef.current !== null) {
          window.clearTimeout(copyTimerRef.current);
        }
        copyTimerRef.current = window.setTimeout(() => {
          setCopied(false);
          copyTimerRef.current = null;
        }, 1600);
      })
      .catch(() => {});
  }, [code]);

  return (
    <div
      className="md-code-block"
      data-code-lang={lang || ''}
      data-code-stream-locked={isStreamLocked ? 'true' : 'false'}
      data-code-wrapped={wrapped ? 'true' : 'false'}
    >
      <div className="md-code-head">
        <span className="md-code-lang">{lang || 'text'}</span>
        <div className="md-code-actions">
          <button
            type="button"
            className={`md-code-icon-btn${wrapped ? ' is-active' : ''}`}
            onClick={() => setWrapped((prev) => !prev)}
            aria-pressed={wrapped}
            aria-label={wrapped ? '关闭自动换行' : '开启自动换行'}
            title={wrapped ? '关闭自动换行' : '开启自动换行'}
          >
            <WrapText size={13} strokeWidth={1.75} />
          </button>
          <button
            type="button"
            className={`md-code-icon-btn md-code-copy${copied ? ' is-copied' : ''}`}
            onClick={handleCopy}
            aria-label={copied ? '已复制代码' : '复制代码'}
            title={copied ? '已复制' : '复制代码'}
          >
            {copied ? (
              <Check size={13} strokeWidth={1.85} />
            ) : (
              <Copy size={13} strokeWidth={1.75} />
            )}
          </button>
        </div>
      </div>
      <pre className={`md-pre${wrapped ? ' is-wrapped' : ''}`}>
        <code ref={codeRef} className={activeHasHighlight ? 'hljs' : undefined}>
          {activeLines.map((line, idx) => (
            <CodeLine
              key={idx}
              html={line.html}
              plainText={line.plainText}
              hasNewline={line.hasNewline}
            />
          ))}
        </code>
      </pre>
    </div>
  );
}

type TableColTier = 'xs' | 'sm' | 'md' | 'lg' | 'fluid';

interface TableColProfile {
  tier: TableColTier;
  longHeader: boolean;
}

function extractInlinePlainText(tokens: readonly KeelMarkdownToken[] | undefined, fallback = ''): string {
  if (!tokens || tokens.length === 0) return unescapeHtmlEntities(fallback);
  let out = '';
  for (const tok of tokens) {
    switch (tok.type) {
      case 'text':
      case 'escape':
      case 'codespan':
        out += unescapeHtmlEntities((tok as Tokens.Text | Tokens.Codespan).text ?? '');
        break;
      case 'link': {
        const l = tok as Tokens.Link;
        out +=
          l.tokens && l.tokens.length > 0
            ? extractInlinePlainText(l.tokens as KeelMarkdownToken[], l.text)
            : unescapeHtmlEntities(l.text || l.href || '');
        break;
      }
      case 'strong':
      case 'em':
      case 'del': {
        const nested = (tok as Tokens.Strong | Tokens.Em | Tokens.Del).tokens as
          | KeelMarkdownToken[]
          | undefined;
        out += extractInlinePlainText(nested, (tok as Tokens.Strong).text ?? '');
        break;
      }
      case 'br':
        out += ' ';
        break;
      case 'image':
        out += unescapeHtmlEntities((tok as Tokens.Image).text || '');
        break;
      case 'inlineMath':
        out += (tok as InlineMathToken).text ?? '';
        break;
      default:
        if ('text' in tok && typeof tok.text === 'string') {
          out += unescapeHtmlEntities(tok.text);
        } else if ('raw' in tok && typeof tok.raw === 'string') {
          out += unescapeHtmlEntities(tok.raw);
        }
        break;
    }
  }
  return out;
}

function estimateDisplayUnits(text: string): number {
  let units = 0;
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    // CJK, kana, hangul, fullwidth punctuation occupy ~1.85x Latin character advance
    units += code > 0x2e7f ? 1.85 : 1;
  }
  return units;
}

function computeTableColumnProfiles(tTok: Tokens.Table): {
  profiles: TableColProfile[];
  allowStickyFirstCol: boolean;
} {
  const colCount = tTok.header.length;
  const profiles: TableColProfile[] = [];
  let firstColPeak = 0;

  for (let ci = 0; ci < colCount; ci++) {
    const headerText = extractInlinePlainText(
      tTok.header[ci]?.tokens as KeelMarkdownToken[] | undefined,
      tTok.header[ci]?.text ?? '',
    ).trim();
    const headerUnits = estimateDisplayUnits(headerText);
    let maxBodyUnits = 0;

    for (let ri = 0; ri < tTok.rows.length; ri++) {
      const cell = tTok.rows[ri]?.[ci];
      if (!cell) continue;
      const plain = extractInlinePlainText(
        cell.tokens as KeelMarkdownToken[] | undefined,
        cell.text ?? '',
      ).trim();
      const u = estimateDisplayUnits(plain);
      if (u > maxBodyUnits) maxBodyUnits = u;
    }

    const peak = Math.max(headerUnits, maxBodyUnits);
    if (ci === 0) firstColPeak = peak;

    let tier: TableColTier;
    if (colCount <= 2) {
      if (ci === 0) {
        tier = peak <= 12 ? 'xs' : peak <= 26 ? 'sm' : 'md';
      } else {
        tier = 'fluid';
      }
    } else if (peak <= 11) {
      tier = 'xs';
    } else if (peak <= 28) {
      tier = 'sm';
    } else if (peak <= 54) {
      tier = 'md';
    } else {
      tier = 'lg';
    }

    profiles.push({
      tier,
      longHeader: headerUnits > 26,
    });
  }

  // Only freeze the first column when scrolling horizontally if it's a compact label/key column
  const allowStickyFirstCol = colCount >= 3 && firstColPeak <= 30;
  return { profiles, allowStickyFirstCol };
}

function escapeMarkdownPipe(text: string): string {
  return text.replace(/\|/g, '\\|').replace(/\r?\n/g, ' ').trim();
}

function serializeTableToMarkdown(tTok: Tokens.Table): string {
  const raw = typeof tTok.raw === 'string' ? tTok.raw.trim() : '';
  if (raw) return raw;
  const headerLine = `| ${tTok.header
    .map((c) => escapeMarkdownPipe(extractInlinePlainText(c.tokens as KeelMarkdownToken[], c.text)))
    .join(' | ')} |`;
  const alignLine = `| ${tTok.align
    .map((a) => (a === 'center' ? ':---:' : a === 'right' ? '---:' : a === 'left' ? ':---' : '---'))
    .join(' | ')} |`;
  const bodyLines = tTok.rows.map(
    (row) =>
      `| ${row
        .map((c) =>
          escapeMarkdownPipe(extractInlinePlainText(c.tokens as KeelMarkdownToken[], c.text)),
        )
        .join(' | ')} |`,
  );
  return [headerLine, alignLine, ...bodyLines].join('\n');
}

function serializeTableToTsv(tTok: Tokens.Table): string {
  const cleanCell = (c: Tokens.TableCell) =>
    extractInlinePlainText(c.tokens as KeelMarkdownToken[], c.text)
      .replace(/[\t\r\n]+/g, ' ')
      .trim();
  const lines = [
    tTok.header.map(cleanCell).join('\t'),
    ...tTok.rows.map((row) => row.map(cleanCell).join('\t')),
  ];
  return lines.join('\n');
}

function MarkdownTableView({
  token,
  keyPrefix,
  cb,
  showCursor,
}: {
  token: Tokens.Table;
  keyPrefix: string;
  cb: RenderCallbacks;
  showCursor: boolean;
}) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const copyTimerRef = useRef<number | null>(null);
  const [scrollState, setScrollState] = useState({
    scrollable: false,
    canLeft: false,
    canRight: false,
  });
  const [copiedMode, setCopiedMode] = useState<'md' | 'tsv' | null>(null);
  const [modalOpen, setModalOpen] = useState(false);
  const [modalMounted, setModalMounted] = useState(false);

  const colCount = token.header.length;
  const rowCount = token.rows.length;
  const animateHeader = showCursor && rowCount === 0;

  const { profiles, allowStickyFirstCol } = useMemo(
    () => computeTableColumnProfiles(token),
    [token],
  );

  const syncScrollState = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    const scrollable = el.scrollWidth - el.clientWidth > 2;
    const canLeft = scrollable && el.scrollLeft > 2;
    const canRight = scrollable && el.scrollLeft + el.clientWidth < el.scrollWidth - 2;
    setScrollState((prev) =>
      prev.scrollable === scrollable && prev.canLeft === canLeft && prev.canRight === canRight
        ? prev
        : { scrollable, canLeft, canRight },
    );
  }, []);

  useEffect(() => {
    syncScrollState();
    const el = scrollRef.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    let rafId: number | null = null;
    const ro = new ResizeObserver(() => {
      if (rafId !== null) return;
      rafId = window.requestAnimationFrame(() => {
        rafId = null;
        syncScrollState();
      });
    });
    ro.observe(el);
    const tableEl = el.firstElementChild;
    if (tableEl) ro.observe(tableEl);
    return () => {
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      ro.disconnect();
    };
  }, [syncScrollState, colCount, rowCount]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const handleCopy = useCallback(
    (mode: 'md' | 'tsv') => {
      const payload =
        mode === 'tsv' ? serializeTableToTsv(token) : serializeTableToMarkdown(token);
      navigator.clipboard?.writeText(payload).catch(() => {});
      setCopiedMode(mode);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        setCopiedMode(null);
        copyTimerRef.current = null;
      }, 1600);
    },
    [token],
  );

  const openModal = useCallback(() => {
    setModalMounted(true);
    setModalOpen(true);
  }, []);

  const modalCallbacks = useMemo<RenderCallbacks>(
    () => ({
      onOpenFile: cb.onOpenFile
        ? (filePath: string) => {
            setModalOpen(false);
            cb.onOpenFile?.(filePath);
          }
        : undefined,
      onOpenUrl: cb.onOpenUrl,
    }),
    [cb.onOpenFile, cb.onOpenUrl],
  );

  const renderTableElement = (
    variant: 'inline' | 'modal',
    callbacks: RenderCallbacks,
    allowAnimate: boolean,
  ) => (
    <table
      className={
        variant === 'modal'
          ? 'md-table md-table-in-modal'
          : `md-table${allowStickyFirstCol && scrollState.scrollable ? ' has-sticky-col' : ''}`
      }
    >
      <thead>
        <tr>
          {token.header.map((cell, ci) => {
            const prof = profiles[ci];
            const cls = [
              prof ? `md-col-${prof.tier}` : '',
              prof?.longHeader ? 'md-th-wrap' : '',
            ]
              .filter(Boolean)
              .join(' ');
            return (
              <th
                key={`${keyPrefix}-${variant}-th-${ci}`}
                className={cls || undefined}
                style={token.align[ci] ? { textAlign: token.align[ci]! } : undefined}
              >
                <div className="md-th-inner">
                  {renderInlineTokens(
                    cell.tokens as KeelMarkdownToken[],
                    `${keyPrefix}${variant}th${ci}`,
                    callbacks,
                    allowAnimate && animateHeader,
                  )}
                </div>
              </th>
            );
          })}
        </tr>
      </thead>
      <tbody>
        {token.rows.map((row, ri) => {
          const animateRow = allowAnimate && showCursor && ri === rowCount - 1;
          return (
            <tr key={`${keyPrefix}-${variant}-tr-${ri}`}>
              {row.map((cell, ci) => {
                const prof = profiles[ci];
                const cls = prof ? `md-col-${prof.tier}` : undefined;
                return (
                  <td
                    key={`${keyPrefix}-${variant}-td-${ri}-${ci}`}
                    className={cls}
                    style={token.align[ci] ? { textAlign: token.align[ci]! } : undefined}
                  >
                    <div className="md-cell">
                      {renderInlineTokens(
                        cell.tokens as KeelMarkdownToken[],
                        `${keyPrefix}${variant}td${ri}-${ci}`,
                        callbacks,
                        animateRow,
                      )}
                    </div>
                  </td>
                );
              })}
            </tr>
          );
        })}
      </tbody>
    </table>
  );

  const cardClass = [
    'md-table-wrap',
    scrollState.scrollable ? 'is-scrollable' : '',
    scrollState.canLeft ? 'can-scroll-left' : '',
    scrollState.canRight ? 'can-scroll-right' : '',
    allowStickyFirstCol && scrollState.scrollable ? 'has-sticky-col' : '',
  ]
    .filter(Boolean)
    .join(' ');

  return (
    <>
      <div
        className={cardClass}
        data-cols={colCount}
        data-no-history-swipe="true"
      >
        {!showCursor && (
          <div className="md-table-float-bar" role="toolbar" aria-label="表格操作">
            <button
              type="button"
              className={`md-table-act${copiedMode === 'md' ? ' is-copied' : ''}`}
              onClick={() => handleCopy('md')}
              title="复制 Markdown 表格"
              aria-label="复制 Markdown 表格"
            >
              {copiedMode === 'md' ? (
                <>
                  <Check size={12} strokeWidth={1.75} />
                  <span>已复制</span>
                </>
              ) : (
                <>
                  <Copy size={12} strokeWidth={1.6} />
                  <span>复制</span>
                </>
              )}
            </button>
            <button
              type="button"
              className="md-table-act"
              onClick={openModal}
              title="宽屏展开查看表格"
              aria-label="宽屏展开查看表格"
            >
              <Maximize size={12} strokeWidth={1.6} />
              <span>展开</span>
            </button>
          </div>
        )}

        <div
          ref={scrollRef}
          className="md-table-scroll"
          onScroll={syncScrollState}
        >
          {renderTableElement('inline', cb, true)}
        </div>
      </div>

      {modalMounted && typeof document !== 'undefined'
        ? createPortal(
            <DialogShell
              open={modalOpen}
              onClose={() => setModalOpen(false)}
              width={1160}
              ariaLabel="宽屏查看表格"
              className="md-table-modal-card"
            >
              <div className="md-table-modal-head">
                <div className="md-table-modal-title-group">
                  <Table size={14} strokeWidth={1.65} />
                  <span className="md-table-modal-title">表格视图</span>
                  <span className="md-table-modal-meta">
                    {rowCount} 行 · {colCount} 列
                  </span>
                </div>
                <div className="md-table-modal-actions">
                  <button
                    type="button"
                    className={`md-table-modal-btn${copiedMode === 'md' ? ' is-copied' : ''}`}
                    onClick={() => handleCopy('md')}
                  >
                    {copiedMode === 'md' ? (
                      <>
                        <Check size={12} strokeWidth={1.75} />
                        <span>已复制 Markdown</span>
                      </>
                    ) : (
                      <>
                        <Copy size={12} strokeWidth={1.6} />
                        <span>复制 Markdown</span>
                      </>
                    )}
                  </button>
                  <button
                    type="button"
                    className={`md-table-modal-btn${copiedMode === 'tsv' ? ' is-copied' : ''}`}
                    onClick={() => handleCopy('tsv')}
                    title="复制为制表符分隔格式，可直接粘贴到 Excel / 飞书表格"
                  >
                    {copiedMode === 'tsv' ? (
                      <>
                        <Check size={12} strokeWidth={1.75} />
                        <span>已复制表格</span>
                      </>
                    ) : (
                      <>
                        <Copy size={12} strokeWidth={1.6} />
                        <span>复制为表格</span>
                      </>
                    )}
                  </button>
                  <button
                    type="button"
                    className="md-table-modal-btn icon-only"
                    onClick={() => setModalOpen(false)}
                    aria-label="关闭表格视图"
                    title="关闭 (Esc)"
                  >
                    <X size={14} strokeWidth={1.7} />
                  </button>
                </div>
              </div>
              <div className="md-table-modal-body" data-no-history-swipe="true">
                {renderTableElement('modal', modalCallbacks, false)}
              </div>
            </DialogShell>,
            document.body,
          )
        : null}
    </>
  );
}

function renderBlockTokens(
  tokens: readonly KeelMarkdownToken[],
  keyPrefix: string,
  cb: RenderCallbacks,
  showCursorOnLast = false,
): React.ReactNode[] {
  const visible = tokens.filter((t) => t.type !== 'space');
  return visible.map((tok, idx) =>
    renderBlockToken(
      tok,
      `${keyPrefix}-${idx}`,
      cb,
      showCursorOnLast && idx === visible.length - 1,
    ),
  );
}

function renderBlockToken(
  tok: KeelMarkdownToken,
  key: string,
  cb: RenderCallbacks,
  showCursor: boolean,
): React.ReactNode {
  switch (tok.type) {
    case 'code': {
      const codeTok = tok as Tokens.Code;
      const lang = (codeTok.lang ?? '').trim();
      const code = codeTok.text ?? '';
      if (isInlineVisualLanguage(lang)) {
        return (
          <InlineHtmlVisualCard
            key={key}
            html={code}
            lang={lang}
            streaming={showCursor}
          />
        );
      }
      if (lang.toLowerCase() === 'mermaid') {
        return <MermaidBlockView key={key} code={code} />;
      }
      return <CodeBlockView key={key} lang={lang} code={code} streaming={showCursor} />;
    }

    case 'blockMath': {
      const mathTok = tok as BlockMathToken;
      return <MathBlockView key={key} expr={mathTok.text} />;
    }

    case 'hr':
      return <hr key={key} className="md-hr" />;

    case 'heading': {
      const hTok = tok as Tokens.Heading;
      const content = renderInlineTokens(
        hTok.tokens as KeelMarkdownToken[],
        `${key}h`,
        cb,
        showCursor,
      );
      if (hTok.depth === 1) return <h1 key={key} className="md-h1">{content}</h1>;
      if (hTok.depth === 2) return <h2 key={key} className="md-h2">{content}</h2>;
      if (hTok.depth === 3) return <h3 key={key} className="md-h3">{content}</h3>;
      if (hTok.depth === 4) return <h4 key={key} className="md-h4">{content}</h4>;
      if (hTok.depth === 5) return <h5 key={key} className="md-h5">{content}</h5>;
      return <h6 key={key} className="md-h6">{content}</h6>;
    }

    case 'blockquote': {
      const qTok = tok as Tokens.Blockquote;
      return (
        <blockquote key={key} className="md-quote">
          {renderBlockTokens(
            (qTok.tokens ?? []) as KeelMarkdownToken[],
            `${key}q`,
            cb,
            showCursor,
          )}
        </blockquote>
      );
    }

    case 'table': {
      const tTok = tok as Tokens.Table;
      return (
        <MarkdownTableView
          key={key}
          token={tTok}
          keyPrefix={key}
          cb={cb}
          showCursor={showCursor}
        />
      );
    }

    case 'list': {
      const listTok = tok as Tokens.List;
      const ListTag = listTok.ordered ? 'ol' : 'ul';
      const startAttr =
        listTok.ordered && typeof listTok.start === 'number' && listTok.start !== 1
          ? listTok.start
          : undefined;

      return (
        <ListTag
          key={key}
          start={startAttr}
          className={`md-list ${listTok.ordered ? 'md-ol' : 'md-ul'}`}
        >
          {listTok.items.map((item, idx) => {
            const isLastItem = idx === listTok.items.length - 1;
            const itemTokens = (item.tokens ?? []) as KeelMarkdownToken[];
            const content = renderListItemTokens(
              itemTokens,
              `${key}li${idx}`,
              cb,
              showCursor && isLastItem,
            );
            return (
              <li
                key={`${key}-li-${idx}`}
                className={item.task ? 'md-li-task' : undefined}
              >
                {item.task ? (
                  <span className="md-task">
                    <span className={`md-task-box ${item.checked ? 'checked' : ''}`}>
                      {item.checked && <Check size={10} strokeWidth={2} />}
                    </span>
                    <span className="md-task-body">{content}</span>
                  </span>
                ) : (
                  content
                )}
              </li>
            );
          })}
        </ListTag>
      );
    }

    case 'paragraph': {
      const pTok = tok as Tokens.Paragraph;
      return (
        <p key={key} className="md-p">
          {renderInlineTokens(pTok.tokens as KeelMarkdownToken[], `${key}p`, cb, showCursor)}
        </p>
      );
    }

    case 'text': {
      const txtTok = tok as Tokens.Text;
      return (
        <p key={key} className="md-p">
          {txtTok.tokens && txtTok.tokens.length > 0
            ? renderInlineTokens(txtTok.tokens as KeelMarkdownToken[], `${key}tx`, cb, showCursor)
            : renderPlainTextSegment(txtTok.text, `${key}tx`, showCursor)}
        </p>
      );
    }

    case 'html': {
      const htmlTok = tok as Tokens.HTML;
      const trimmed = htmlTok.raw.trim();
      if (!trimmed) return null;
      return (
        <p key={key} className="md-p">
          {showCursor ? renderStreamingFadeText(trimmed, `${key}html`) : trimmed}
        </p>
      );
    }

    default: {
      if ('raw' in tok && typeof tok.raw === 'string' && tok.raw.trim()) {
        return (
          <p key={key} className="md-p">
            {showCursor ? renderStreamingFadeText(tok.raw, `${key}raw`) : tok.raw}
          </p>
        );
      }
      return null;
    }
  }
}

/**
 * Inside a list item (`<li>`), render tight inline text directly without extra wrapper
 * gaps while still rendering nested code blocks, sub-lists, blockquotes, and tables cleanly!
 */
function renderListItemTokens(
  tokens: readonly KeelMarkdownToken[],
  keyPrefix: string,
  cb: RenderCallbacks,
  showCursorOnLast: boolean,
): React.ReactNode {
  const visible = tokens.filter((t) => t.type !== 'space');
  if (visible.length === 0) {
    return null;
  }

  return visible.map((tok, idx) => {
    const isLast = idx === visible.length - 1;
    const key = `${keyPrefix}-${idx}`;
    const animateThis = showCursorOnLast && isLast;
    if (tok.type === 'text') {
      const txtTok = tok as Tokens.Text;
      const inner =
        txtTok.tokens && txtTok.tokens.length > 0
          ? renderInlineTokens(txtTok.tokens as KeelMarkdownToken[], `${key}t`, cb, animateThis)
          : renderPlainTextSegment(txtTok.text, `${key}t`, animateThis);
      if (visible.length === 1) {
        return <React.Fragment key={key}>{inner}</React.Fragment>;
      }
      return (
        <div key={key} className="md-li-text">
          {inner}
        </div>
      );
    }
    return renderBlockToken(tok, key, cb, animateThis);
  });
}

/* ============================================================================
   5. Memoized Markdown Block & Exported MarkdownContent
   ============================================================================ */

const MarkdownBlock = React.memo(
  function MarkdownBlock({
    token,
    blockIdx,
    showCursor,
    onOpenFile,
    onOpenUrl,
    onOpenTodo,
  }: {
    token: KeelMarkdownToken;
    blockIdx: number;
    showCursor?: boolean;
    onOpenFile?: (localPath: string) => void;
    onOpenUrl?: (url: string) => void;
    onOpenTodo?: (todoRef: string) => void;
  }) {
    return (
      <>
        {renderBlockToken(
          token,
          `b${blockIdx}`,
          { onOpenFile, onOpenUrl, onOpenTodo },
          Boolean(showCursor),
        )}
      </>
    );
  },
  (prev, next) =>
    prev.token.type === next.token.type &&
    prev.token.raw === next.token.raw &&
    prev.showCursor === next.showCursor &&
    prev.onOpenFile === next.onOpenFile &&
    prev.onOpenUrl === next.onOpenUrl &&
    prev.onOpenTodo === next.onOpenTodo,
);

export interface MarkdownContentProps {
  text: string;
  streaming?: boolean;
  className?: string;
  onOpenFile?: (localPath: string) => void;
  /** Optional handler to open http(s):// links in the system browser */
  onOpenUrl?: (url: string) => void;
  /** Optional handler to open `keel://todo/<ref>` inline links in the RightStage Todo tab */
  onOpenTodo?: (todoRef: string) => void;
}

export const MarkdownContent = React.memo(function MarkdownContent({
  text,
  streaming = false,
  className,
  onOpenFile,
  onOpenUrl,
  onOpenTodo,
}: MarkdownContentProps) {
  const tokens = useMemo(
    () => lexKeelMarkdown(text, streaming),
    [text, streaming],
  );

  if (tokens.length === 0) {
    return null;
  }

  return (
    <div
      className={['md-content', streaming ? 'is-streaming' : '', className ?? '']
        .filter(Boolean)
        .join(' ')}
    >
      {tokens.map((token, idx) => (
        <MarkdownBlock
          key={`${idx}-${token.type}`}
          token={token}
          blockIdx={idx}
          showCursor={streaming && idx === tokens.length - 1}
          onOpenFile={onOpenFile}
          onOpenUrl={onOpenUrl}
          onOpenTodo={onOpenTodo}
        />
      ))}
    </div>
  );
});
