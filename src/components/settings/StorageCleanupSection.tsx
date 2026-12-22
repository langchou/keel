import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  ChevronDown,
  HardDrive,
  Plus,
  ShieldAlert,
  X,
} from 'kubai-icons-react/line';
import { ipc } from '../../lib/ipc';
import type { MeshStatusSnapshot } from '../../types/ipc';
import {
  matchesSearchQuery,
  useExtSettings,
  type WarmCacheTtl,
} from './extSettings';

export interface StorageCleanupSectionProps {
  searchQuery?: string;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

const HARD_BLOCKED_SHADOW_WIP_PATTERNS: ReadonlyArray<string> = [
  '.env*',
  '*.key',
  '*.pem',
  'id_ed25519*',
  'credentials.json',
  '> 5 MiB',
];

const BUDGET_PRESETS = [4, 8, 16, 32, 64] as const;

export function StorageCleanupSection({ searchQuery = '', onNotify }: StorageCleanupSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [mesh, setMesh] = useState<MeshStatusSnapshot | null>(null);
  const [budgetDraftGb, setBudgetDraftGb] = useState<number>(8);
  const [committedBudgetGb, setCommittedBudgetGb] = useState<number>(8);
  const [savingBudget, setSavingBudget] = useState(false);
  const [extraPatternDraft, setExtraPatternDraft] = useState('');
  const committedRef = useRef(8);

  const loadMesh = useCallback(async () => {
    try {
      const snap = await ipc.meshGetStatus();
      setMesh(snap);
      const val = Math.max(2, Math.min(64, Math.round(snap.inboundPolicy.ephemeralDiskBudgetGb || 8)));
      setBudgetDraftGb(val);
      setCommittedBudgetGb(val);
      committedRef.current = val;
    } catch {
      // ignore in restricted env
    }
  }, []);

  useEffect(() => {
    void loadMesh();
  }, [loadMesh]);

  // Drag-commit / blur-commit: NEVER fires IPC or toast mid-drag!
  const commitBudget = useCallback(
    async (targetGb: number) => {
      const clamped = Math.max(2, Math.min(64, Math.round(targetGb)));
      if (clamped === committedRef.current || !mesh) return;
      setSavingBudget(true);
      try {
        const saved = await ipc.meshUpdateInboundPolicy({
          ...mesh.inboundPolicy,
          ephemeralDiskBudgetGb: clamped,
        });
        committedRef.current = saved.ephemeralDiskBudgetGb;
        setCommittedBudgetGb(saved.ephemeralDiskBudgetGb);
        setBudgetDraftGb(saved.ephemeralDiskBudgetGb);
        setMesh((prev) => (prev ? { ...prev, inboundPolicy: saved } : prev));
        onNotify?.(`借算 SSD 磁盘预算已设为 ${saved.ephemeralDiskBudgetGb} GB`, 'emerald');
      } catch (err) {
        setBudgetDraftGb(committedRef.current);
        onNotify?.(`更新磁盘预算失败：${String(err)}`, 'amber');
      } finally {
        setSavingBudget(false);
      }
    },
    [mesh, onNotify],
  );

  const setFreeFloor = (next: number) => {
    const clamped = Math.max(5, Math.min(50, Math.round(next)));
    updateExt({ hostFreeFloorGb: clamped });
  };

  const handleAddExcludePattern = (e: React.FormEvent) => {
    e.preventDefault();
    const cleaned = extraPatternDraft.trim();
    if (!cleaned) return;
    if (
      HARD_BLOCKED_SHADOW_WIP_PATTERNS.includes(cleaned) ||
      ext.extraShadowWipExcludes.includes(cleaned)
    ) {
      setExtraPatternDraft('');
      return;
    }
    updateExt({ extraShadowWipExcludes: [...ext.extraShadowWipExcludes, cleaned] });
    setExtraPatternDraft('');
    onNotify?.(`已追加忽略规则「${cleaned}」`, 'emerald');
  };

  const budgetMatch = matchesSearchQuery(
    searchQuery,
    '磁盘 预算 ssd budget gb floor 空间 底线 清理 cleanup ephemeral',
  );
  const cacheMatch = matchesSearchQuery(searchQuery, 'warm cache ttl bare mirror 缓存 保留 回收 gc');
  const wipMatch = matchesSearchQuery(
    searchQuery,
    'shadow wip .env key pem id_ed25519 credentials.json 5 mib 阻断 密钥 敏感文件',
  );

  const freeDiskGb = mesh?.selfCapabilities?.freeDiskGb ?? 142;

  return (
    <div className="ks-stack">
      {/* 1. Ephemeral Borrowed SSD Disk Budget */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">远程编译临时缓存上限</h3>
              <span className="ks-count-pill mono">本机剩余 ~{freeDiskGb} GB</span>
            </div>
            <p className="ks-section-sub">
              仅在另一台电脑调用本机帮忙编译代码时占用的临时缓存（平时占用为 0），超出上限自动清理
            </p>
          </div>
        </div>

        <div className={`ks-card ${budgetMatch ? 'search-match' : ''}`}>
          <div className="ks-row column">
            <div className="ks-slider-wrap">
              <div className="ks-slider-head">
                <div className="ks-row-title-line">
                  <HardDrive size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                  <span className="ks-row-label">临时缓存最大空间（2–64 GB）</span>
                </div>
                <span className="ks-slider-value">
                  {budgetDraftGb} GB
                  {savingBudget
                    ? ' · 保存中…'
                    : budgetDraftGb !== committedBudgetGb
                    ? ' · 松手保存'
                    : ''}
                </span>
              </div>

              <input
                type="range"
                className="ks-range"
                min={2}
                max={64}
                step={1}
                value={budgetDraftGb}
                aria-label="借算临时工作区 SSD 磁盘预算"
                onChange={(e) => setBudgetDraftGb(Number(e.target.value))}
                onPointerUp={() => void commitBudget(budgetDraftGb)}
                onBlur={() => void commitBudget(budgetDraftGb)}
                onKeyUp={(e) => {
                  if (
                    e.key === 'ArrowLeft' ||
                    e.key === 'ArrowRight' ||
                    e.key === 'ArrowUp' ||
                    e.key === 'ArrowDown' ||
                    e.key === 'Home' ||
                    e.key === 'End'
                  ) {
                    void commitBudget(budgetDraftGb);
                  }
                }}
              />

              <div className="ks-range-marks">
                <span>2 GB</span>
                <span>16 GB</span>
                <span>32 GB</span>
                <span>48 GB</span>
                <span>64 GB</span>
              </div>
            </div>

            <div className="ks-chip-list">
              {BUDGET_PRESETS.map((gb) => (
                <button
                  key={gb}
                  type="button"
                  className={`ks-search-chip mono ${budgetDraftGb === gb ? 'active' : ''}`}
                  disabled={savingBudget}
                  onClick={() => {
                    setBudgetDraftGb(gb);
                    void commitBudget(gb);
                  }}
                >
                  {gb} GB
                </button>
              ))}
            </div>
          </div>

          {/* Host free floor */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">宿主机可用空间安全底线</span>
              <span className="ks-row-desc">
                当本机 SSD 剩余空间低于此阈值时，自动拒绝新的借算检出并提前触发看门狗保护。
              </span>
            </div>
            <div className="ks-stepper" aria-label="宿主机可用空间底线">
              <button
                type="button"
                className="ks-stepper-btn"
                aria-label="降低底线"
                disabled={ext.hostFreeFloorGb <= 5}
                onClick={() => setFreeFloor(ext.hostFreeFloorGb - 5)}
              >
                −
              </button>
              <span className="ks-stepper-val">{ext.hostFreeFloorGb} GB</span>
              <button
                type="button"
                className="ks-stepper-btn"
                aria-label="提高底线"
                disabled={ext.hostFreeFloorGb >= 50}
                onClick={() => setFreeFloor(ext.hostFreeFloorGb + 5)}
              >
                +
              </button>
            </div>
          </div>
        </div>
      </section>

      {/* 2. Warm Cache TTL & Bare Mirror Retention */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">缓存回收与 Bare Mirror 保留</h3>
            <p className="ks-section-sub">控制借算构建缓存存活时长与本地 Bare 镜像仓库保留窗口</p>
          </div>
        </div>

        <div className={`ks-card ${cacheMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">Warm Cache 保留时长 (TTL)</span>
              <span className="ks-row-desc">
                借算任务结束后，隔离构建缓存（如 <code className="mono">CARGO_TARGET_DIR</code> / <code className="mono">DerivedData</code>）的自动清理策略。
              </span>
            </div>
            <div className="ks-segmented" role="radiogroup" aria-label="Warm Cache TTL">
              {(
                [
                  { id: 'ephemeral', label: '用完即焚' },
                  { id: '24h', label: '24h' },
                  { id: '72h', label: '72h' },
                ] as ReadonlyArray<{ id: WarmCacheTtl; label: string }>
              ).map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={ext.warmCacheTtl === opt.id}
                  className={`ks-seg-btn ${ext.warmCacheTtl === opt.id ? 'active' : ''}`}
                  onClick={() => {
                    updateExt({ warmCacheTtl: opt.id });
                    onNotify?.(`Warm Cache 策略已设为「${opt.label}」`, 'emerald');
                  }}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">Bare Mirror 镜像保留期限</span>
              <span className="ks-row-desc">
                仅保留压缩 Git 对象库（无工作树展开），大幅加速下次增量同步；超期未访问自动清理。
              </span>
            </div>
            <div className="ks-select-wrap">
              <select
                className="ks-native-select"
                aria-label="Bare Mirror 保留期限"
                value={ext.bareMirrorRetentionDays}
                onChange={(e) => {
                  updateExt({ bareMirrorRetentionDays: Number(e.target.value) });
                  onNotify?.('已更新 Bare Mirror 保留期限', 'emerald');
                }}
              >
                <option value={3}>3 天</option>
                <option value={7}>7 天</option>
                <option value={14}>14 天（推荐）</option>
                <option value={30}>30 天</option>
              </select>
              <span className="ks-native-select-chev" aria-hidden="true">
                <ChevronDown size={13} strokeWidth={1.6} trigger="none" />
              </span>
            </div>
          </div>
        </div>
      </section>

      {/* 3. Shadow WIP Hard-Blocked Secrets Preview */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">Shadow WIP 密钥与大文件硬阻断清单</h3>
              <span className="ks-count-pill ok">内核强制生效</span>
            </div>
            <p className="ks-section-sub">
              跨设备同步未提交改动（Shadow WIP）时，Rust 内核在打包前永久过滤以下敏感模式且不可关闭
            </p>
          </div>
        </div>

        <div className={`ks-card ${wipMatch ? 'search-match' : ''}`}>
          <div className="ks-row column">
            <div className="ks-callout warn">
              <ShieldAlert size={14} strokeWidth={1.7} className="ks-callout-icon" trigger="none" />
              <span>
                以下核心阻断规则写死于同步内核层，任何情况下均不会随未提交 WIP 离开本机：
              </span>
            </div>
            <div className="ks-chip-list">
              {HARD_BLOCKED_SHADOW_WIP_PATTERNS.map((pat) => (
                <span className="ks-chip mono danger" key={pat}>
                  {pat}
                </span>
              ))}
              {ext.extraShadowWipExcludes.map((pat) => (
                <span className="ks-chip mono" key={pat}>
                  <span>{pat}</span>
                  <button
                    type="button"
                    className="ks-chip-remove"
                    aria-label={`移除自定义忽略规则 ${pat}`}
                    onClick={() =>
                      updateExt({
                        extraShadowWipExcludes: ext.extraShadowWipExcludes.filter((p) => p !== pat),
                      })
                    }
                  >
                    <X size={11} strokeWidth={1.8} trigger="none" />
                  </button>
                </span>
              ))}
            </div>
          </div>

          <form className="ks-row column" onSubmit={handleAddExcludePattern}>
            <span className="ks-field-label">追加自定义忽略模式（Glob）</span>
            <div className="ks-inline-form">
              <input
                type="text"
                className="ks-input mono"
                value={extraPatternDraft}
                onChange={(e) => setExtraPatternDraft(e.target.value)}
                placeholder="例如 *.p12 / secrets/** / local.settings.json"
                aria-label="追加自定义 Shadow WIP 忽略规则"
              />
              <button
                type="submit"
                className="btn secondary sm"
                disabled={!extraPatternDraft.trim()}
              >
                <Plus size={13} strokeWidth={1.6} trigger="none" />
                <span>追加规则</span>
              </button>
            </div>
          </form>
        </div>
      </section>
    </div>
  );
}
