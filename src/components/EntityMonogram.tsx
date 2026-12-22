import React, { useMemo } from 'react';
import { Check } from 'lucide-react';
import {
  computeEntityMonogramFontSize,
  deriveEntityMonogram,
  ENTITY_MONOGRAM_TONES,
  hashEntitySeed,
  resolveEntityTone,
  type EntityMonogramStatus,
  type EntityMonogramTone,
  type EntityMonogramVariant,
} from '../lib/entityMonogram';

export {
  computeEntityMonogramFontSize,
  deriveEntityMonogram,
  ENTITY_MONOGRAM_TONES,
  hashEntitySeed,
  resolveEntityTone,
  type EntityMonogramStatus,
  type EntityMonogramTone,
  type EntityMonogramVariant,
};

export interface EntityMonogramProps {
  /** Deterministic seed for engineering color tone (e.g. `bot.id || bot.name` or worker name). */
  seed: string;
  /** Human-readable handle or display name used to derive the 1-2 character monogram (e.g. `@chief`, `@dev-lead`). */
  label?: string | null;
  /** Square badge size in px. Defaults to 24. */
  size?: number;
  /** Supervisor Bot renders with high-contrast inverted surface. */
  isSupervisor?: boolean;
  /** Optional inline static `主管` micro-tag beside the badge. */
  showSupervisorTag?: boolean;
  /** Optional visual variant (`coordinator` for Swarm lead). */
  variant?: EntityMonogramVariant;
  /** Optional static semantic border status (zero animations). */
  status?: EntityMonogramStatus;
  /** Render a static corner completion checkmark when `status === 'done'`. */
  showDoneCheck?: boolean;
  className?: string;
  title?: string;
}

export interface EntityMonogramStackItem {
  id: string;
  seed: string;
  label?: string | null;
  isSupervisor?: boolean;
  variant?: EntityMonogramVariant;
  status?: EntityMonogramStatus;
  title?: string;
}

export interface EntityMonogramStackProps {
  items: ReadonlyArray<EntityMonogramStackItem>;
  size?: number;
  maxVisible?: number;
  className?: string;
}

/**
 * Zero-animation engineering monogram badge for Bots, Swarm members, and Subagents.
 * Aligned with `t3code` ProjectMonogram: `rounded-[25%]`, 13% tinted fill, 22% hairline inner border,
 * `var(--font-mono)` bold deterministic 1-2 character abbreviation, and inverted plate for Supervisor Bots.
 */
export const EntityMonogram = React.memo(function EntityMonogram({
  seed,
  label,
  size = 24,
  isSupervisor = false,
  showSupervisorTag = false,
  variant = 'default',
  status,
  showDoneCheck = false,
  className,
  title,
}: EntityMonogramProps) {
  const tone = useMemo(() => resolveEntityTone(seed), [seed]);
  const glyph = useMemo(() => deriveEntityMonogram(label, seed), [label, seed]);
  const glyphCount = Array.from(glyph).length;
  const fontSize = computeEntityMonogramFontSize(size, glyphCount);

  const badgeStyle = useMemo<React.CSSProperties>(
    () => ({
      width: size,
      height: size,
      fontSize,
    }),
    [size, fontSize],
  );

  const statusClass = status && status !== 'idle' ? `status-${status}` : '';
  const badge = (
    <span
      className={[
        'em-badge',
        isSupervisor ? 'is-supervisor' : '',
        variant === 'coordinator' ? 'is-coordinator' : '',
        statusClass,
        className ?? '',
      ]
        .filter(Boolean)
        .join(' ')}
      data-tone={isSupervisor ? 'supervisor' : tone}
      style={badgeStyle}
      title={title}
      aria-hidden={title ? undefined : true}
    >
      <span className="em-glyph">{glyph}</span>
      {showDoneCheck && status === 'done' && (
        <span className="em-done-badge" aria-hidden="true">
          <Check size={7} strokeWidth={2.8} />
        </span>
      )}
    </span>
  );

  if (!isSupervisor || !showSupervisorTag) {
    return badge;
  }

  return (
    <span className="em-group">
      {badge}
      <span className="em-supervisor-tag">主管</span>
    </span>
  );
});

/**
 * Overlapping stack of `<EntityMonogram />` badges using transparent radial-gradient cutouts
 * so adjacent badges stay crisp over any light, dark, or selected surface.
 */
export const EntityMonogramStack = React.memo(function EntityMonogramStack({
  items,
  size = 18,
  maxVisible = 4,
  className,
}: EntityMonogramStackProps) {
  const visible = useMemo(() => items.slice(0, maxVisible), [items, maxVisible]);
  const overflow = Math.max(0, items.length - visible.length);
  const overlap = Math.max(4, Math.round(size * 0.28));

  const stackStyle = useMemo<React.CSSProperties>(
    () =>
      ({
        '--em-stack-size': `${size}px`,
        '--em-stack-overlap': `${overlap}px`,
      }) as React.CSSProperties,
    [size, overlap],
  );

  if (visible.length === 0) return null;

  return (
    <span
      className={className ? `em-stack ${className}` : 'em-stack'}
      style={stackStyle}
      aria-hidden="true"
    >
      {visible.map((item, idx) => (
        <span
          key={item.id}
          className={idx < visible.length - 1 ? 'em-stack-item has-cutout' : 'em-stack-item'}
        >
          <EntityMonogram
            seed={item.seed}
            label={item.label}
            size={size}
            isSupervisor={item.isSupervisor}
            variant={item.variant}
            status={item.status}
            title={item.title}
          />
        </span>
      ))}
      {overflow > 0 && <span className="em-stack-overflow">+{overflow}</span>}
    </span>
  );
});
