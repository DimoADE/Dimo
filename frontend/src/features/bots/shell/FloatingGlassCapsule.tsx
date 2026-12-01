import {
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from 'react';
import { useTranslation } from 'react-i18next';
import {
  Activity,
  FolderOpen,
  ListChecks,
  SlidersHorizontal,
} from 'lucide-react';
import '@/features/collaboration/collaboration.css';
import { cn } from '@/lib/utils';

export type GlassCapsuleSectionId =
  | 'tasks'
  | 'files'
  | 'details'
  | 'customize';

export interface FloatingGlassCapsuleProps {
  /** Display name of the Bot or Group shown beside the avatar and used for accessible labels. */
  title: string;
  /** Optional CSS color matching the Bot or Group avatar for the capsule title text. */
  titleColor?: string;
  /** Bot or Group avatar rendered inside the capsule trigger. */
  avatar: ReactNode;
  /** Currently active overlay/view section, or null when viewing the conversation. */
  activeSection: GlassCapsuleSectionId | null;
  /** Optional badge count displayed on the Tasks tab (e.g. active workers / pending items). */
  tasksBadgeCount?: number;
  /** Called when user selects a section, or passes null to return to conversation. */
  onSelectSection: (section: GlassCapsuleSectionId | null) => void;
  testId?: string;
}

const CAPSULE_ITEMS: ReadonlyArray<{
  id: GlassCapsuleSectionId;
  labelKey: string;
  icon: typeof ListChecks;
}> = [
  { id: 'tasks', labelKey: 'capsule.tasks', icon: ListChecks },
  { id: 'files', labelKey: 'capsule.files', icon: FolderOpen },
  { id: 'details', labelKey: 'capsule.details', icon: Activity },
  { id: 'customize', labelKey: 'capsule.customize', icon: SlidersHorizontal },
];

export function FloatingGlassCapsule({
  title,
  titleColor,
  avatar,
  activeSection,
  tasksBadgeCount = 0,
  onSelectSection,
  testId = 'floating-glass-capsule',
}: FloatingGlassCapsuleProps) {
  const { t } = useTranslation('bots');
  const [expanded, setExpanded] = useState(false);
  const capsuleRef = useRef<HTMLDivElement | null>(null);
  const prevActiveSectionRef = useRef<GlassCapsuleSectionId | null>(
    activeSection
  );

  useEffect(() => {
    if (prevActiveSectionRef.current !== null && activeSection === null) {
      setExpanded(false);
    }
    prevActiveSectionRef.current = activeSection;
  }, [activeSection]);

  const isExpanded = expanded || activeSection !== null;

  useEffect(() => {
    if (!isExpanded) return;

    const handlePointerDown = (event: MouseEvent) => {
      if (activeSection !== null) return;
      const node = capsuleRef.current;
      if (node && !node.contains(event.target as Node)) {
        setExpanded(false);
      }
    };

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      if (activeSection !== null) {
        onSelectSection(null);
        setExpanded(false);
      } else if (expanded) {
        setExpanded(false);
      }
    };

    document.addEventListener('mousedown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      document.removeEventListener('mousedown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [activeSection, expanded, isExpanded, onSelectSection]);

  const handleAvatarClick = () => {
    if (activeSection !== null) {
      onSelectSection(null);
      setExpanded(false);
      return;
    }
    setExpanded((prev) => !prev);
  };

  const handleTabClick = (section: GlassCapsuleSectionId) => {
    if (activeSection === section) {
      onSelectSection(null);
      setExpanded(false);
      return;
    }
    onSelectSection(section);
    setExpanded(true);
  };

  const avatarAriaLabel =
    activeSection !== null
      ? t('capsule.collapseAria', { name: title })
      : t('capsule.expandAria', { name: title });

  const titleStyle = titleColor
    ? ({ '--bot-capsule-accent': titleColor } as CSSProperties)
    : undefined;

  return (
    <div className="bot-glass-capsule-anchor">
      <div
        ref={capsuleRef}
        data-testid={testId}
        data-expanded={isExpanded ? 'true' : 'false'}
        className={cn('bot-glass-capsule', isExpanded && 'is-expanded')}
      >
        <button
          type="button"
          className="bot-glass-capsule-avatar-btn"
          aria-label={avatarAriaLabel}
          aria-expanded={isExpanded}
          title={
            activeSection !== null
              ? `${title} · ${t('capsule.backToChat')}`
              : title
          }
          data-testid={`${testId}-trigger`}
          onClick={handleAvatarClick}
        >
          <span className="bot-glass-capsule-avatar-wrap">
            {avatar}
            {!isExpanded && tasksBadgeCount > 0 ? (
              <span
                className="bot-glass-capsule-dot"
                aria-hidden="true"
                data-testid={`${testId}-dot`}
              />
            ) : null}
          </span>
          <span
            className="bot-glass-capsule-title"
            style={titleStyle}
            data-testid={`${testId}-title`}
          >
            {title}
          </span>
        </button>

        {isExpanded ? (
          <>
            <span className="bot-glass-capsule-divider" aria-hidden="true" />
            <nav
              role="tablist"
              aria-label={t('capsule.tabsAria', { name: title })}
              className="bot-glass-capsule-nav"
            >
              {CAPSULE_ITEMS.map((item) => {
                const Icon = item.icon;
                const selected = activeSection === item.id;
                const badge = item.id === 'tasks' ? tasksBadgeCount : 0;
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="tab"
                    aria-selected={selected}
                    data-testid={`${testId}-tab-${item.id}`}
                    className={cn(
                      'bot-glass-capsule-tab',
                      selected && 'is-active'
                    )}
                    onClick={() => handleTabClick(item.id)}
                  >
                    <Icon className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                    <span>{t(item.labelKey as never)}</span>
                    {badge > 0 ? (
                      <span className="bot-glass-capsule-badge">{badge}</span>
                    ) : null}
                  </button>
                );
              })}
            </nav>
          </>
        ) : null}
      </div>
    </div>
  );
}
