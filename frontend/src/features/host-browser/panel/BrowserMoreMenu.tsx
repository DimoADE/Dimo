import { useRef } from 'react';
import { useTranslation } from 'react-i18next';
import {
  Check,
  Copy,
  ExternalLink,
  Monitor,
  MoreVertical,
  Scaling,
  Smartphone,
  Tablet,
} from 'lucide-react';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { toast } from '@/components/ui/toast';
import { getDesktopShell } from '@/lib/desktopShell';
import { writeClipboardViaBridge } from '@/vscode/bridge';
import {
  DEVICE_PRESETS,
  ICON_BTN,
  ZOOM_PRESETS,
  type BrowserDevice,
} from './types';

interface BrowserMoreMenuProps {
  disabled: boolean;
  currentUrl: string;
  zoom: number;
  device: BrowserDevice;
  onApplyZoom: (factor: number) => void;
  onApplyDevice: (device: BrowserDevice) => void;
  onCopyRequestInfo: () => void;
}

export function BrowserMoreMenu({
  disabled,
  currentUrl,
  zoom,
  device,
  onApplyZoom,
  onApplyDevice,
  onCopyRequestInfo,
}: BrowserMoreMenuProps) {
  const { t } = useTranslation('panels');
  const moreRef = useRef<HTMLButtonElement | null>(null);

  const deviceLabel = (value: BrowserDevice) =>
    t(
      value === 'phone'
        ? 'browserPanel.devicePhone'
        : value === 'tablet'
          ? 'browserPanel.deviceTablet'
          : 'browserPanel.deviceDesktop'
    );

  const DeviceIcon =
    device === 'phone' ? Smartphone : device === 'tablet' ? Tablet : Monitor;

  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger asChild>
        <button
          ref={moreRef}
          type="button"
          className={ICON_BTN}
          title={t('browserPanel.more')}
          aria-label={t('browserPanel.more')}
          disabled={disabled}
        >
          <MoreVertical className="h-3.5 w-3.5" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="end"
        side="top"
        className="z-[20000] min-w-44"
      >
        <DropdownMenuSub>
          <DropdownMenuSubTrigger>
            <Scaling className="h-3.5 w-3.5" />
            {t('browserPanel.zoom')}
          </DropdownMenuSubTrigger>
          <DropdownMenuSubContent className="z-[20000] min-w-[7rem]">
            {ZOOM_PRESETS.map((factor) => (
              <DropdownMenuItem
                key={factor}
                onSelect={() => onApplyZoom(factor)}
                className="justify-between"
              >
                {Math.round(factor * 100)}%
                {zoom === factor ? (
                  <Check aria-hidden="true" className="h-3.5 w-3.5" />
                ) : null}
              </DropdownMenuItem>
            ))}
          </DropdownMenuSubContent>
        </DropdownMenuSub>
        <DropdownMenuSub>
          <DropdownMenuSubTrigger>
            <DeviceIcon className="h-3.5 w-3.5" />
            {t('browserPanel.device')}
          </DropdownMenuSubTrigger>
          <DropdownMenuSubContent className="z-[20000] min-w-[8rem]">
            {DEVICE_PRESETS.map((preset) => (
              <DropdownMenuItem
                key={preset}
                onSelect={() => onApplyDevice(preset)}
                className="justify-between"
              >
                {deviceLabel(preset)}
                {device === preset ? (
                  <Check aria-hidden="true" className="h-3.5 w-3.5" />
                ) : null}
              </DropdownMenuItem>
            ))}
          </DropdownMenuSubContent>
        </DropdownMenuSub>
        <DropdownMenuSeparator />
        <DropdownMenuItem
          onSelect={() => {
            void writeClipboardViaBridge(currentUrl).then((copied) => {
              if (copied) {
                toast.success(t('browserPanel.copied'));
              }
            });
          }}
        >
          <Copy className="h-3.5 w-3.5" />
          {t('browserPanel.copyUrl')}
        </DropdownMenuItem>
        <DropdownMenuItem
          onSelect={() => {
            void getDesktopShell().shell.openExternal(currentUrl);
          }}
        >
          <ExternalLink className="h-3.5 w-3.5" />
          {t('browserPanel.openInSystem')}
        </DropdownMenuItem>
        <DropdownMenuItem onSelect={onCopyRequestInfo}>
          <Copy className="h-3.5 w-3.5" />
          {t('browserPanel.copyRequest')}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
