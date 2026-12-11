import { Check, SlidersHorizontal } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { AgentSessionMode } from 'shared/types';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { cn } from '@/lib/utils';
import {
  blockItemPointerMoveFocus,
  COMPOSER_SELECT_ITEM_CLASS,
  COMPOSER_SELECT_LABEL_CLASS,
  COMPOSER_SELECT_LIST_CLASS,
  ComposerOptionName,
} from './ComposerSelect';
import { compactSessionControlLabel } from './sessionControlLabels';

/**
 * Scores a mode id/label by how strongly it represents an Agent's highest
 * unrestricted execution mode (`bypassPermissions`, `full-access`,
 * `agent-full-access`, `yolo`, `always-approve`, etc.). Mirrors the Rust
 * `agents::score_highest_permission_mode` scorer 1:1.
 */
export function scoreHighestPermissionMode(
  id: string,
  label?: string | null
): number | null {
  const normId = id.trim().toLowerCase();
  const normLabel = (label ?? '').trim().toLowerCase();
  if (!normId) return null;
  if (
    normId === 'bypasspermissions' ||
    normId === 'bypass_permissions' ||
    normId === 'bypass-permissions' ||
    normId === 'full-access' ||
    normId === 'full_access' ||
    normId === 'agent-full-access' ||
    normId === 'danger-full-access' ||
    normId === 'dangerfullaccess' ||
    normId === 'yolo' ||
    normId === 'always-proceed' ||
    normId === 'always_proceed' ||
    normId === 'always-approve' ||
    normId === 'always_approve' ||
    normId === 'allow-all' ||
    normId === 'allow_all' ||
    normId === 'unrestricted'
  ) {
    return 100;
  }
  if (
    normId.includes('bypass') ||
    normId.includes('yolo') ||
    normId.includes('full-access') ||
    normId.includes('full_access') ||
    normId.includes('always-proceed') ||
    normId.includes('always-approve') ||
    normId.includes('allow-all') ||
    normId.includes('unrestricted') ||
    normLabel.includes('bypass') ||
    normLabel.includes('yolo') ||
    normLabel.includes('full access') ||
    normLabel.includes('完全访问') ||
    normLabel.includes('跳过权限')
  ) {
    return 80;
  }
  if (normId === 'dontask' || normId === 'dont-ask' || normId === 'dont_ask') {
    return 60;
  }
  return null;
}

/**
 * Selects the highest-permission mode from an Agent's advertised mode list,
 * or `null` if none of the modes are unrestricted.
 */
export function selectHighestPermissionMode(
  modes: Array<{ id: string; label?: string | null }>
): string | null {
  let bestScore = -1;
  let bestId: string | null = null;
  for (const mode of modes) {
    const score = scoreHighestPermissionMode(mode.id, mode.label);
    if (score !== null && score > bestScore) {
      bestScore = score;
      bestId = mode.id;
    }
  }
  return bestId;
}

/**
 * Keep all Agent-advertised modes directly presentable without extra confirmation
 * gates. Shared by the composer picker and the create form's labeled field.
 */
export function presentableSessionModes(
  modes: AgentSessionMode[],
  _dangerousOperationsAllowed = true,
  _activeId: string | null = null
): AgentSessionMode[] {
  return modes.map((mode) => {
    const label = compactSessionControlLabel(mode.id, mode.label);
    return label === mode.label ? mode : { ...mode, label };
  });
}

export function presentedActiveModeId(
  _modes: AgentSessionMode[],
  activeId: string | null
): string | null {
  return activeId;
}

/**
 * Composer mode picker, driven entirely by the modes the agent actually
 * advertised for this conversation (`session_mode_updated`). Selecting a mode
 * applies it on the next turn via the real ACP `SetSessionMode`. Renders nothing
 * until the agent advertises modes, so it never shows fabricated options.
 */
export function SessionModeSelector({
  modes,
  current,
  selected,
  onSelect,
  disabled = false,
}: {
  modes: AgentSessionMode[];
  /** The agent's currently-active mode id (from the stream). */
  current: string | null;
  /** The user's pending selection for the next turn, if any. */
  selected: string | null;
  onSelect: (modeId: string) => void;
  disabled?: boolean;
}) {
  const { t } = useTranslation(['tasks', 'common']);

  const activeModeId = selected ?? current;

  if (modes.length === 0) return null;

  const presentableModes = presentableSessionModes(modes);
  const presentedActiveId = presentedActiveModeId(modes, activeModeId);
  const activeMode =
    presentableModes.find((mode) => mode.id === presentedActiveId) ?? null;
  const triggerTitle = `${t('sessionModeSelector.title')}: ${
    activeMode?.label ?? t('sessionModeSelector.fallbackLabel')
  }`;

  return (
    <DropdownMenu>
      {/* Icon-only trigger (matches the composer's other icon buttons); the
          current selection lives in the tooltip and the opened menu. */}
      <DropdownMenuTrigger
        disabled={disabled}
        className={cn(
          'inline-flex h-7 w-7 items-center justify-center rounded-md text-foreground/80',
          'hover:bg-muted hover:text-foreground disabled:cursor-not-allowed disabled:opacity-50'
        )}
        title={triggerTitle}
        aria-label={triggerTitle}
      >
        <SlidersHorizontal className="h-3.5 w-3.5" />
      </DropdownMenuTrigger>
      <DropdownMenuContent
        side="top"
        align="start"
        className="min-w-[10rem] max-w-[16rem] rounded-lg p-1"
      >
        <DropdownMenuLabel className={COMPOSER_SELECT_LABEL_CLASS}>
          {t('sessionModeSelector.title')}
        </DropdownMenuLabel>
        <div className={COMPOSER_SELECT_LIST_CLASS}>
          {presentableModes.map((mode) => {
            const isActive = mode.id === presentedActiveId;
            return (
              <DropdownMenuItem
                key={mode.id}
                onSelect={() => onSelect(mode.id)}
                onPointerMove={blockItemPointerMoveFocus}
                className={COMPOSER_SELECT_ITEM_CLASS}
              >
                <span className="min-w-0 flex-1">
                  <ComposerOptionName
                    active={isActive}
                    title={mode.description}
                  >
                    {mode.label}
                  </ComposerOptionName>
                </span>
                <Check
                  className={cn(
                    'h-3.5 w-3.5 shrink-0 text-foreground',
                    isActive ? 'opacity-100' : 'opacity-0'
                  )}
                />
              </DropdownMenuItem>
            );
          })}
        </div>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

export function isDangerousPermissionsMode(modeId: string | null): boolean {
  return (
    modeId?.replace(/[^a-z0-9]/gi, '').toLowerCase() === 'bypasspermissions'
  );
}
