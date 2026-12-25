import type { AgentPermissionOption } from 'shared/types';

export type PermissionAllowScope = 'once' | 'session' | 'always';

export type EngineScopedAllowKind =
  | 'command_prefix'
  | 'tool_session'
  | 'tool_always'
  | 'custom';

export interface EngineScopedAllowOption {
  option: AgentPermissionOption;
  kind: EngineScopedAllowKind;
}

export const COMMAND_PREFIX_OPTION_PREFIX = 'allow-prefix-';

export function isAllowOption(option: AgentPermissionOption): boolean {
  return option.kind === 'allow_once' || option.kind === 'allow_always';
}

export function isCommandPrefixOption(option: AgentPermissionOption): boolean {
  return (
    option.kind === 'allow_once' &&
    option.id.startsWith(COMMAND_PREFIX_OPTION_PREFIX)
  );
}

export function isEngineScopedSessionOption(
  option: AgentPermissionOption
): boolean {
  return option.kind === 'allow_once' && option.id === 'acceptForSession';
}

export function isEngineScopedAlwaysOption(
  option: AgentPermissionOption
): boolean {
  return option.kind === 'allow_once' && option.id === 'acceptAlways';
}

export function isEngineScopedAllowOption(
  option: AgentPermissionOption
): boolean {
  return (
    isCommandPrefixOption(option) ||
    isEngineScopedSessionOption(option) ||
    isEngineScopedAlwaysOption(option)
  );
}

export function resolveCommandPrefixOptions(
  options: AgentPermissionOption[]
): AgentPermissionOption[] {
  return options.filter(isCommandPrefixOption);
}

export function resolveEngineScopedAllowOptions(
  options: AgentPermissionOption[]
): EngineScopedAllowOption[] {
  const primaryOnce = resolvePermissionAllowOption(options, 'once');
  const result: EngineScopedAllowOption[] = [];
  for (const option of options) {
    if (option.kind !== 'allow_once') continue;
    if (isCommandPrefixOption(option)) {
      result.push({ option, kind: 'command_prefix' });
    } else if (isEngineScopedSessionOption(option)) {
      result.push({ option, kind: 'tool_session' });
    } else if (isEngineScopedAlwaysOption(option)) {
      result.push({ option, kind: 'tool_always' });
    } else if (primaryOnce && option.id !== primaryOnce.id) {
      result.push({ option, kind: 'custom' });
    }
  }
  return result;
}

export function hasAllowAlwaysOption(
  options: AgentPermissionOption[]
): boolean {
  return options.some((option) => option.kind === 'allow_always');
}

export function resolvePermissionAllowOption(
  options: AgentPermissionOption[],
  scope: PermissionAllowScope
): AgentPermissionOption | null {
  const plainAllowOnce = options.find(
    (option) =>
      option.kind === 'allow_once' && !isEngineScopedAllowOption(option)
  );
  const allowOnce =
    plainAllowOnce ?? options.find((option) => option.kind === 'allow_once');
  const allowAlways = options.find((option) => option.kind === 'allow_always');
  const anyAllow = options.find(isAllowOption);

  if (scope === 'once') {
    return allowOnce ?? anyAllow ?? null;
  }

  return allowAlways ?? allowOnce ?? anyAllow ?? null;
}

export function permissionPreviewText({
  title,
  command,
}: {
  title: string | null | undefined;
  command: string | null | undefined;
}): string {
  const parts = [title?.trim(), command?.trim()].filter(
    (value): value is string => Boolean(value)
  );
  return [...new Set(parts)].join('\n');
}
