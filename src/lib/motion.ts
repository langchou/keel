import type { Transition } from 'motion/react';

/** ~140ms: segmented controls, stage tabs, diff file pills, command palette active row */
export const SPRING_SNAPPY: Transition = {
  type: 'spring',
  stiffness: 520,
  damping: 38,
  mass: 0.7,
};

/** ~190ms: sidebar/stage transitions, project tree, activity steps, composer trays */
export const SPRING_SMOOTH: Transition = {
  type: 'spring',
  stiffness: 380,
  damping: 34,
  mass: 0.85,
};

/** ~160ms: anchored popovers, context menus, modal cards */
export const SPRING_POPOVER: Transition = {
  type: 'spring',
  stiffness: 460,
  damping: 32,
  mass: 0.75,
};

/** ~200ms: TitleBar centered DecisionCapsule entrance & multi-item expansion */
export const SPRING_CAPSULE: Transition = {
  type: 'spring',
  stiffness: 420,
  damping: 30,
  mass: 0.8,
};

/** Crisp 110ms exit for popovers, menus and modal dismissals */
export const FAST_EXIT: Transition = {
  duration: 0.11,
  ease: [0.2, 0, 0, 1],
};

/** One-shot subtle entrance for newly appended non-streaming messages */
export const NEW_MSG_ENTER: Transition = {
  duration: 0.14,
  ease: [0.19, 1, 0.22, 1],
};

/** ~180ms: workspace main view transitions (Chat / Bots / Mesh / Extensions / Settings) */
export const VIEW_TRANSITION: Transition = {
  duration: 0.18,
  ease: [0.16, 1, 0.3, 1],
};

/** ~150ms: crisp thread header / tab content crossfade */
export const THREAD_TRANSITION: Transition = {
  duration: 0.15,
  ease: [0.16, 1, 0.3, 1],
};

/** Snappy spring for state-glyph morphs (running -> done, copy -> check, badge pop) */
export const STATUS_SWAP: Transition = {
  type: 'spring',
  stiffness: 560,
  damping: 34,
  mass: 0.65,
};

/** Capped sibling stagger helper (35ms step, max 140ms) for short static lists */
export function cappedStaggerDelay(index: number, stepSec = 0.035, maxSec = 0.14): number {
  return Math.min(Math.max(0, index) * stepSec, maxSec);
}

export const STAGE_WIDTH_STORAGE_KEY = 'keel.layout.stageWidth';
export const SIDEBAR_WIDTH_STORAGE_KEY = 'keel.layout.sidebarWidth';
