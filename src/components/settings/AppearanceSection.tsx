import React from 'react';
import { Check, Moon, Sun } from 'kubai-icons-react/line';
import { THEMES } from '../../data/seed';
import type { AppSettings, ThemeId } from '../../types/ipc';
import { matchesSearchQuery, useExtSettings } from './extSettings';

export interface AppearanceSectionProps {
  settings: AppSettings;
  searchQuery?: string;
  onUpdateSettings: (next: AppSettings, toastMsg?: string) => Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

export function AppearanceSection({
  settings,
  searchQuery = '',
  onUpdateSettings,
  onNotify,
}: AppearanceSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const activeTheme = THEMES.find((t) => t.id === settings.theme) ?? THEMES[0];
  const isLight = activeTheme.id === 'geist';

  const themeMatch = matchesSearchQuery(
    searchQuery,
    '主题 外观 theme appearance geist linear vesper flexoki 浅色 深色 light dark',
  );
  const densityMatch = matchesSearchQuery(
    searchQuery,
    '紧凑 密度 density 字体 font geist jetbrains mono 排版 渲染',
  );

  return (
    <div className="ks-stack">
      {/* 1. Theme Visual Cards */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">界面主题</h3>
              <span className="ks-count-pill">
                {isLight ? (
                  <Sun size={11} strokeWidth={1.6} trigger="none" />
                ) : (
                  <Moon size={11} strokeWidth={1.6} trigger="none" />
                )}
                <span>{activeTheme.name}</span>
              </span>
            </div>
            <p className="ks-section-sub">
              选择适合当前光线的桌面主题，立即同步应用于所有面板与侧栏
            </p>
          </div>
        </div>

        <div className={`ks-card ks-theme-card-wrap ${themeMatch ? 'search-match' : ''}`}>
          <div className="theme-grid theme-grid-2col" role="radiogroup" aria-label="界面主题">
            {THEMES.map((t) => {
              const active = settings.theme === t.id;
              const lightMode = t.id === 'geist';
              return (
                <button
                  key={t.id}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  className={`theme-preview-card theme-preview-card-lg ${active ? 'active' : ''}`}
                  onClick={() =>
                    void onUpdateSettings({ ...settings, theme: t.id as ThemeId }, `已切换至 ${t.name}`)
                  }
                >
                  <div className="theme-mini-canvas theme-mini-canvas-lg" style={{ background: t.canvasBg }}>
                    <div className="theme-mini-side">
                      <span className="theme-mini-line" style={{ width: '74%', background: t.inkColor }} />
                      <span className="theme-mini-line" style={{ width: '88%', background: t.inkColor }} />
                      <span className="theme-mini-line" style={{ width: '62%', background: t.inkColor }} />
                      <span className="theme-mini-line" style={{ width: '48%', background: t.inkColor, marginTop: 'auto' }} />
                    </div>
                    <div className="theme-mini-panel" style={{ background: t.panelBg }}>
                      <div className="theme-mini-panel-lines">
                        <span className="theme-mini-line" style={{ width: '58%', background: t.inkColor, opacity: 0.72 }} />
                        <span className="theme-mini-line" style={{ width: '82%', background: t.inkColor, opacity: 0.28 }} />
                      </div>
                      <div className="theme-mini-panel-foot">
                        <span className="theme-mini-accent" style={{ background: t.accentColor }} />
                        <span className="theme-mini-line" style={{ width: '28%', background: t.inkColor, opacity: 0.3 }} />
                      </div>
                    </div>
                  </div>

                  <div className="theme-preview-foot">
                    <div>
                      <div className="theme-preview-name">{t.name}</div>
                      <div className="theme-preview-sub">{t.sub}</div>
                    </div>
                    <div className="theme-preview-right">
                      <span className="ks-count-pill">{lightMode ? '浅色' : '深色'}</span>
                      {active && (
                        <span className="perm-mode-check" aria-hidden="true">
                          <Check size={12} strokeWidth={2} trigger="none" />
                        </span>
                      )}
                    </div>
                  </div>
                </button>
              );
            })}
          </div>
        </div>
      </section>

      {/* 2. Density & Typography */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">界面密度与字体渲染</h3>
            <p className="ks-section-sub">控制高密度分屏显示与内嵌字体栈</p>
          </div>
        </div>

        <div className={`ks-card ${densityMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">紧凑界面密度</span>
              <span className="ks-row-desc">
                适度收窄侧栏列表与卡片内边距，在小屏笔记本或分屏状态下同屏展示更多线程与 Diff。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.compactDensity}
              aria-label="紧凑界面密度"
              className={`ks-switch ${ext.compactDensity ? 'on' : ''}`}
              onClick={() => {
                const next = !ext.compactDensity;
                updateExt({ compactDensity: next });
                onNotify?.(next ? '已切换至紧凑界面密度' : '已恢复标准舒适密度', 'emerald');
              }}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">界面字体栈</span>
              <span className="ks-row-desc">本地内嵌字体资源，离线与低带宽环境零闪烁</span>
            </div>
            <span className="ks-count-pill mono">Geist</span>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">代码与等宽字体</span>
              <span className="ks-row-desc">用于 Diff、终端、日志时间戳与命令参数</span>
            </div>
            <span className="ks-count-pill mono">JetBrains Mono · tnum</span>
          </div>
        </div>
      </section>
    </div>
  );
}
