import React, { useEffect, useRef, useState } from 'react';
import { CheckIcon, ChevronDownIcon } from './Icons';

export interface TahoeSelectOption {
  value: string;
  label: string;
  badge?: string;
  description?: string;
  disabled?: boolean;
}

export interface TahoeSelectProps {
  value: string;
  options: TahoeSelectOption[];
  placeholder?: string;
  ariaLabel?: string;
  disabled?: boolean;
  size?: 'sm' | 'md';
  align?: 'left' | 'right';
  className?: string;
  onChange: (value: string) => void;
}

/**
 * Dimo Tahoe native-aligned custom dropdown select (no raw OS <select> popup).
 */
export function TahoeSelect({
  value,
  options,
  placeholder = '请选择',
  ariaLabel,
  disabled = false,
  size = 'md',
  align = 'left',
  className = '',
  onChange,
}: TahoeSelectProps) {
  const [open, setOpen] = useState(false);
  const wrapRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [open]);

  const current = options.find((opt) => opt.value === value) ?? null;

  return (
    <div
      ref={wrapRef}
      className={`dimo-draw-tahoe-select ${size === 'sm' ? 'is-sm' : ''} ${className}`.trim()}
    >
      <button
        type="button"
        role="combobox"
        aria-expanded={open}
        aria-haspopup="listbox"
        aria-label={ariaLabel}
        disabled={disabled}
        className={`dimo-draw-tahoe-select-trigger ${open ? 'open' : ''}`}
        onClick={() => setOpen((v) => !v)}
      >
        <span className="dimo-draw-tahoe-select-label">
          {current ? current.label : placeholder}
        </span>
        {current?.badge ? (
          <span className="dimo-draw-badge" style={{ flexShrink: 0 }}>
            {current.badge}
          </span>
        ) : null}
        <ChevronDownIcon size={13} className="dimo-draw-tahoe-select-caret" />
      </button>

      {open ? (
        <div
          role="listbox"
          className={`dimo-draw-tahoe-select-menu ${align === 'right' ? 'align-right' : ''}`}
        >
          {options.length > 0 ? (
            options.map((opt) => {
              const selected = opt.value === value;
              return (
                <button
                  key={opt.value}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  disabled={opt.disabled}
                  className={`dimo-draw-tahoe-select-item ${selected ? 'active' : ''}`}
                  onClick={() => {
                    setOpen(false);
                    if (opt.value !== value) onChange(opt.value);
                  }}
                >
                  <span className="dimo-draw-tahoe-select-item-main">
                    <span className="dimo-draw-tahoe-select-item-text">{opt.label}</span>
                    {opt.badge ? <span className="dimo-draw-badge">{opt.badge}</span> : null}
                  </span>
                  {selected ? <CheckIcon size={12} /> : null}
                </button>
              );
            })
          ) : (
            <div className="dimo-draw-tahoe-select-empty">{placeholder}</div>
          )}
        </div>
      ) : null}
    </div>
  );
}

export interface TahoeCheckboxProps {
  checked: boolean;
  label: string;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}

/**
 * Dimo Tahoe native-aligned custom checkbox (replaces raw OS browser checkbox).
 */
export function TahoeCheckbox({ checked, label, disabled = false, onChange }: TahoeCheckboxProps) {
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={checked}
      disabled={disabled}
      className={`dimo-draw-tahoe-check ${checked ? 'checked' : ''}`}
      onClick={() => onChange(!checked)}
    >
      <span className="dimo-draw-tahoe-check-box" aria-hidden="true">
        {checked ? <CheckIcon size={11} strokeWidth={2.4} /> : null}
      </span>
      <span className="dimo-draw-tahoe-check-label">{label}</span>
    </button>
  );
}

export interface TahoeSliderProps {
  value: number;
  min: number;
  max: number;
  step?: number;
  disabled?: boolean;
  ariaLabel?: string;
  onChange: (value: number) => void;
}

/**
 * Dimo Tahoe custom range slider — immune to global host input border rules.
 */
export function TahoeSlider({
  value,
  min,
  max,
  step = 1,
  disabled = false,
  ariaLabel,
  onChange,
}: TahoeSliderProps) {
  const clamped = Math.min(max, Math.max(min, value));
  const pct = max > min ? ((clamped - min) / (max - min)) * 100 : 0;

  return (
    <div
      className={`dimo-draw-slider-wrap ${disabled ? 'disabled' : ''}`}
      style={{ '--draw-slider-pct': `${pct}%` } as React.CSSProperties}
    >
      <div className="dimo-draw-slider-track" aria-hidden="true">
        <div className="dimo-draw-slider-fill" style={{ width: `${pct}%` }} />
      </div>
      <div
        className="dimo-draw-slider-thumb"
        aria-hidden="true"
        style={{ left: `${pct}%` }}
      />
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        disabled={disabled}
        aria-label={ariaLabel}
        value={clamped}
        className="dimo-draw-slider-native"
        onChange={(e) => onChange(Number(e.target.value))}
      />
    </div>
  );
}
