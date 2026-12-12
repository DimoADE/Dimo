import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { type ManagedAgentOption } from '@/features/agent-management';
import { useTranslation } from 'react-i18next';
import {
  ArrowLeft,
  BookOpenText,
  Check,
  ChevronDown,
  ChevronUp,
  Copy,
  Download,
  ExternalLink,
  FileText,
  Globe,
  Loader2,
  RefreshCw,
  Search,
  ShieldCheck,
  Trash2,
} from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Badge } from '@/components/ui/badge';
import { AgentTypeIcon } from '@/components/agents/AgentTypeIcon';
import { AstryxMarkdown } from '@/components/NormalizedConversation/AstryxMarkdown';
import {
  type LocalSkill,
  type SkillMarketItem,
  type SkillMarketView,
} from '@/lib/api';
import { cn } from '@/lib/utils';

import {
  SkillActivitySparkline,
  SkillTargetSelector,
  formatInstallCount,
  resolveSparklinePoints,
  splitFrontmatter,
  type AgentsDraft,
  type HostMode,
  type LeftTab,
} from './SkillsSettings';

export function MarketLeaderboardView({
  query,
  onQueryChange,
  view,
  onViewChange,
  searching,
  onSearch,
  results,
  onSelect,
}: {
  query: string;
  onQueryChange: (value: string) => void;
  view: SkillMarketView;
  onViewChange: (view: SkillMarketView) => void;
  searching: boolean;
  onSearch: () => void;
  results: SkillMarketItem[];
  onSelect: (skillId: string) => void;
}) {
  const { t } = useTranslation(['settings', 'common']);
  const searchInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== '/' || event.metaKey || event.ctrlKey || event.altKey) {
        return;
      }
      const target = event.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          target.isContentEditable)
      ) {
        return;
      }
      event.preventDefault();
      searchInputRef.current?.focus();
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, []);

  const viewTabs: { id: SkillMarketView; label: string }[] = [
    {
      id: 'all-time',
      label:
        view === 'all-time' && results.length > 0
          ? `${t('skills.viewAllTime', 'All Time')} (${results.length.toLocaleString()})`
          : t('skills.viewAllTime', 'All Time'),
    },
    { id: 'trending', label: t('skills.viewTrending', 'Trending (24h)') },
    { id: 'hot', label: t('skills.viewHot', 'Hot') },
  ];

  return (
    <div className="flex flex-col gap-4">
      {/* Full-width search bar with `/` shortcut badge */}
      <div className="relative flex items-center">
        <Search
          aria-hidden="true"
          className="pointer-events-none absolute left-3.5 top-1/2 z-10 h-4 w-4 -translate-y-1/2 text-muted-foreground"
        />
        <Input
          ref={searchInputRef}
          placeholder={t('skills.searchMarketPlaceholder', 'Search skills...')}
          value={query}
          onChange={(event) => onQueryChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter') onSearch();
          }}
          className="h-10 rounded-lg border-border/70 bg-card pl-10 pr-14 text-sm"
        />
        <div className=" absolute right-3 top-1/2 flex -translate-y-1/2 items-center gap-1.5">
          {searching ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin text-muted-foreground" />
          ) : null}
          <kbd className="pointer-events-none inline-flex h-5 select-none items-center rounded border border-border/80 bg-muted/40 px-1.5 font-mono text-[11px] text-muted-foreground">
            /
          </kbd>
        </div>
      </div>

      {/* Dimension Filter Tabs: All Time / Trending (24h) / Hot */}
      <div
        role="tablist"
        aria-label={t('skills.leaderboardTitle', 'SKILLS LEADERBOARD')}
        className="flex items-center gap-5 border-b border-border/60 text-xs"
      >
        {viewTabs.map((tab) => {
          const active = view === tab.id;
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => onViewChange(tab.id)}
              className={cn(
                'relative -mb-px !rounded-none border-b-2 px-0.5 pb-2.5 font-medium transition-colors',
                active
                  ? 'border-foreground text-foreground'
                  : 'border-transparent text-muted-foreground hover:text-foreground/80'
              )}
            >
              {tab.label}
              {active ? (
                <span
                  aria-hidden="true"
                  className="pointer-events-none absolute inset-x-0 -bottom-[2px] h-[2px] rounded-none bg-foreground"
                />
              ) : null}
            </button>
          );
        })}
      </div>

      {/* Leaderboard Table */}
      <div className="overflow-hidden">
        <div className="grid grid-cols-[3rem_minmax(0,1fr)_7rem_6rem] items-center border-b border-border/50 px-2 py-2 font-mono text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
          <span>{t('skills.colRank', '#')}</span>
          <span>{t('skills.colSkill', 'SKILL')}</span>
          <span>{t('skills.colActivity', '8W ACTIVITY')}</span>
          <span className="text-right">
            {t('skills.colInstalls', 'INSTALLS')}
          </span>
        </div>

        {searching && results.length === 0 ? (
          <div className="flex items-center justify-center gap-2 py-12 text-xs text-muted-foreground">
            <Loader2 className="h-4 w-4 animate-spin" />
            {t('skills.searching')}
          </div>
        ) : results.length === 0 ? (
          <div className="flex flex-col items-center gap-2 py-12 text-center">
            <BookOpenText className="h-6 w-6 text-muted-foreground/40" />
            <p className="text-xs text-muted-foreground">
              {t('skills.noResults')}
            </p>
          </div>
        ) : (
          <div className="divide-y divide-border/40">
            {results.map((item, index) => (
              <div
                key={`${item.source}:${item.skill_id}`}
                role="button"
                tabIndex={0}
                onClick={() => onSelect(item.skill_id)}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' || event.key === ' ') {
                    event.preventDefault();
                    onSelect(item.skill_id);
                  }
                }}
                className="grid cursor-pointer grid-cols-[3rem_minmax(0,1fr)_7rem_6rem] items-center px-2 py-3 text-left transition-colors hover:bg-foreground/[0.04]"
              >
                <span className="font-mono text-xs text-muted-foreground">
                  {index + 1}
                </span>

                <div className="flex min-w-0 flex-wrap items-baseline gap-x-2 gap-y-0.5 pr-3">
                  <span className="truncate text-sm font-semibold text-foreground">
                    {item.name}
                  </span>
                  <span className="truncate text-xs text-muted-foreground">
                    {item.source}
                  </span>
                  {item.is_official ? (
                    <Badge
                      variant="secondary"
                      className="h-4 gap-1 px-1.5 text-[10px]"
                    >
                      <ShieldCheck className="h-2.5 w-2.5" />
                      {t('skills.official', '官方')}
                    </Badge>
                  ) : null}
                </div>

                <div className="flex items-center">
                  <SkillActivitySparkline
                    points={resolveSparklinePoints(item)}
                  />
                </div>

                <div className="text-right font-mono text-xs font-medium text-foreground">
                  {formatInstallCount(item.installs)}
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

/* ── market: two-column skill detail view ────────────────── */

export function MarketSkillDetailView({
  item,
  detailText,
  detailLoading,
  global,
  agents,
  options,
  onGlobalChange,
  onToggleAgent,
  hostMode,
  onHostModeChange,
  installing,
  onInstall,
  onBack,
}: {
  item: SkillMarketItem;
  detailText: string | null;
  detailLoading: boolean;
  global: boolean;
  agents: AgentsDraft;
  options: ManagedAgentOption[];
  onGlobalChange: (next: boolean) => void;
  onToggleAgent: (agent: string, next: boolean) => void;
  hostMode: HostMode;
  onHostModeChange: (mode: HostMode) => void;
  installing: boolean;
  onInstall: () => void;
  onBack: () => void;
}) {
  const { t } = useTranslation(['settings', 'common']);
  const homepage = `https://skills.sh/${item.source}/${item.skill_id}`;
  const installCommand = `npx skills add ${item.source} --skill ${item.skill_id}`;
  const [copied, setCopied] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [isOverflowing, setIsOverflowing] = useState(false);
  const contentContainerRef = useRef<HTMLDivElement | null>(null);

  const parsedMd = useMemo(
    () => (detailText ? splitFrontmatter(detailText) : null),
    [detailText]
  );

  useEffect(() => {
    setExpanded(false);
  }, [item.source, item.skill_id]);

  useEffect(() => {
    const el = contentContainerRef.current;
    if (!el || !parsedMd) {
      setIsOverflowing(false);
      return;
    }
    const measure = () => {
      if (el.scrollHeight > 0 && el.clientHeight > 0) {
        if (el.scrollHeight > el.clientHeight + 2) {
          setIsOverflowing(true);
        } else if (!expanded) {
          setIsOverflowing(false);
        }
        return;
      }
      // Fallback for non-layout test environments (jsdom) where clientHeight === 0
      const lineCount = (detailText ?? '').split('\n').length;
      setIsOverflowing(lineCount > 24 || (detailText?.length ?? 0) > 1200);
    };
    measure();
    if (typeof ResizeObserver !== 'undefined') {
      const observer = new ResizeObserver(measure);
      observer.observe(el);
      return () => observer.disconnect();
    }
  }, [detailText, expanded, parsedMd]);

  const copyCommand = useCallback(() => {
    void navigator.clipboard
      .writeText(installCommand)
      .then(() => {
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1500);
      })
      .catch(() => {});
  }, [installCommand]);

  return (
    <div className="flex flex-col gap-4">
      {/* Top Bar: Left (Back to list + Skill name), Right (Source link + INSTALLS badge) */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex min-w-0 items-center gap-3">
          <Button
            type="button"
            size="sm"
            variant="outline"
            onClick={onBack}
            className="h-8 gap-1.5 px-2.5 text-xs"
          >
            <ArrowLeft className="h-3.5 w-3.5" />
            {t('skills.backToLeaderboard', '返回列表')}
          </Button>
          <div className="flex min-w-0 items-center gap-2">
            <h2 className="truncate text-base font-semibold">{item.name}</h2>
            {item.is_official ? (
              <Badge
                variant="secondary"
                className="h-5 gap-1 px-1.5 text-[10px]"
              >
                <ShieldCheck className="h-3 w-3" />
                {t('skills.official', '官方')}
              </Badge>
            ) : null}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-3">
          <a
            href={homepage}
            target="_blank"
            rel="noreferrer"
            className="inline-flex items-center gap-1 text-xs text-muted-foreground hover:text-primary hover:underline"
          >
            <span>{item.source}</span>
            <ExternalLink className="h-3 w-3" />
          </a>
          {typeof item.installs === 'number' ? (
            <Badge variant="outline" className="font-mono text-[11px]">
              {formatInstallCount(item.installs)}{' '}
              {t('skills.colInstalls', 'INSTALLS')}
            </Badge>
          ) : null}
        </div>
      </div>

      {/* Two-Column Content: Left unboxed SKILL.md Markdown + Right Install Config */}
      <div className="grid grid-cols-1 items-start gap-5 lg:grid-cols-12">
        {/* Left Column: Direct unboxed SKILL.md Markdown limited to page height */}
        <div className="flex flex-col lg:col-span-7">
          {detailLoading ? (
            <div className="flex items-center gap-2 py-8 text-xs text-muted-foreground">
              <Loader2 className="h-4 w-4 animate-spin" />
              {t('skills.reading')}
            </div>
          ) : parsedMd && (parsedMd.body.trim() || parsedMd.frontmatter) ? (
            <div className="space-y-3">
              <div
                ref={contentContainerRef}
                className={cn(
                  'relative overflow-hidden transition-all',
                  !expanded && 'max-h-[calc(100vh-14rem)]'
                )}
              >
                {parsedMd.frontmatter ? (
                  <pre className="mb-3 overflow-x-auto rounded-lg border bg-muted/30 px-3 py-2 font-mono text-xs text-muted-foreground">
                    {parsedMd.frontmatter}
                  </pre>
                ) : null}
                {parsedMd.body.trim() ? (
                  <AstryxMarkdown
                    value={parsedMd.body}
                    className="text-sm leading-relaxed"
                  />
                ) : null}
                {isOverflowing && !expanded ? (
                  <div
                    aria-hidden="true"
                    className="pointer-events-none absolute inset-x-0 bottom-0 h-20 bg-gradient-to-t from-background via-background/80 to-transparent"
                  />
                ) : null}
              </div>

              {isOverflowing ? (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => setExpanded((prev) => !prev)}
                  className="h-8 w-full gap-1.5 border border-border/60 text-xs font-medium"
                >
                  {expanded ? (
                    <>
                      <ChevronUp className="h-3.5 w-3.5" />
                      {t('skills.showLess', 'Show Less')}
                    </>
                  ) : (
                    <>
                      <ChevronDown className="h-3.5 w-3.5" />
                      {t('skills.showMore', 'Show More')}
                    </>
                  )}
                </Button>
              ) : null}
            </div>
          ) : (
            <p className="text-xs text-muted-foreground">
              {t('skills.noDescription')}
            </p>
          )}
        </div>

        {/* Right Column: Inline Installation Configuration */}
        <div className="flex flex-col gap-4 rounded-xl border bg-card p-5 lg:col-span-5">
          <div className="space-y-1.5">
            <Label className="text-xs text-muted-foreground">
              {t('skills.installCommand')}
            </Label>
            <button
              type="button"
              onClick={copyCommand}
              title={t('skills.clickToCopy')}
              className="raised-control flex w-full items-center gap-2 px-3 py-2 text-left"
            >
              <code className="min-w-0 flex-1 break-all font-mono text-xs text-foreground">
                {installCommand}
              </code>
              {copied ? (
                <Check className="h-3.5 w-3.5 shrink-0 text-success" />
              ) : (
                <Copy className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
              )}
            </button>
          </div>

          <div className="space-y-1.5">
            <Label className="text-xs text-muted-foreground">
              {t('skills.target')}
            </Label>
            <SkillTargetSelector
              global={global}
              agents={agents}
              options={options}
              onGlobalChange={onGlobalChange}
              onToggleAgent={onToggleAgent}
            />
          </div>

          <div className="flex items-center justify-between gap-2 text-xs">
            <span className="shrink-0 text-muted-foreground">
              {t('skills.hostModeLabel')}
            </span>
            <div className="flex items-center gap-0.5 rounded-md border bg-muted/20 p-0.5">
              {(['copy', 'symlink'] as const).map((mode) => (
                <button
                  key={mode}
                  type="button"
                  onClick={() => onHostModeChange(mode)}
                  className={cn(
                    'rounded px-2.5 py-1 transition-colors',
                    hostMode === mode
                      ? 'bg-card font-medium shadow-sm'
                      : 'text-muted-foreground hover:text-foreground'
                  )}
                >
                  {mode === 'copy'
                    ? t('skills.hostModeCopy')
                    : t('skills.hostModeSymlink')}
                </button>
              ))}
            </div>
          </div>

          <Button
            type="button"
            onClick={onInstall}
            disabled={installing}
            className="w-full"
          >
            {installing ? (
              <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
            ) : (
              <Download className="mr-1.5 h-3.5 w-3.5" />
            )}
            {t('skills.install')}
          </Button>
        </div>
      </div>
    </div>
  );
}

/* ── left: local list ────────────────────────────────────── */

export function LocalListPanel({
  groups,
  count,
  grouping,
  loading,
  filter,
  onFilterChange,
  activeId,
  onSelect,
  onRefresh,
  onToggleGrouping,
  hostMode,
  onHostModeChange,
}: {
  groups: [string, LocalSkill[]][];
  count: number;
  grouping: boolean;
  loading: boolean;
  filter: string;
  onFilterChange: (value: string) => void;
  activeId: string | null;
  onSelect: (id: string) => void;
  onRefresh: () => void;
  onToggleGrouping: (next: boolean) => void;
  hostMode: HostMode;
  onHostModeChange: (mode: HostMode) => void;
}) {
  const { t } = useTranslation(['settings', 'common']);
  const flat = groups.flatMap(([, items]) => items);

  return (
    <div className="flex min-h-0 flex-1 flex-col rounded-xl border bg-card">
      <div className="p-2.5">
        <div className="settings-list-search relative">
          <Search
            aria-hidden="true"
            className="pointer-events-none absolute left-2.5 top-1/2 z-10 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground"
          />
          <Input
            placeholder={t('skills.searchLocalPlaceholder')}
            value={filter}
            onChange={(event) => onFilterChange(event.target.value)}
            className="h-8 pl-8 text-xs"
          />
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto p-1.5">
        {loading ? (
          <div className="flex items-center justify-center gap-2 py-8 text-xs text-muted-foreground">
            <Loader2 className="h-4 w-4 animate-spin" />
            {t('skills.loading')}
          </div>
        ) : count === 0 ? (
          <div className="flex flex-col items-center gap-2 py-10 text-center">
            <BookOpenText className="h-6 w-6 text-muted-foreground/40" />
            <p className="text-xs text-muted-foreground">
              {filter ? t('skills.noMatch') : t('skills.emptyLocal')}
            </p>
          </div>
        ) : grouping ? (
          <div className="flex flex-col gap-1">
            {groups.map(([group, items]) =>
              items.length > 1 ? (
                <div key={group} className="flex flex-col gap-1">
                  <div className="px-2 pb-0.5 pt-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
                    {group}
                    <span className="ml-1 font-normal opacity-60">
                      {items.length}
                    </span>
                  </div>
                  {items.map((skill) => (
                    <SkillRow
                      key={skill.id}
                      skill={skill}
                      indented
                      active={skill.id === activeId}
                      onSelect={() => onSelect(skill.id)}
                    />
                  ))}
                </div>
              ) : (
                <SkillRow
                  key={group}
                  skill={items[0]}
                  active={items[0].id === activeId}
                  onSelect={() => onSelect(items[0].id)}
                />
              )
            )}
          </div>
        ) : (
          <div className="flex flex-col gap-1">
            {flat.map((skill) => (
              <SkillRow
                key={skill.id}
                skill={skill}
                active={skill.id === activeId}
                onSelect={() => onSelect(skill.id)}
              />
            ))}
          </div>
        )}
      </div>

      {/* Config controls (below the list) */}
      <div className="space-y-2 border-t p-2.5">
        <label className="flex cursor-pointer items-center justify-between text-xs">
          <span className="text-muted-foreground">
            {t('skills.groupDisplay')}
          </span>
          <input
            type="checkbox"
            checked={grouping}
            onChange={(event) => onToggleGrouping(event.target.checked)}
          />
        </label>
        <div className="flex items-center justify-between gap-2 text-xs">
          <span className="shrink-0 text-muted-foreground">
            {t('skills.hostModeLabel')}
          </span>
          <div className="flex items-center gap-0.5 rounded-md border bg-muted/20 p-0.5">
            {(['copy', 'symlink'] as const).map((mode) => (
              <button
                key={mode}
                type="button"
                onClick={() => onHostModeChange(mode)}
                className={cn(
                  'rounded px-2 py-0.5 transition-colors',
                  hostMode === mode
                    ? 'bg-card font-medium shadow-sm'
                    : 'text-muted-foreground hover:text-foreground'
                )}
              >
                {mode === 'copy'
                  ? t('skills.hostModeCopy')
                  : t('skills.hostModeSymlink')}
              </button>
            ))}
          </div>
        </div>
        <div className="flex items-center justify-between">
          <span className="text-[10px] text-muted-foreground">
            {t('skills.totalCount', { count })}
          </span>
          <Button
            size="sm"
            variant="ghost"
            className="h-7 px-2 text-xs"
            disabled={loading}
            onClick={onRefresh}
          >
            <RefreshCw className="mr-1 h-3.5 w-3.5" />
            {t('skills.refresh')}
          </Button>
        </div>
      </div>
    </div>
  );
}

function SkillRow({
  skill,
  active,
  indented,
  onSelect,
}: {
  skill: LocalSkill;
  active: boolean;
  indented?: boolean;
  onSelect: () => void;
}) {
  const { t } = useTranslation(['settings', 'common']);
  return (
    <button
      type="button"
      onClick={onSelect}
      className={cn(
        '!my-0 !h-auto !min-h-0 block w-full rounded-lg border px-2.5 py-2 text-left transition-colors',
        indented && 'ml-1.5 w-[calc(100%-0.375rem)]',
        active
          ? 'border-primary/60 bg-primary/5'
          : 'border-transparent hover:bg-foreground/[0.05]'
      )}
    >
      <div className="flex items-center gap-1.5">
        <span className="min-w-0 flex-1 truncate text-[13px] font-medium">
          {skill.id}
        </span>
        {skill.global ? (
          <Badge
            variant="secondary"
            className="h-5 shrink-0 gap-1 px-1.5 text-[10px]"
          >
            <Globe className="h-2.5 w-2.5" />
            {t('skills.global')}
          </Badge>
        ) : (
          <span className="shrink-0 text-[10px] text-muted-foreground">
            {t('skills.agentCount', { count: skill.apps.length })}
          </span>
        )}
      </div>
      <p className="mt-1 line-clamp-1 text-[10px] leading-4 text-muted-foreground">
        {skill.description?.trim() || skill.path}
      </p>
    </button>
  );
}

/* ── right: local detail ─────────────────────────────────── */

export function LocalDetail({
  skill,
  contentLoading,
  frontmatter,
  body,
  global,
  agents,
  options,
  agentLabels,
  onGlobalChange,
  onToggleAgent,
  hostMode,
  applying,
  removing,
  onApply,
  onUninstall,
}: {
  skill: LocalSkill;
  contentLoading: boolean;
  frontmatter: string | null;
  body: string;
  global: boolean;
  agents: AgentsDraft;
  options: ManagedAgentOption[];
  agentLabels: Record<string, string>;
  onGlobalChange: (next: boolean) => void;
  onToggleAgent: (agent: string, next: boolean) => void;
  hostMode: HostMode;
  applying: boolean;
  removing: boolean;
  onApply: () => void;
  onUninstall: () => void;
}) {
  const { t } = useTranslation(['settings', 'common']);
  return (
    <div className="space-y-4">
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 items-center gap-2">
          <FileText className="h-4 w-4 shrink-0 text-muted-foreground" />
          <span className="truncate text-base font-semibold">{skill.id}</span>
          {skill.global ? (
            <Badge variant="secondary" className="h-5 gap-1 px-1.5 text-[10px]">
              <Globe className="h-2.5 w-2.5" />
              {t('skills.global')}
            </Badge>
          ) : null}
        </div>
        <Button
          size="sm"
          variant="destructive"
          className="shrink-0"
          disabled={removing}
          onClick={onUninstall}
        >
          {removing ? (
            <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
          ) : (
            <Trash2 className="mr-1.5 h-3.5 w-3.5" />
          )}
          {t('skills.uninstall')}
        </Button>
      </div>

      {skill.apps.length > 0 ? (
        <div className="flex flex-wrap gap-1">
          {skill.apps.map((app) => (
            <Badge
              key={app}
              variant="outline"
              className="h-5 gap-1 px-1.5 text-[10px]"
            >
              <AgentTypeIcon agentType={app} className="h-3 w-3" />
              {agentLabels[app] ?? app}
            </Badge>
          ))}
        </div>
      ) : null}

      <div className="space-y-1.5">
        <div className="flex items-center justify-between">
          <Label className="text-xs text-muted-foreground">
            {t('skills.hostTarget')}
          </Label>
          <Button
            size="sm"
            className="h-7 text-xs"
            disabled={applying}
            onClick={onApply}
          >
            {applying ? (
              <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
            ) : null}
            {t('skills.applyWithMode', {
              mode:
                hostMode === 'symlink'
                  ? t('skills.hostModeSymlink')
                  : t('skills.hostModeCopyShort'),
            })}
          </Button>
        </div>
        <SkillTargetSelector
          global={global}
          agents={agents}
          options={options}
          onGlobalChange={onGlobalChange}
          onToggleAgent={onToggleAgent}
        />
      </div>

      <div className="space-y-1.5">
        <Label className="text-xs text-muted-foreground">
          {t('skills.skillMdPreview')}
        </Label>
        {contentLoading ? (
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
            {t('skills.reading')}
          </div>
        ) : (
          <div className="space-y-2">
            {frontmatter ? (
              <pre className="overflow-x-auto rounded-lg border bg-muted/30 px-3 py-2 font-mono text-xs text-muted-foreground">
                {frontmatter}
              </pre>
            ) : null}
            {body.trim() ? (
              <div className="whitespace-pre-wrap break-words text-sm leading-relaxed text-foreground">
                {body}
              </div>
            ) : (
              <p className="text-xs text-muted-foreground">
                {t('skills.onlyMetadata')}
              </p>
            )}
          </div>
        )}
        <p className="break-all text-xs text-muted-foreground">{skill.path}</p>
      </div>
    </div>
  );
}

/* ── right: placeholder ──────────────────────────────────── */

export function Placeholder({ tab }: { tab: LeftTab }) {
  const { t } = useTranslation(['settings', 'common']);
  return (
    <div className="flex h-full flex-col items-center justify-center text-center text-muted-foreground">
      <BookOpenText className="h-10 w-10 opacity-30" />
      <p className="mt-3 text-sm">
        {tab === 'local'
          ? t('skills.placeholderLocal')
          : t('skills.placeholderMarket')}
      </p>
    </div>
  );
}

