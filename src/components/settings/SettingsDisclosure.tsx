import React, { useEffect, useState } from 'react';
import { ChevronRight } from 'kubai-icons-react/line';
import { CollapseRegion } from '../motion/CollapseRegion';

export interface SettingsDisclosureProps {
  id?: string;
  title: string;
  subtitle?: string;
  badge?: React.ReactNode;
  actions?: React.ReactNode;
  defaultOpen?: boolean;
  /** Automatically opens when search matches or a deep-link routes to this section. */
  forceOpen?: boolean;
  highlighted?: boolean;
  children: React.ReactNode;
}

export function SettingsDisclosure({
  id,
  title,
  subtitle,
  badge,
  actions,
  defaultOpen = false,
  forceOpen = false,
  highlighted = false,
  children,
}: SettingsDisclosureProps) {
  const [open, setOpen] = useState(defaultOpen || forceOpen);

  useEffect(() => {
    if (forceOpen) {
      setOpen(true);
    }
  }, [forceOpen]);

  return (
    <section
      id={id}
      className={`ks-disclosure ${open ? 'open' : ''} ${highlighted ? 'search-match' : ''}`}
    >
      <div className="ks-disclosure-head">
        <button
          type="button"
          className="ks-disclosure-trigger"
          aria-expanded={open}
          onClick={() => setOpen((v) => !v)}
        >
          <span className={`ks-disclosure-chev ${open ? 'open' : ''}`} aria-hidden="true">
            <ChevronRight size={14} strokeWidth={1.7} trigger="none" />
          </span>
          <div className="ks-disclosure-copy">
            <div className="ks-disclosure-title-row">
              <span className="ks-disclosure-title">{title}</span>
              {badge}
            </div>
            {subtitle && <span className="ks-disclosure-sub">{subtitle}</span>}
          </div>
        </button>
        {actions && (
          <div className="ks-disclosure-actions" onClick={(e) => e.stopPropagation()}>
            {actions}
          </div>
        )}
      </div>

      <CollapseRegion open={open}>
        <div className="ks-disclosure-body">{children}</div>
      </CollapseRegion>
    </section>
  );
}
