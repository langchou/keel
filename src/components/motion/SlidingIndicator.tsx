import React from 'react';
import { m } from 'motion/react';
import { SPRING_SNAPPY } from '../../lib/motion';

export interface SlidingIndicatorProps {
  layoutId: string;
  className?: string;
}

export function SlidingIndicator({ layoutId, className = 'slide-pill' }: SlidingIndicatorProps) {
  return (
    <m.span
      layoutId={layoutId}
      className={className}
      transition={SPRING_SNAPPY}
      aria-hidden="true"
    />
  );
}
