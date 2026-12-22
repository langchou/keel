import React, { useEffect, useRef, useState } from 'react';
import { ChevronDown, MessageCircleQuestion } from 'kubai-icons-react/line';
import { AnimatePresence, m } from 'motion/react';
import { FAST_EXIT, SPRING_CAPSULE } from '../../lib/motion';

export interface DecisionCapsuleItem {
  id: string;
  slug: string;
  repoName: string;
  title?: string;
}

export interface DecisionCapsuleProps {
  sessions: DecisionCapsuleItem[];
  activeSessionId?: string | null;
  isChatView?: boolean;
  onJump: (sessionId: string) => void;
}

export function DecisionCapsule({
  sessions,
  activeSessionId,
  isChatView = true,
  onJump,
}: DecisionCapsuleProps) {
  const [menuOpen, setMenuOpen] = useState(false);
  const wrapRef = useRef<HTMLDivElement | null>(null);

  const visible =
    sessions.length > 0 &&
    !(sessions.length === 1 && sessions[0].id === activeSessionId && isChatView);

  const isMulti = sessions.length > 1;
  const single = sessions.length === 1 ? sessions[0] : null;

  useEffect(() => {
    if (!visible || !isMulti) {
      setMenuOpen(false);
    }
  }, [visible, isMulti]);

  useEffect(() => {
    if (!menuOpen) return;

    const onPointerDown = (e: PointerEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setMenuOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setMenuOpen(false);
      }
    };

    document.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('keydown', onKeyDown, true);
    };
  }, [menuOpen]);

  return (
    <AnimatePresence>
      {visible && (
        <m.div
          ref={wrapRef}
          className="dec-capsule-wrap"
          initial={{ opacity: 0, scale: 0.92, y: -4 }}
          animate={{ opacity: 1, scale: 1, y: 0, transition: SPRING_CAPSULE }}
          exit={{ opacity: 0, scale: 0.94, y: -4, transition: FAST_EXIT }}
          onMouseDown={(e) => e.stopPropagation()}
          onPointerDown={(e) => e.stopPropagation()}
          onDoubleClick={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            className={`dec-capsule ${menuOpen ? 'open' : ''}`}
            aria-expanded={isMulti ? menuOpen : undefined}
            aria-haspopup={isMulti ? 'menu' : undefined}
            onClick={(e) => {
              e.stopPropagation();
              if (single) {
                onJump(single.id);
              } else {
                setMenuOpen((v) => !v);
              }
            }}
          >
            <span className="dec-icon" aria-hidden="true">
              <MessageCircleQuestion size={14} strokeWidth={1.6} trigger="none" />
            </span>
            {single ? (
              <>
                <span className="dec-label">
                  {single.repoName} · {single.slug}
                </span>
                <span className="dec-cta">需要你决定</span>
              </>
            ) : (
              <>
                <span className="dec-label">{sessions.length} 个项目需要你决定</span>
                <span className="dec-chev" aria-hidden="true">
                  <ChevronDown size={13} strokeWidth={1.6} trigger="none" />
                </span>
              </>
            )}
          </button>

          <AnimatePresence>
            {menuOpen && isMulti && (
              <m.div
                role="menu"
                aria-label="待决定会话"
                className="dec-popover"
                initial={{ opacity: 0, scale: 0.95, y: -6 }}
                animate={{ opacity: 1, scale: 1, y: 0, transition: SPRING_CAPSULE }}
                exit={{ opacity: 0, scale: 0.96, y: -4, transition: FAST_EXIT }}
                onClick={(e) => e.stopPropagation()}
              >
                <div className="menu-head">
                  <span>待决定会话</span>
                  <span className="kbd">{sessions.length}</span>
                </div>
                {sessions.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    role="menuitem"
                    className="menu-row"
                    onClick={() => {
                      setMenuOpen(false);
                      onJump(item.id);
                    }}
                  >
                    <span className="dec-row-icon" aria-hidden="true">
                      <MessageCircleQuestion size={15} strokeWidth={1.6} trigger="none" />
                    </span>
                    <span className="menu-label">
                      <span className="menu-title">
                        {item.repoName} · {item.slug}
                      </span>
                      {item.title && <span className="menu-sub">{item.title}</span>}
                    </span>
                  </button>
                ))}
              </m.div>
            )}
          </AnimatePresence>
        </m.div>
      )}
    </AnimatePresence>
  );
}
