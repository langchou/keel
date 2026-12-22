import React, { memo } from 'react';
import { Check } from 'kubai-icons-react/line';
import type { BotModelChoice } from '../data/botTemplates';
import type { EngineId } from '../types/ipc';
import { ModelLogo } from './VendorLogo';

interface BotModelRowProps {
  choice: BotModelChoice;
  active: boolean;
  engine: EngineId;
  onSelect: (modelId: string | null) => void;
}

const BotModelRow = memo(function BotModelRow({
  choice,
  active,
  engine,
  onSelect,
}: BotModelRowProps) {
  return (
    <button
      type="button"
      role="option"
      aria-selected={active}
      className={`bots-popover-row ${active ? 'active' : ''}`}
      onClick={() => onSelect(choice.value)}
    >
      <span className="bots-popover-row-main">
        <ModelLogo modelId={choice.value} modelName={choice.name} engine={engine} size={13} />
        <span className="bots-popover-row-copy">
          <span className="bots-popover-row-title">{choice.name}</span>
          {choice.name !== choice.value && (
            <span className="bots-popover-row-sub mono">{choice.value}</span>
          )}
        </span>
      </span>
      {active && <Check size={13} strokeWidth={1.8} color="var(--accent-signal)" trigger="none" />}
    </button>
  );
});

export interface BotModelListProps {
  choices: readonly BotModelChoice[];
  showDefaultOption: boolean;
  selectedModelId: string;
  engine: EngineId;
  emptyQuery: string;
  className?: string;
  emptyContainerClassName?: string;
  onSelect: (modelId: string | null) => void;
  onClearSearch: () => void;
}

export const BotModelList = memo(function BotModelList({
  choices,
  showDefaultOption,
  selectedModelId,
  engine,
  emptyQuery,
  className = 'bots-popover-list',
  emptyContainerClassName,
  onSelect,
  onClearSearch,
}: BotModelListProps) {
  const normalizedSelected = selectedModelId.trim();

  if (!showDefaultOption && choices.length === 0) {
    return (
      <div
        className={
          emptyContainerClassName
            ? `bots-popover-empty ${emptyContainerClassName}`
            : 'bots-popover-empty'
        }
        role="status"
      >
        <span>未找到匹配「{emptyQuery.trim()}」的模型</span>
        <button type="button" className="link-btn" onClick={onClearSearch}>
          清空搜索
        </button>
      </div>
    );
  }

  return (
    <div className={className} role="listbox" aria-label="选择模型">
      {showDefaultOption && (
        <button
          type="button"
          role="option"
          aria-selected={!normalizedSelected}
          className={`bots-popover-row ${!normalizedSelected ? 'active' : ''}`}
          onClick={() => onSelect(null)}
        >
          <span className="bots-popover-row-title">沿用主机默认模型</span>
          {!normalizedSelected && (
            <Check size={13} strokeWidth={1.8} color="var(--accent-signal)" trigger="none" />
          )}
        </button>
      )}
      {choices.map((choice) => (
        <BotModelRow
          key={choice.value}
          choice={choice}
          active={normalizedSelected === choice.value}
          engine={engine}
          onSelect={onSelect}
        />
      ))}
    </div>
  );
});
