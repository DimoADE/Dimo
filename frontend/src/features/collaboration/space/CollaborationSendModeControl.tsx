import { CornerDownRight, ListOrdered, Zap } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
  isCollaborationSendMode,
  type CollaborationSendMode,
} from './collaborationComposerQueue';

const modes = ['interrupt', 'guide', 'queue'] as const;
const icons = { interrupt: Zap, guide: CornerDownRight, queue: ListOrdered };

export function CollaborationSendModeControl({
  value,
  onChange,
  disabled,
}: {
  value: CollaborationSendMode;
  onChange: (mode: CollaborationSendMode) => void;
  disabled: boolean;
}) {
  const { t, i18n } = useTranslation('panels');
  const chinese = i18n.language.startsWith('zh');
  const labels = {
    interrupt: t(
      'collaborationSpace.sendMode.interrupt',
      chinese ? '打断并发送' : 'Interrupt and send'
    ),
    guide: t(
      'collaborationSpace.sendMode.guide',
      chinese ? '下次工具前引导' : 'Guide before next tool'
    ),
    queue: t(
      'collaborationSpace.sendMode.queue',
      chinese ? '回合结束后发送' : 'Send after turn'
    ),
  };
  const label = `${t('collaborationSpace.sendMode.label', chinese ? '发送模式' : 'Send mode')}: ${labels[value]}`;
  const Icon = icons[value];
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={disabled}
          className="collaboration-icon-btn h-7 w-7 p-0"
          aria-label={label}
          title={label}
        >
          <Icon className="h-3.5 w-3.5" aria-hidden="true" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuRadioGroup
          value={value}
          onValueChange={(mode) => {
            if (isCollaborationSendMode(mode)) onChange(mode);
          }}
        >
          {modes.map((mode) => {
            const ModeIcon = icons[mode];
            return (
              <DropdownMenuRadioItem key={mode} value={mode}>
                <ModeIcon className="mr-2 h-3.5 w-3.5" aria-hidden="true" />
                {labels[mode]}
              </DropdownMenuRadioItem>
            );
          })}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
