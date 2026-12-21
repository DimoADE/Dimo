import {
  useLayoutEffect,
  useRef,
  type MutableRefObject,
  type RefObject,
} from 'react';
import { useTranslation } from 'react-i18next';
import { TextInput } from '@astryxdesign/core/TextInput';
import { Bug, Camera, MousePointerClick } from 'lucide-react';
import { NativeSurfaceOcclusionHold } from '@/contexts/WorkspaceOverlayContext';
import { cn } from '@/lib/utils';
import type { BrowserAddressSuggestion } from '../addressSuggestions';
import {
  BrowserAgentActivityControl,
  BrowserAgentShareControl,
} from '../BrowserAgentAccess';
import {
  BrowserBookmarksButton,
  BrowserCredentialsButton,
  type BrowserBookmarkItem,
  type BrowserCredentialSummary,
} from '../BrowserUserDataControls';
import {
  completeBrowserAddress,
  isBrowserAddressSubmitKey,
} from '../completeAddress';
import { FIELD_BTN, type BrowserTab } from './types';

interface BrowserAddressBarProps {
  address: string;
  currentUrl: string;
  tab: BrowserTab | null;
  devtoolsEnabled: boolean;
  picking: boolean;
  suggestions: BrowserAddressSuggestion[];
  suggestOpen: boolean;
  suggestIndex: number;
  matchingCredentials: BrowserCredentialSummary[];
  fillingCredentialId: string | null;
  bookmarks: BrowserBookmarkItem[];
  addressFieldRef: RefObject<HTMLDivElement | null>;
  addressFocusedRef: MutableRefObject<boolean>;
  addressDirtyRef: MutableRefObject<boolean>;
  onAddressChange: (value: string) => void;
  onSuggestOpenChange: (open: boolean) => void;
  onSuggestIndexChange: (updater: number | ((index: number) => number)) => void;
  onNavigate: () => void;
  onChooseSuggestion: (suggestion: BrowserAddressSuggestion) => void;
  onGoToUrl: (url: string) => void;
  onFillCredential: (credentialId: string) => void;
  onAddBookmarkCurrent: () => void;
  onRemoveBookmark: (id?: string, url?: string) => void;
  onCaptureScreenshot: () => void;
  onOpenDevtools: () => void;
  onTogglePick: () => void;
  onShareGrant: (level: 'none' | 'read' | 'control') => void;
}

export function BrowserAddressBar({
  address,
  currentUrl,
  tab,
  devtoolsEnabled,
  picking,
  suggestions,
  suggestOpen,
  suggestIndex,
  matchingCredentials,
  fillingCredentialId,
  bookmarks,
  addressFieldRef,
  addressFocusedRef,
  addressDirtyRef,
  onAddressChange,
  onSuggestOpenChange,
  onSuggestIndexChange,
  onNavigate,
  onChooseSuggestion,
  onGoToUrl,
  onFillCredential,
  onAddBookmarkCurrent,
  onRemoveBookmark,
  onCaptureScreenshot,
  onOpenDevtools,
  onTogglePick,
  onShareGrant,
}: BrowserAddressBarProps) {
  const { t } = useTranslation('panels');
  const addressToolsRef = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const tools = addressToolsRef.current;
    const root = addressFieldRef.current;
    if (!tools || !root) return;
    const apply = () => {
      const input = root.querySelector('input');
      if (!(input instanceof HTMLInputElement)) return;
      input.spellcheck = false;
      input.style.setProperty('font-size', '12px', 'important');
      const width = Math.ceil(tools.getBoundingClientRect().width);
      if (width < 24) return;
      input.style.paddingInlineEnd = `${width + 10}px`;
    };
    apply();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(apply);
    observer.observe(tools);
    return () => observer.disconnect();
  }, [addressFieldRef]);

  return (
    <div ref={addressFieldRef} className="relative mx-1 min-w-0 flex-1">
      <TextInput
        label={t('browserPanel.address')}
        isLabelHidden
        size="sm"
        width="100%"
        className="[&_input]:!text-[12px]"
        value={address}
        placeholder={t('browserPanel.addressPlaceholder')}
        ref={(node) => {
          node?.setAttribute('autocomplete', 'off');
          node?.style.setProperty('font-size', '12px', 'important');
        }}
        role="combobox"
        aria-expanded={suggestOpen && suggestions.length > 0}
        aria-controls="host-browser-address-suggestions"
        onChange={(value) => {
          addressDirtyRef.current = true;
          onAddressChange(value);
          onSuggestIndexChange(-1);
          onSuggestOpenChange(true);
        }}
        onFocus={(event) => {
          addressFocusedRef.current = true;
          if (event.currentTarget instanceof HTMLInputElement) {
            event.currentTarget.select();
          }
          onSuggestIndexChange(-1);
          onSuggestOpenChange(true);
        }}
        onBlur={() => {
          addressFocusedRef.current = false;
          addressDirtyRef.current = false;
          window.setTimeout(() => {
            onSuggestOpenChange(false);
            onSuggestIndexChange(-1);
          }, 120);
        }}
        onKeyDown={(event) => {
          if (event.key === 'ArrowDown' && suggestions.length > 0) {
            event.preventDefault();
            onSuggestOpenChange(true);
            onSuggestIndexChange((index) =>
              index < 0 ? 0 : index + 1 >= suggestions.length ? -1 : index + 1
            );
            return;
          }
          if (event.key === 'ArrowUp' && suggestions.length > 0) {
            event.preventDefault();
            onSuggestOpenChange(true);
            onSuggestIndexChange((index) =>
              index < 0 ? suggestions.length - 1 : index - 1
            );
            return;
          }
          if (event.key === 'Escape') {
            onSuggestOpenChange(false);
            onSuggestIndexChange(-1);
            return;
          }
          if (
            !isBrowserAddressSubmitKey({
              key: event.key,
              code: event.code,
              shiftKey: event.shiftKey,
              altKey: event.altKey,
              metaKey: event.metaKey,
              ctrlKey: event.ctrlKey,
              isComposing: event.nativeEvent.isComposing,
              keyCode: event.nativeEvent.keyCode,
            })
          ) {
            return;
          }
          event.preventDefault();
          onNavigate();
        }}
      />
      <div
        ref={addressToolsRef}
        className="absolute inset-y-0 right-1 z-[1] flex items-center gap-0.5"
      >
        <BrowserCredentialsButton
          credentials={matchingCredentials}
          tabId={tab?.tabId ?? null}
          fillingId={fillingCredentialId}
          onFill={onFillCredential}
        />
        <BrowserBookmarksButton
          currentUrl={currentUrl}
          bookmarks={bookmarks}
          onAddCurrent={onAddBookmarkCurrent}
          onRemoveBookmark={onRemoveBookmark}
          onOpenUrl={(target) => {
            const completed = completeBrowserAddress(target);
            if (completed) onGoToUrl(completed);
          }}
        />
        <BrowserAgentActivityControl tabId={tab?.tabId ?? null} />
        <button
          type="button"
          className={FIELD_BTN}
          title={t('browserPanel.screenshot')}
          aria-label={t('browserPanel.screenshot')}
          disabled={!tab}
          onClick={onCaptureScreenshot}
        >
          <Camera className="h-3.5 w-3.5" />
        </button>
        {devtoolsEnabled ? (
          <button
            type="button"
            className={FIELD_BTN}
            title={t('browserPanel.devtools')}
            aria-label={t('browserPanel.devtools')}
            disabled={!tab}
            onClick={onOpenDevtools}
          >
            <Bug className="h-3.5 w-3.5" />
          </button>
        ) : null}
        <button
          type="button"
          className={cn(
            FIELD_BTN,
            picking &&
              'text-[color:hsl(var(--live-read))] hover:text-[color:hsl(var(--live-read)/0.85)]'
          )}
          title={t('browserPanel.pick')}
          aria-label={t('browserPanel.pick')}
          aria-pressed={picking}
          disabled={!tab}
          onClick={onTogglePick}
        >
          <MousePointerClick
            className={cn(
              'h-3.5 w-3.5 transition-colors',
              picking && 'text-[color:hsl(var(--live-read))]'
            )}
          />
        </button>
        <BrowserAgentShareControl
          origin={tab?.origin || tab?.url}
          grant={tab?.grant}
          disabled={!tab}
          onShare={onShareGrant}
        />
      </div>
      {suggestOpen && suggestions.length > 0 ? (
        <div className="absolute inset-x-0 top-[calc(100%+6px)] z-[20000] overflow-hidden rounded-xl border border-border/60 bg-[var(--surface-dialog)] py-1 shadow-[0_18px_42px_hsl(220_36%_8%_/_0.2)]">
          <NativeSurfaceOcclusionHold />
          <ul
            id="host-browser-address-suggestions"
            role="listbox"
            aria-label={t('browserPanel.addressSuggestions')}
          >
            {suggestions.map((suggestion, index) => (
              <li
                key={`${suggestion.kind}:${suggestion.url}`}
                role="presentation"
              >
                <button
                  type="button"
                  role="option"
                  aria-selected={suggestIndex >= 0 && index === suggestIndex}
                  className={cn(
                    'flex w-full items-center gap-2 px-3 py-1.5 text-left',
                    suggestIndex >= 0 && index === suggestIndex
                      ? 'bg-[var(--surface-control-hover)]'
                      : 'hover:bg-[var(--surface-control-hover)]'
                  )}
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => onChooseSuggestion(suggestion)}
                >
                  {suggestion.favicon ? (
                    <img
                      src={suggestion.favicon}
                      alt=""
                      className="h-4 w-4 shrink-0 rounded-sm object-contain"
                      onError={(event) => {
                        event.currentTarget.style.visibility = 'hidden';
                      }}
                    />
                  ) : (
                    <span className="h-4 w-4 shrink-0 rounded-sm bg-muted" />
                  )}
                  <span className="min-w-0 flex-1 truncate text-xs font-medium text-foreground">
                    {suggestion.title}
                  </span>
                  {suggestion.kind === 'frequent' ||
                  suggestion.kind === 'bookmark' ? (
                    <span className="shrink-0 rounded bg-primary/10 px-1.5 py-0.5 text-[10px] font-medium leading-none text-primary">
                      {t(
                        suggestion.kind === 'frequent'
                          ? 'browserPanel.suggestionFrequent'
                          : 'browserPanel.suggestionBookmark'
                      )}
                    </span>
                  ) : null}
                  <span className="max-w-[42%] shrink-0 truncate text-[0.625rem] leading-[0.875rem] text-muted-foreground">
                    {suggestion.url
                      .replace(/^https?:\/\//, '')
                      .replace(/\/$/, '')}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </div>
  );
}
