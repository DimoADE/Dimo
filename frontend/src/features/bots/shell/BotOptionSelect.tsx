import { useMemo, type ReactNode } from 'react';
import {
  AstryxSelect,
  type AstryxSelectOption,
} from '@/components/ui/astryx-select';

export interface BotSelectOption<T extends string = string> {
  value: T;
  label: string;
  icon?: ReactNode;
  description?: ReactNode;
  disabled?: boolean;
}

export function BotOptionSelect<T extends string = string>({
  id,
  ariaLabel,
  value,
  placeholder,
  options,
  onChange,
  size = 'default',
  disabled = false,
  className,
  testId,
}: {
  id?: string;
  ariaLabel: string;
  value: T;
  placeholder?: string;
  options: readonly BotSelectOption<T>[];
  onChange: (value: T) => void;
  size?: 'default' | 'compact';
  disabled?: boolean;
  className?: string;
  testId?: string;
}) {
  const selectOptions = useMemo<AstryxSelectOption[]>(
    () =>
      options.map((option) => ({
        value: option.value,
        label: option.label,
        icon: option.icon as AstryxSelectOption['icon'],
        description: option.description,
        disabled: option.disabled,
      })),
    [options]
  );

  return (
    <AstryxSelect
      id={id}
      data-testid={testId}
      ariaLabel={ariaLabel}
      value={value}
      placeholder={placeholder}
      options={selectOptions}
      onChange={(nextValue) => onChange(nextValue as T)}
      size={size}
      disabled={disabled}
      showSelectedIcon
      className={className}
    />
  );
}
