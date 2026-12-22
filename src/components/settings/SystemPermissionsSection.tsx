import React from 'react';
import { SystemPermissionsCard } from '../SystemPermissionsCard';
import { matchesSearchQuery } from './extSettings';

export interface SystemPermissionsSectionProps {
  searchQuery?: string;
  onReopenOnboarding?: () => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

export function SystemPermissionsSection({
  searchQuery = '',
  onReopenOnboarding,
  onNotify,
}: SystemPermissionsSectionProps) {
  const permMatch = matchesSearchQuery(
    searchQuery,
    '权限 磁盘 完全磁盘访问 full disk access 屏幕录制 辅助功能 通知 系统权限 代理 proxy 引导 onboarding',
  );

  return (
    <div className="ks-stack">
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">系统权限与网络代理</h3>
            <p className="ks-section-sub">
              检查本机磁盘访问、系统通知、屏幕录制、辅助功能授权与系统代理自动继承状态
            </p>
          </div>
          {onReopenOnboarding && (
            <button type="button" className="btn secondary xs" onClick={onReopenOnboarding}>
              <span>重新运行引导</span>
            </button>
          )}
        </div>

        <div className={`ks-card ${permMatch ? 'search-match' : ''}`} style={{ padding: 12 }}>
          <SystemPermissionsCard compact onNotify={onNotify} />
        </div>
      </section>
    </div>
  );
}
