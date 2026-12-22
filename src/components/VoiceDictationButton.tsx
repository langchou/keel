import React, { useCallback, useEffect, useRef, useState } from 'react';
import { AnimatePresence, m } from 'motion/react';
import { CircleAlert, Mic, MicOff } from 'kubai-icons-react/line';
import { FAST_EXIT, SPRING_POPOVER } from '../lib/motion';
import '../styles/composer-chat-orca.css';

/* ============================================================================
   Standard Web Speech API Minimal Ambient Types (Safe across all TS DOM libs)
   ============================================================================ */

interface SpeechRecognitionAlternativeLike {
  readonly transcript: string;
  readonly confidence: number;
}

interface SpeechRecognitionResultLike {
  readonly isFinal: boolean;
  readonly length: number;
  [index: number]: SpeechRecognitionAlternativeLike;
}

interface SpeechRecognitionResultListLike {
  readonly length: number;
  [index: number]: SpeechRecognitionResultLike;
}

interface SpeechRecognitionEventLike {
  readonly resultIndex: number;
  readonly results: SpeechRecognitionResultListLike;
}

interface SpeechRecognitionErrorEventLike {
  readonly error: string;
  readonly message?: string;
}

interface SpeechRecognitionInstance {
  lang: string;
  continuous: boolean;
  interimResults: boolean;
  maxAlternatives: number;
  onstart: (() => void) | null;
  onend: (() => void) | null;
  onresult: ((event: SpeechRecognitionEventLike) => void) | null;
  onerror: ((event: SpeechRecognitionErrorEventLike) => void) | null;
  start: () => void;
  stop: () => void;
  abort: () => void;
}

type SpeechRecognitionConstructor = new () => SpeechRecognitionInstance;

function getSpeechRecognitionCtor(): SpeechRecognitionConstructor | null {
  if (typeof window === 'undefined') return null;
  const win = window as unknown as {
    SpeechRecognition?: SpeechRecognitionConstructor;
    webkitSpeechRecognition?: SpeechRecognitionConstructor;
  };
  return win.SpeechRecognition ?? win.webkitSpeechRecognition ?? null;
}

export function isWebSpeechSupported(): boolean {
  return getSpeechRecognitionCtor() !== null;
}

function mapSpeechErrorToMessage(errorCode: string): string | null {
  switch (errorCode) {
    case 'not-allowed':
    case 'service-not-allowed':
      return '未获得麦克风或语音识别权限，请在系统设置中允许访问麦克风。';
    case 'audio-capture':
      return '未检测到可用麦克风设备，请检查音频输入设置。';
    case 'network':
      return '语音识别服务连接不可用，请检查网络或改用系统听写快捷键。';
    case 'no-speech':
      return '未检测到语音输入，已自动结束听写。';
    case 'language-not-supported':
      return '当前语音识别引擎暂不支持所选语言。';
    case 'aborted':
      return null;
    default:
      return `语音听写未能启动（${errorCode}），可改用系统听写快捷键。`;
  }
}

const UNSUPPORTED_MESSAGE =
  '当前 WebView 暂不支持 Web Speech 语音听写，可使用系统听写（macOS 连按 Fn / Win+H）。';

const HOLD_THRESHOLD_MS = 240;

/* ============================================================================
   VoiceDictationButton Component
   ============================================================================ */

export interface VoiceDictationButtonProps {
  /** Called with recognized text (`isFinal = false` for live interim, `true` for committed phrase) */
  onTranscript: (text: string, isFinal: boolean) => void;
  /** BCP-47 speech recognition locale (default `'zh-CN'`) */
  lang?: string;
  /**
   * Interaction mode:
   * - `'hybrid'` (default): tap to toggle ON/OFF, press-and-hold (>=240ms) for push-to-talk
   * - `'toggle'`: click toggles listening ON/OFF
   * - `'hold'`: push-to-talk only (press to speak, release to stop)
   */
  mode?: 'hybrid' | 'toggle' | 'hold';
  disabled?: boolean;
  /** Optional app-level toast notifier */
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
  /** Optional state change callback */
  onListeningChange?: (listening: boolean) => void;
  /** Render self-contained inline fallback toast bubble on unsupported WebView / error (default true) */
  showLocalToast?: boolean;
  className?: string;
}

export function VoiceDictationButton({
  onTranscript,
  lang = 'zh-CN',
  mode = 'hybrid',
  disabled = false,
  onNotify,
  onListeningChange,
  showLocalToast = true,
  className,
}: VoiceDictationButtonProps) {
  const [listening, setListening] = useState(false);
  const [holdActive, setHoldActive] = useState(false);
  const [interimText, setInterimText] = useState('');
  const [localToast, setLocalToast] = useState<string | null>(null);

  const supported = isWebSpeechSupported();

  const recognitionRef = useRef<SpeechRecognitionInstance | null>(null);
  const listeningRef = useRef(false);
  const holdTimerRef = useRef<number | null>(null);
  const holdTriggeredRef = useRef(false);
  const pointerHandledClickRef = useRef(false);
  const toastTimerRef = useRef<number | null>(null);

  const onTranscriptRef = useRef(onTranscript);
  onTranscriptRef.current = onTranscript;
  const onNotifyRef = useRef(onNotify);
  onNotifyRef.current = onNotify;
  const onListeningChangeRef = useRef(onListeningChange);
  onListeningChangeRef.current = onListeningChange;

  const showToast = useCallback(
    (msg: string) => {
      onNotifyRef.current?.(msg, 'amber');
      if (!showLocalToast) return;
      setLocalToast(msg);
      if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
      toastTimerRef.current = window.setTimeout(() => {
        setLocalToast(null);
        toastTimerRef.current = null;
      }, 3600);
    },
    [showLocalToast],
  );

  const clearHoldTimer = useCallback(() => {
    if (holdTimerRef.current !== null) {
      window.clearTimeout(holdTimerRef.current);
      holdTimerRef.current = null;
    }
  }, []);

  const stopListening = useCallback(() => {
    clearHoldTimer();
    holdTriggeredRef.current = false;
    setHoldActive(false);
    const rec = recognitionRef.current;
    if (rec) {
      try {
        rec.stop();
      } catch {
        try {
          rec.abort();
        } catch {
          // ignore cleanup failure
        }
      }
    }
  }, [clearHoldTimer]);

  const startListening = useCallback(
    (asHold: boolean) => {
      if (disabled) return;
      const Ctor = getSpeechRecognitionCtor();
      if (!Ctor) {
        showToast(UNSUPPORTED_MESSAGE);
        return;
      }

      // If already listening, avoid starting a duplicate session
      if (listeningRef.current) return;

      setLocalToast(null);
      setInterimText('');
      setHoldActive(asHold);

      try {
        const rec = new Ctor();
        rec.lang = lang;
        rec.continuous = true;
        rec.interimResults = true;
        rec.maxAlternatives = 1;

        rec.onstart = () => {
          listeningRef.current = true;
          setListening(true);
          onListeningChangeRef.current?.(true);
        };

        rec.onresult = (event: SpeechRecognitionEventLike) => {
          let finalChunk = '';
          let interimChunk = '';
          for (let i = event.resultIndex; i < event.results.length; i += 1) {
            const res = event.results[i];
            const transcript = res?.[0]?.transcript ?? '';
            if (!transcript) continue;
            if (res.isFinal) {
              finalChunk += transcript;
            } else {
              interimChunk += transcript;
            }
          }

          if (finalChunk) {
            setInterimText('');
            onTranscriptRef.current(finalChunk, true);
          }
          if (interimChunk) {
            setInterimText(interimChunk);
            onTranscriptRef.current(interimChunk, false);
          } else if (!finalChunk) {
            setInterimText('');
          }
        };

        rec.onerror = (event: SpeechRecognitionErrorEventLike) => {
          const msg = mapSpeechErrorToMessage(event.error);
          if (msg) {
            showToast(msg);
          }
          listeningRef.current = false;
          setListening(false);
          setHoldActive(false);
          setInterimText('');
          onListeningChangeRef.current?.(false);
        };

        rec.onend = () => {
          recognitionRef.current = null;
          if (listeningRef.current) {
            listeningRef.current = false;
            setListening(false);
            setHoldActive(false);
            setInterimText('');
            onListeningChangeRef.current?.(false);
          }
        };

        recognitionRef.current = rec;
        rec.start();
      } catch {
        recognitionRef.current = null;
        listeningRef.current = false;
        setListening(false);
        setHoldActive(false);
        showToast(UNSUPPORTED_MESSAGE);
      }
    },
    [disabled, lang, showToast],
  );

  // Cleanup on unmount
  useEffect(() => {
    return () => {
      clearHoldTimer();
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
      }
      const rec = recognitionRef.current;
      if (rec) {
        rec.onstart = null;
        rec.onresult = null;
        rec.onerror = null;
        rec.onend = null;
        try {
          rec.abort();
        } catch {
          // ignore
        }
        recognitionRef.current = null;
      }
    };
  }, [clearHoldTimer]);

  // Stop active listening if button becomes disabled
  useEffect(() => {
    if (disabled && listeningRef.current) {
      stopListening();
    }
  }, [disabled, stopListening]);

  const handlePointerDown = (e: React.PointerEvent<HTMLButtonElement>) => {
    if (disabled || e.button !== 0) return;
    pointerHandledClickRef.current = true;

    if (!supported) {
      showToast(UNSUPPORTED_MESSAGE);
      return;
    }

    if (mode === 'hold') {
      holdTriggeredRef.current = true;
      startListening(true);
      return;
    }

    if (mode === 'toggle') {
      if (listeningRef.current) {
        stopListening();
      } else {
        startListening(false);
      }
      return;
    }

    // Hybrid mode: tap toggles, hold (>=240ms) activates push-to-talk
    if (listeningRef.current) {
      holdTriggeredRef.current = false;
      stopListening();
      return;
    }

    holdTriggeredRef.current = false;
    clearHoldTimer();
    holdTimerRef.current = window.setTimeout(() => {
      holdTimerRef.current = null;
      holdTriggeredRef.current = true;
      startListening(true);
    }, HOLD_THRESHOLD_MS);
  };

  const handlePointerUp = () => {
    if (disabled) return;
    if (mode === 'hold') {
      if (listeningRef.current) stopListening();
      return;
    }
    if (mode === 'hybrid') {
      if (holdTimerRef.current !== null) {
        // Released quickly -> treat as toggle click
        clearHoldTimer();
        startListening(false);
      } else if (holdTriggeredRef.current && listeningRef.current) {
        // Released after push-to-talk hold -> stop listening
        stopListening();
      }
    }
  };

  const handlePointerCancel = () => {
    clearHoldTimer();
    if (holdTriggeredRef.current && listeningRef.current) {
      stopListening();
    }
  };

  const handleClick = () => {
    // Pointer interactions are already handled via pointerdown/pointerup;
    // keep `onClick` for keyboard (Enter/Space) activation & accessibility tools.
    if (pointerHandledClickRef.current) {
      pointerHandledClickRef.current = false;
      return;
    }
    if (disabled) return;
    if (!supported) {
      showToast(UNSUPPORTED_MESSAGE);
      return;
    }
    if (listeningRef.current) {
      stopListening();
    } else {
      startListening(false);
    }
  };

  const tooltip = !supported
    ? '当前环境暂不支持语音听写（点击查看说明）'
    : listening
    ? holdActive
      ? '松开结束语音听写'
      : '正在听写… 点击结束'
    : mode === 'hold'
    ? `按住说话听写（${lang}）`
    : mode === 'toggle'
    ? `点击开始语音听写（${lang}）`
    : `语音听写（${lang} · 点击开关或长按说话）`;

  return (
    <div className={className ? `voice-btn-wrap ${className}` : 'voice-btn-wrap'}>
      <button
        type="button"
        className={[
          'voice-btn',
          listening ? 'recording' : '',
          !supported ? 'unsupported' : '',
        ]
          .filter(Boolean)
          .join(' ')}
        disabled={disabled}
        aria-label={listening ? '结束语音听写' : '开始语音听写'}
        aria-pressed={listening}
        title={tooltip}
        onPointerDown={handlePointerDown}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerCancel}
        onPointerLeave={() => {
          if (holdTriggeredRef.current && listeningRef.current) {
            stopListening();
          }
        }}
        onClick={handleClick}
      >
        {supported ? (
          <Mic size={15} strokeWidth={1.65} trigger="none" />
        ) : (
          <MicOff size={15} strokeWidth={1.65} trigger="none" />
        )}
      </button>

      {/* Live Recording Status & Interim Preview Pill */}
      <AnimatePresence>
        {listening && (
          <m.div
            className="voice-live-pill"
            role="status"
            aria-live="polite"
            initial={{ opacity: 0, y: 6, scale: 0.96 }}
            animate={{ opacity: 1, y: 0, scale: 1, transition: SPRING_POPOVER }}
            exit={{ opacity: 0, y: 4, scale: 0.96, transition: FAST_EXIT }}
          >
            <span className="voice-wave" aria-hidden="true">
              <span />
              <span />
              <span />
              <span />
            </span>
            <span className="voice-live-copy">
              <span className="voice-live-text">
                {interimText.trim() || '正在聆听…'}
              </span>
              <span className="voice-live-hint">
                {holdActive ? '松开结束听写' : '再次点击结束'} · {lang}
              </span>
            </span>
          </m.div>
        )}
      </AnimatePresence>

      {/* Graceful Unsupported / Permission Error Toast */}
      <AnimatePresence>
        {!listening && localToast && (
          <m.div
            className="voice-toast"
            role="alert"
            initial={{ opacity: 0, y: 6, scale: 0.96 }}
            animate={{ opacity: 1, y: 0, scale: 1, transition: SPRING_POPOVER }}
            exit={{ opacity: 0, y: 4, scale: 0.96, transition: FAST_EXIT }}
          >
            <span className="voice-toast-icon" aria-hidden="true">
              <CircleAlert size={14} strokeWidth={1.7} trigger="none" />
            </span>
            <span>{localToast}</span>
          </m.div>
        )}
      </AnimatePresence>
    </div>
  );
}
