import React, { useInsertionEffect } from 'react';

export interface KeelEmptyStateAction {
  id: string;
  label: string;
  description?: string;
  icon?: React.ReactNode;
  primary?: boolean;
  disabled?: boolean;
  onClick: () => void;
}

export interface KeelEmptyStateProps {
  /** Primary static Lucide icon rendered inside the 36x36px stacked wireframe badge. */
  icon: React.ReactNode;
  /** Compact 14px title. */
  title: string;
  /** Secondary 12.5px explanation. */
  description?: React.ReactNode;
  /** Symmetrical 12px rounded quick-action tiles. */
  actions?: ReadonlyArray<KeelEmptyStateAction>;
  /** Compact variant for inline cards, search panels, or narrow rails. */
  compact?: boolean;
  /** Render inside a flat 12px hairline surface container (for inline empty shelves). */
  surface?: boolean;
  className?: string;
}

const STYLE_ATTR = 'data-keel-empty-state';

export const KEEL_EMPTY_STATE_CSS = `
@layer components {
  .keel-empty-state {
    width: 100%;
    max-width: 520px;
    margin: 0 auto;
    padding: 40px 24px;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 0;
    text-align: center;
  }

  .keel-empty-state.compact {
    padding: 20px 16px;
  }

  .keel-empty-state.surface {
    max-width: none;
    border-radius: var(--r-surface);
    border: 1px solid var(--line-soft);
    background: var(--surface-recessed);
  }

  .keel-empty-badge-stack {
    position: relative;
    width: 42px;
    height: 40px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .keel-empty-badge-back {
    position: absolute;
    width: 36px;
    height: 36px;
    border-radius: 10px;
    border: 1px solid var(--line-soft);
    background: var(--surface-recessed);
    transform: rotate(-8deg) translate(-4px, -1px);
    opacity: 0.78;
    pointer-events: none;
  }

  .keel-empty-badge-front {
    position: relative;
    z-index: 1;
    width: 36px;
    height: 36px;
    border-radius: 10px;
    border: 1px solid var(--line-mid);
    background: var(--surface-panel);
    color: var(--ink-secondary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  [data-theme="linear"] .keel-empty-badge-front,
  [data-theme="vesper"] .keel-empty-badge-front,
  [data-theme="flexoki"] .keel-empty-badge-front {
    background: var(--surface-elevated);
  }

  .keel-empty-title {
    margin: 14px 0 0;
    font-size: 14px;
    font-weight: var(--fw-semibold);
    line-height: 1.35;
    letter-spacing: -0.01em;
    color: var(--ink-primary);
  }

  .keel-empty-state.compact .keel-empty-title {
    margin-top: 10px;
  }

  .keel-empty-desc {
    margin: 6px 0 0;
    max-width: 420px;
    font-size: 12.5px;
    line-height: 1.55;
    color: var(--ink-muted);
  }

  .keel-empty-actions {
    margin-top: 18px;
    width: 100%;
    max-width: 440px;
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(176px, 100%), 1fr));
    gap: 8px;
  }

  .keel-empty-actions.single {
    grid-template-columns: minmax(0, 1fr);
    max-width: 240px;
  }

  .keel-empty-state.compact .keel-empty-actions {
    margin-top: 12px;
  }

  .keel-empty-tile {
    min-height: 44px;
    padding: 10px 12px;
    border-radius: var(--r-surface);
    border: 1px solid var(--line-soft);
    background: var(--surface-panel);
    color: var(--ink-primary);
    display: flex;
    align-items: center;
    gap: 9px;
    text-align: left;
    transition: border-color var(--dur-fast) var(--ease-fast),
      background var(--dur-fast) var(--ease-fast),
      opacity var(--dur-fast) var(--ease-fast);
  }

  [data-theme="linear"] .keel-empty-tile,
  [data-theme="vesper"] .keel-empty-tile,
  [data-theme="flexoki"] .keel-empty-tile {
    background: var(--surface-recessed);
  }

  .keel-empty-state.compact .keel-empty-tile {
    min-height: 36px;
    padding: 7px 10px;
  }

  .keel-empty-tile:hover:not(:disabled) {
    border-color: var(--line-strong);
    background: var(--hover);
  }

  .keel-empty-tile:focus-visible {
    outline: 2px solid var(--accent-ring);
    outline-offset: 1px;
  }

  .keel-empty-tile:disabled {
    opacity: 0.48;
    cursor: not-allowed;
  }

  .keel-empty-tile.primary {
    border-color: var(--ink-primary);
    background: var(--ink-primary);
    color: var(--on-ink);
  }

  .keel-empty-tile.primary:hover:not(:disabled) {
    opacity: 0.92;
    background: var(--ink-primary);
    border-color: var(--ink-primary);
  }

  .keel-empty-tile-icon {
    width: 24px;
    height: 24px;
    border-radius: var(--r-sm);
    border: 1px solid var(--line-soft);
    background: var(--surface-recessed);
    color: var(--ink-secondary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .keel-empty-tile.primary .keel-empty-tile-icon {
    border-color: color-mix(in srgb, var(--on-ink) 22%, transparent);
    background: color-mix(in srgb, var(--on-ink) 12%, transparent);
    color: var(--on-ink);
  }

  .keel-empty-tile-copy {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
    flex: 1;
  }

  .keel-empty-tile-label {
    font-size: 12.5px;
    font-weight: var(--fw-medium);
    line-height: 1.3;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .keel-empty-tile-desc {
    font-size: var(--t-meta);
    line-height: 1.35;
    color: var(--ink-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .keel-empty-tile.primary .keel-empty-tile-desc {
    color: color-mix(in srgb, var(--on-ink) 74%, transparent);
  }
}
`;

let injectedStyleEl: HTMLStyleElement | null = null;

function ensureKeelEmptyStateStyles(): void {
  if (typeof document === 'undefined' || !document.head) return;
  if (injectedStyleEl?.isConnected) return;
  const existing = document.head.querySelector<HTMLStyleElement>(`style[${STYLE_ATTR}="1"]`);
  if (existing) {
    injectedStyleEl = existing;
    return;
  }
  const el = document.createElement('style');
  el.setAttribute(STYLE_ATTR, '1');
  el.textContent = KEEL_EMPTY_STATE_CSS;
  document.head.appendChild(el);
  injectedStyleEl = el;
}

export function KeelEmptyState({
  icon,
  title,
  description,
  actions,
  compact = false,
  surface = false,
  className = '',
}: KeelEmptyStateProps) {
  useInsertionEffect(() => {
    ensureKeelEmptyStateStyles();
  }, []);

  const visibleActions = actions && actions.length > 0 ? actions : null;

  return (
    <div
      className={`keel-empty-state${compact ? ' compact' : ''}${
        surface ? ' surface' : ''
      }${className ? ` ${className}` : ''}`}
    >
      <div className="keel-empty-badge-stack" aria-hidden="true">
        <span className="keel-empty-badge-back" />
        <span className="keel-empty-badge-front">{icon}</span>
      </div>
      <h3 className="keel-empty-title">{title}</h3>
      {description && <p className="keel-empty-desc">{description}</p>}
      {visibleActions && (
        <div
          className={`keel-empty-actions${visibleActions.length === 1 ? ' single' : ''}`}
        >
          {visibleActions.map((act) => (
            <button
              key={act.id}
              type="button"
              disabled={act.disabled}
              className={`keel-empty-tile${act.primary ? ' primary' : ''}`}
              onClick={act.onClick}
            >
              {act.icon && (
                <span className="keel-empty-tile-icon" aria-hidden="true">
                  {act.icon}
                </span>
              )}
              <span className="keel-empty-tile-copy">
                <span className="keel-empty-tile-label">{act.label}</span>
                {act.description && (
                  <span className="keel-empty-tile-desc">{act.description}</span>
                )}
              </span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
