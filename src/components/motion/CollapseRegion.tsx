import React from 'react';
import { AnimatePresence, m } from 'motion/react';
import { SPRING_SMOOTH } from '../../lib/motion';

export interface CollapseRegionProps {
  open: boolean;
  className?: string;
  children: React.ReactNode;
}

export function CollapseRegion({ open, className, children }: CollapseRegionProps) {
  return (
    <AnimatePresence initial={false}>
      {open && (
        <m.div
          className={className ? `collapse-region ${className}` : 'collapse-region'}
          initial={{ height: 0, opacity: 0 }}
          animate={{ height: 'auto', opacity: 1 }}
          exit={{ height: 0, opacity: 0 }}
          transition={SPRING_SMOOTH}
        >
          {children}
        </m.div>
      )}
    </AnimatePresence>
  );
}
