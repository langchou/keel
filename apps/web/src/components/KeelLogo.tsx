import antigravityColorLogo from '@lobehub/icons-static-svg/icons/antigravity-color.svg';
import claudeCodeColorLogo from '@lobehub/icons-static-svg/icons/claudecode-color.svg';
import geminiCliColorLogo from '@lobehub/icons-static-svg/icons/geminicli-color.svg';
import gooseMonoLogo from '@lobehub/icons-static-svg/icons/goose.svg';
import openaiMonoLogo from '@lobehub/icons-static-svg/icons/openai.svg';
import opencodeMonoLogo from '@lobehub/icons-static-svg/icons/opencode.svg';

/**
 * Sculpted geometric K keel brand mark matching Keel Desktop's anodized obsidian macOS/iOS app icon.
 */
export function KeelLogo({ size = 24 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      aria-label="Keel"
      role="img"
      style={{ display: 'block', flexShrink: 0 }}
    >
      <rect x="0" y="0" width="24" height="24" rx="6" fill="var(--brand-plate)" />
      {/* Sculpted vertical keel spine */}
      <path d="M6.6 5.4H9.5V18.6H6.6V5.4Z" fill="var(--brand-glyph)" />
      {/* Upper swept blade */}
      <path d="M17.6 5.4H14.1L9.5 11.45L11.35 13.15L17.6 5.4Z" fill="var(--brand-glyph)" />
      {/* Lower beveled strut */}
      <path
        d="M11.65 11.85L17.8 18.6H14.25L9.9 13.55L11.65 11.85Z"
        fill="var(--brand-glyph)"
        fillOpacity="0.86"
      />
    </svg>
  );
}

/**
 * Authentic multi-color Google G emblem for official Google OAuth sign-in controls.
 */
export function GoogleLogo({ size = 18 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      style={{ display: 'block', flexShrink: 0 }}
    >
      <path
        d="M23 12.245c0-.905-.075-1.565-.236-2.25h-10.54v4.083h6.186c-.124 1.014-.797 2.542-2.294 3.569l-.021.136 3.332 2.53.23.022C21.779 18.417 23 15.593 23 12.245z"
        fill="#4285F4"
      />
      <path
        d="M12.225 23c3.03 0 5.574-.978 7.433-2.665l-3.542-2.688c-.948.648-2.22 1.1-3.891 1.1a6.745 6.745 0 01-6.386-4.572l-.132.011-3.465 2.628-.045.124C4.043 20.531 7.835 23 12.225 23z"
        fill="#34A853"
      />
      <path
        d="M5.84 14.175A6.65 6.65 0 015.463 12c0-.758.138-1.491.361-2.175l-.006-.147-3.508-2.67-.115.054A10.831 10.831 0 001 12c0 1.772.436 3.447 1.197 4.938l3.642-2.763z"
        fill="#FBBC05"
      />
      <path
        d="M12.225 5.253c2.108 0 3.529.892 4.34 1.638l3.167-3.031C17.787 2.088 15.255 1 12.225 1 7.834 1 4.043 3.469 2.197 7.062l3.63 2.763a6.77 6.77 0 016.398-4.572z"
        fill="#EB4335"
      />
    </svg>
  );
}

export type PreviewEngineId =
  | 'antigravity'
  | 'claudecode'
  | 'codex'
  | 'gemini'
  | 'opencode'
  | 'goose';

const COLOR_ENGINE_LOGOS: Partial<Record<PreviewEngineId, string>> = {
  antigravity: antigravityColorLogo,
  claudecode: claudeCodeColorLogo,
  gemini: geminiCliColorLogo,
};

const MONO_ENGINE_LOGOS: Partial<Record<PreviewEngineId, string>> = {
  codex: openaiMonoLogo,
  opencode: opencodeMonoLogo,
  goose: gooseMonoLogo,
};

/**
 * Official AI coding engine brand icon rendered from @lobehub/icons-static-svg.
 */
export function EngineBrandIcon({
  engine,
  size = 15,
  title,
}: {
  engine: PreviewEngineId;
  size?: number;
  title?: string;
}) {
  const colorSrc = COLOR_ENGINE_LOGOS[engine];
  if (colorSrc) {
    return (
      <img
        src={colorSrc}
        alt={title || engine}
        title={title}
        width={size}
        height={size}
        draggable={false}
        style={{
          width: size,
          height: size,
          display: 'block',
          objectFit: 'contain',
          flexShrink: 0,
        }}
      />
    );
  }
  const monoSrc = MONO_ENGINE_LOGOS[engine] || openaiMonoLogo;
  return (
    <span
      className="engine-mono-mask"
      role="img"
      aria-label={title || engine}
      title={title}
      style={{
        width: size,
        height: size,
        WebkitMaskImage: `url("${monoSrc}")`,
        maskImage: `url("${monoSrc}")`,
      }}
    />
  );
}
