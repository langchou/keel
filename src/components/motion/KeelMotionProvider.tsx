import React from 'react';
import { LazyMotion, MotionConfig } from 'motion/react';

const loadMotionFeatures = () => import('./motionFeatures').then((mod) => mod.default);

export interface KeelMotionProviderProps {
  children: React.ReactNode;
}

export function KeelMotionProvider({ children }: KeelMotionProviderProps) {
  return (
    <MotionConfig reducedMotion="user">
      <LazyMotion features={loadMotionFeatures} strict>
        {children}
      </LazyMotion>
    </MotionConfig>
  );
}
