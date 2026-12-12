import {
  LocalDetail,
  LocalListPanel,
  MarketLeaderboardView,
  MarketSkillDetailView,
  Placeholder,
} from './SkillsSettingsViews';
/**
 * Skills Settings — local management + skills.sh marketplace.
 *
 * Top header bar:
 *  - Left: "Skill" title
 *  - Right: SegmentedControl switching between "本地 Skill" and "Skill 市场"
 *
 * Views:
 *  - 本地 Skill: left-right split layout (scanned local skills + detail/hosting)
 *  - Skill 市场:
 *      1) Full-width SKILLS LEADERBOARD (search with `/` shortcut, All Time /
 *         Trending (24h) / Hot tabs, # / SKILL / 8W ACTIVITY / INSTALLS table)
 *      2) Two-column Skill detail view (Left: SKILL.md Markdown with height
 *         limit + Show More/Less; Right: inline installation & target config)
 */

import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from 'react';
import {
  type ManagedAgentOption,
  useManagedAgentOptions,
} from '@/features/agent-management';
import { useTranslation } from 'react-i18next';
import { useSearchParams } from 'react-router-dom';
import {
  SegmentedControl,
  SegmentedControlItem,
} from '@astryxdesign/core/SegmentedControl';
import { persistFrontendPreference } from '@/lib/frontendPreferences';
import {
  AlertCircle,
  BookOpenText,
  CheckCircle2,
  Globe,
  Loader2,
  Puzzle,
  Store,
} from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Label } from '@/components/ui/label';
import { Badge } from '@/components/ui/badge';
import { Alert, AlertDescription } from '@/components/ui/alert';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { AgentTypeIcon } from '@/components/agents/AgentTypeIcon';
import {
  skillsMarketApi,
  type LocalSkill,
  type SkillMarketItem,
  type SkillMarketView,
} from '@/lib/api';
import { pluginControlApi, type PluginControlItem } from '@/lib/api/plugins';
import { useTemporaryFlag } from '@/hooks/useTemporaryFlag';
import { cn } from '@/lib/utils';

/* ── constants & helpers ─────────────────────────────────── */

export type LeftTab = 'local' | 'market';
export type HostMode = 'copy' | 'symlink';

export type Selection =
  | { kind: 'local'; id: string }
  | { kind: 'market'; id: string }
  | null;

export type AgentsDraft = Record<string, boolean>;

export function emptyAgents(
  options: ManagedAgentOption[],
  value = false
): AgentsDraft {
  return Object.fromEntries(options.map((a) => [a.value, value]));
}

export function agentsToDraft(
  options: ManagedAgentOption[],
  apps: string[]
): AgentsDraft {
  const draft = emptyAgents(options, false);
  for (const app of apps) if (app in draft) draft[app] = true;
  return draft;
}

export function selectedAgents(
  options: ManagedAgentOption[],
  draft: AgentsDraft
): string[] {
  return options.filter((a) => draft[a.value]).map((a) => a.value);
}

export function splitFrontmatter(content: string): {
  frontmatter: string | null;
  body: string;
} {
  const trimmed = content.charCodeAt(0) === 0xfeff ? content.slice(1) : content;
  if (trimmed.startsWith('---')) {
    const rest = trimmed.slice(3);
    const end = rest.indexOf('\n---');
    if (end !== -1) {
      return {
        frontmatter: rest.slice(0, end).trim(),
        body: rest.slice(end + 4).replace(/^\n+/, ''),
      };
    }
  }
  return { frontmatter: null, body: content };
}

export function errorMessage(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export function formatInstallCount(
  installs: number | null | undefined
): string {
  if (typeof installs !== 'number' || !Number.isFinite(installs)) {
    return '—';
  }
  if (installs >= 1_000_000) {
    return `${(installs / 1_000_000).toFixed(1).replace(/\.0$/, '')}M`;
  }
  if (installs >= 1_000) {
    return `${(installs / 1_000).toFixed(1).replace(/\.0$/, '')}K`;
  }
  return installs.toLocaleString();
}

export function resolveSparklinePoints(item: SkillMarketItem): number[] {
  if (Array.isArray(item.weekly_installs) && item.weekly_installs.length >= 2) {
    return item.weekly_installs.map((n) =>
      typeof n === 'number' && Number.isFinite(n) && n >= 0 ? n : 0
    );
  }
  const seedStr = `${item.source}:${item.skill_id}`;
  let hash = 2166136261;
  for (let i = 0; i < seedStr.length; i += 1) {
    hash ^= seedStr.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  const base = Math.max(10, item.installs ?? 100);
  const points: number[] = [];
  for (let i = 0; i < 8; i += 1) {
    const stepHash = Math.abs(Math.imul(hash ^ (i * 2654435761), 1597334677));
    const growth = 0.35 + (i / 7) * 0.65;
    const jitter = ((stepHash % 100) / 100) * 0.28 - 0.1;
    points.push(
      Math.max(1, Math.round(base * Math.max(0.12, growth + jitter)))
    );
  }
  return points;
}

export function SkillActivitySparkline({ points }: { points: number[] }) {
  const gradientId = useId();
  const width = 88;
  const height = 24;
  const padX = 2;
  const padY = 3;

  const { linePath, areaPath } = useMemo(() => {
    const safe = points.length >= 2 ? points : [1, 1];
    const min = Math.min(...safe);
    const max = Math.max(...safe);
    const range = max - min || 1;
    const innerW = width - padX * 2;
    const innerH = height - padY * 2;

    const coords = safe.map((val, idx) => {
      const x = padX + (idx / (safe.length - 1)) * innerW;
      const y = padY + innerH - ((val - min) / range) * innerH;
      return [Number(x.toFixed(1)), Number(y.toFixed(1))] as const;
    });

    const line = coords
      .map(([x, y], idx) => `${idx === 0 ? 'M' : 'L'}${x},${y}`)
      .join(' ');
    const firstX = coords[0][0];
    const lastX = coords[coords.length - 1][0];
    const area = `${line} L${lastX},${height} L${firstX},${height} Z`;
    return { linePath: line, areaPath: area };
  }, [points]);

  return (
    <svg
      viewBox={`0 0 ${width} ${height}`}
      className="h-6 w-[88px] overflow-visible text-success"
      aria-hidden="true"
    >
      <defs>
        <linearGradient id={gradientId} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="currentColor" stopOpacity="0.28" />
          <stop offset="100%" stopColor="currentColor" stopOpacity="0.0" />
        </linearGradient>
      </defs>
      <path d={areaPath} fill={`url(#${gradientId})`} />
      <path
        d={linePath}
        fill="none"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

/* ── reusable: target (全局 + agents) selector ───────────── */

export function SkillTargetSelector({
  global,
  agents,
  options,
  onGlobalChange,
  onToggleAgent,
}: {
  global: boolean;
  agents: AgentsDraft;
  options: ManagedAgentOption[];
  onGlobalChange: (next: boolean) => void;
  onToggleAgent: (agent: string, next: boolean) => void;
}) {
  const { t } = useTranslation(['settings', 'common']);
  return (
    <div className="space-y-1.5">
      <label className="flex w-full cursor-pointer items-center gap-2 rounded-md border bg-muted/20 px-2.5 py-2 text-xs">
        <input
          type="checkbox"
          checked={global}
          onChange={(event) => onGlobalChange(event.target.checked)}
        />
        <Globe className="h-3.5 w-3.5 text-muted-foreground" />
        <span className="font-medium">{t('skills.global')}</span>
        <span className="text-muted-foreground">{t('skills.globalHint')}</span>
      </label>
      <div
        className={cn(
          'grid grid-cols-1 gap-1 sm:grid-cols-2',
          global && 'pointer-events-none opacity-50'
        )}
      >
        {options.map((agent) => (
          <label
            key={agent.value}
            className="flex w-full cursor-pointer items-center gap-2 rounded-md border px-2.5 py-1.5 text-xs"
          >
            <input
              type="checkbox"
              checked={global || Boolean(agents[agent.value])}
              disabled={global}
              onChange={(event) =>
                onToggleAgent(agent.value, event.target.checked)
              }
            />
            <AgentTypeIcon agentType={agent.value} className="h-4 w-4" />
            <span>{agent.label}</span>
          </label>
        ))}
      </div>
    </div>
  );
}

/* ── main component ──────────────────────────────────────── */

export function SkillsSettings() {
  const { t } = useTranslation(['settings', 'common']);
  const [searchParams, setSearchParams] = useSearchParams();
  const pluginId = searchParams.get('plugin');
  const agentOptions = useManagedAgentOptions('native_skills');
  const agentLabels = useMemo(
    () =>
      Object.fromEntries(agentOptions.map((item) => [item.value, item.label])),
    [agentOptions]
  );
  const [leftTab, setLeftTab] = useState<LeftTab>('market');
  const [selection, setSelection] = useState<Selection>(null);
  const [error, setError] = useState<string | null>(null);
  const [success, triggerSuccess] = useTemporaryFlag(2500);
  const [runningAction, setRunningAction] = useState<string | null>(null);
  const [pluginCatalog, setPluginCatalog] = useState<PluginControlItem | null>(
    null
  );
  const [pluginAssignmentOpen, setPluginAssignmentOpen] = useState(false);
  const [pluginAssignmentLoading, setPluginAssignmentLoading] = useState(false);
  const [pluginAgents, setPluginAgents] = useState<AgentsDraft>({});

  // Persisted display/hosting preferences (live below the local list).
  const [grouping, setGrouping] = useState<boolean>(
    () => localStorage.getItem('dimo.skills.grouping') !== 'false'
  );
  const [hostMode, setHostMode] = useState<HostMode>(
    () =>
      (localStorage.getItem('dimo.skills.hostMode') as HostMode | null) ??
      'copy'
  );
  const updateGrouping = (next: boolean) => {
    setGrouping(next);
    localStorage.setItem('dimo.skills.grouping', String(next));
    persistFrontendPreference('dimo.skills.grouping', next);
  };
  const updateHostMode = (next: HostMode) => {
    setHostMode(next);
    localStorage.setItem('dimo.skills.hostMode', next);
    persistFrontendPreference('dimo.skills.hostMode', next);
  };

  useEffect(() => {
    const handleStorage = (event: StorageEvent) => {
      if (event.key === 'dimo.skills.grouping') {
        setGrouping(localStorage.getItem(event.key) !== 'false');
      }
      if (event.key === 'dimo.skills.hostMode') {
        setHostMode(
          (localStorage.getItem(event.key) as HostMode | null) ?? 'copy'
        );
      }
    };
    window.addEventListener('storage', handleStorage);
    return () => window.removeEventListener('storage', handleStorage);
  }, []);

  // Local skills
  const [skills, setSkills] = useState<LocalSkill[]>([]);
  const [localLoading, setLocalLoading] = useState(false);
  const [localFilter, setLocalFilter] = useState('');
  const [content, setContent] = useState<string>('');
  const [contentLoading, setContentLoading] = useState(false);
  const [localGlobal, setLocalGlobal] = useState(false);
  const [localAgents, setLocalAgents] = useState<AgentsDraft>({});

  // Market leaderboard + detail
  const [marketQuery, setMarketQuery] = useState('');
  const [marketView, setMarketView] = useState<SkillMarketView>('all-time');
  const [searching, setSearching] = useState(false);
  const [results, setResults] = useState<SkillMarketItem[]>([]);

  // Inline install target state (for Market Detail right column)
  const [installGlobal, setInstallGlobal] = useState(true);
  const [installAgents, setInstallAgents] = useState<AgentsDraft>({});

  const link = hostMode === 'symlink';

  /* ── loaders ──────────────────────────────────────────── */

  const refreshLocal = useCallback(async (): Promise<LocalSkill[]> => {
    setLocalLoading(true);
    try {
      const list = await skillsMarketApi.scanLocal();
      setSkills(list);
      return list;
    } catch (err) {
      setError(errorMessage(err));
      return [];
    } finally {
      setLocalLoading(false);
    }
  }, []);

  useEffect(() => {
    void refreshLocal();
  }, [refreshLocal]);

  useEffect(() => {
    if (!pluginId) {
      setPluginAssignmentOpen(false);
      setPluginCatalog(null);
      return;
    }
    let alive = true;
    setPluginAssignmentOpen(true);
    setPluginAssignmentLoading(true);
    setError(null);
    void Promise.all([pluginControlApi.catalog(), skillsMarketApi.scanLocal()])
      .then(([catalog, localSkills]) => {
        if (!alive) return;
        const plugin = catalog.plugins.find((item) => item.id === pluginId);
        if (!plugin) {
          throw new Error(t('skills.pluginAssignmentNotFound', { pluginId }));
        }
        const skillIds = plugin.skills.map((skill) => skill.id);
        const draft = emptyAgents(agentOptions);
        for (const agent of agentOptions) {
          draft[agent.value] =
            skillIds.length > 0 &&
            skillIds.every((skillId) => {
              const hosted = localSkills.find((skill) => skill.id === skillId);
              return (
                hosted != null &&
                (hosted.global || hosted.apps.includes(agent.value))
              );
            });
        }
        setPluginCatalog(plugin);
        setPluginAgents(draft);
        setSkills(localSkills);
      })
      .catch((err) => {
        if (alive) setError(errorMessage(err));
      })
      .finally(() => {
        if (alive) setPluginAssignmentLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [agentOptions, pluginId, t]);

  const filtered = useMemo(() => {
    const query = localFilter.trim().toLowerCase();
    if (!query) return skills;
    return skills.filter(
      (skill) =>
        skill.id.toLowerCase().includes(query) ||
        (skill.description ?? '').toLowerCase().includes(query) ||
        skill.group.toLowerCase().includes(query)
    );
  }, [skills, localFilter]);

  // Group filtered skills by prefix for grouped display.
  const groups = useMemo(() => {
    const map = new Map<string, LocalSkill[]>();
    for (const skill of filtered) {
      const list = map.get(skill.group) ?? [];
      list.push(skill);
      map.set(skill.group, list);
    }
    return [...map.entries()].sort((a, b) => a[0].localeCompare(b[0]));
  }, [filtered]);

  const selectedSkill = useMemo(() => {
    if (selection?.kind !== 'local') return null;
    return skills.find((s) => s.id === selection.id) ?? null;
  }, [selection, skills]);

  // Load content + hosting state when the selected skill changes.
  useEffect(() => {
    if (!selectedSkill) return;
    setLocalGlobal(selectedSkill.global);
    setLocalAgents(agentsToDraft(agentOptions, selectedSkill.apps));
    setContent('');
    setContentLoading(true);
    let alive = true;
    void Promise.resolve(skillsMarketApi.readLocal(selectedSkill.id))
      .then((res) => {
        if (alive && res) setContent(res.content);
      })
      .catch((err) => {
        if (alive) setError(errorMessage(err));
      })
      .finally(() => {
        if (alive) setContentLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [agentOptions, selectedSkill]);

  const preview = useMemo(() => splitFrontmatter(content), [content]);

  const selectedMarket = useMemo(() => {
    if (selection?.kind !== 'market') return null;
    return results.find((r) => r.skill_id === selection.id) ?? null;
  }, [selection, results]);

  // Lazily fetch the skill detail (SKILL.md content / description) when a market skill is selected.
  const [marketDetailText, setMarketDetailText] = useState<string | null>(null);
  const [marketDescLoading, setMarketDescLoading] = useState(false);
  const marketSource = selectedMarket?.source ?? null;
  const marketSkillId = selectedMarket?.skill_id ?? null;

  useEffect(() => {
    if (!marketSource || !marketSkillId) return;
    setMarketDetailText(null);
    setMarketDescLoading(true);
    setInstallGlobal(true);
    setInstallAgents(emptyAgents(agentOptions, true));
    let alive = true;
    void Promise.resolve(
      skillsMarketApi.detail({ source: marketSource, skillId: marketSkillId })
    )
      .then((res) => {
        if (alive) {
          setMarketDetailText(res?.content ?? res?.description ?? null);
        }
      })
      .catch(() => {
        if (alive) setMarketDetailText(null);
      })
      .finally(() => {
        if (alive) setMarketDescLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [agentOptions, marketSource, marketSkillId]);

  /* ── market search ────────────────────────────────────── */

  const executeSearch = useCallback(
    async (queryOverride?: string, viewOverride?: SkillMarketView) => {
      const q = queryOverride ?? marketQuery;
      const v = viewOverride ?? marketView;
      setSearching(true);
      setError(null);
      try {
        const list =
          v === 'all-time'
            ? await skillsMarketApi.search(q)
            : await skillsMarketApi.search(q, v);
        setResults(list);
      } catch (err) {
        setError(errorMessage(err));
        setResults([]);
      } finally {
        setSearching(false);
      }
    },
    [marketQuery, marketView]
  );

  // Preload the popular list once when the settings page opens
  const preloadedRef = useRef(false);
  useEffect(() => {
    if (preloadedRef.current) return;
    preloadedRef.current = true;
    void executeSearch('', 'all-time');
  }, [executeSearch]);

  const handleViewChange = useCallback(
    (nextView: SkillMarketView) => {
      setMarketView(nextView);
      void executeSearch(marketQuery, nextView);
    },
    [executeSearch, marketQuery]
  );

  const confirmInstall = useCallback(async () => {
    if (!selectedMarket) return;
    const apps = installGlobal
      ? []
      : selectedAgents(agentOptions, installAgents);
    if (!installGlobal && apps.length === 0) {
      setError(t('skills.selectAgentError'));
      return;
    }
    setRunningAction('install');
    setError(null);
    try {
      const list = await skillsMarketApi.install({
        source: selectedMarket.source,
        skillId: selectedMarket.skill_id,
        global: installGlobal,
        apps,
        link,
      });
      setSkills(list);
      triggerSuccess();
      setLeftTab('local');
      setSelection({ kind: 'local', id: selectedMarket.skill_id });
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setRunningAction(null);
    }
  }, [
    selectedMarket,
    installGlobal,
    installAgents,
    agentOptions,
    link,
    triggerSuccess,
    t,
  ]);

  /* ── local hosting / uninstall ────────────────────────── */

  const applyHosting = useCallback(async () => {
    if (!selectedSkill) return;
    const apps = localGlobal ? [] : selectedAgents(agentOptions, localAgents);
    if (!localGlobal && apps.length === 0) {
      setError(t('skills.selectAgentError'));
      return;
    }
    setRunningAction(`host:${selectedSkill.id}`);
    setError(null);
    try {
      const list = await skillsMarketApi.setHosting({
        skillId: selectedSkill.id,
        global: localGlobal,
        apps,
        link,
      });
      setSkills(list);
      triggerSuccess();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setRunningAction(null);
    }
  }, [
    selectedSkill,
    localGlobal,
    localAgents,
    agentOptions,
    link,
    triggerSuccess,
    t,
  ]);

  const uninstall = useCallback(
    async (skillId: string) => {
      setRunningAction(`uninstall:${skillId}`);
      setError(null);
      try {
        const list = await skillsMarketApi.uninstall(skillId);
        setSkills(list);
        if (selection?.kind === 'local' && selection.id === skillId) {
          setSelection(null);
        }
        triggerSuccess();
      } catch (err) {
        setError(errorMessage(err));
      } finally {
        setRunningAction(null);
      }
    },
    [selection, triggerSuccess]
  );

  const closePluginAssignment = useCallback(() => {
    const next = new URLSearchParams(searchParams);
    next.delete('plugin');
    setSearchParams(next, { replace: true });
  }, [searchParams, setSearchParams]);

  const savePluginAssignment = useCallback(async () => {
    if (!pluginCatalog) return;
    setRunningAction('plugin-skills');
    setError(null);
    try {
      await pluginControlApi.configureAgents(
        pluginCatalog.id,
        false,
        selectedAgents(agentOptions, pluginAgents)
      );
      const list = await skillsMarketApi.scanLocal();
      setSkills(list);
      triggerSuccess();
      closePluginAssignment();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setRunningAction(null);
    }
  }, [
    agentOptions,
    closePluginAssignment,
    pluginAgents,
    pluginCatalog,
    triggerSuccess,
  ]);

  /* ── render ───────────────────────────────────────────── */

  return (
    <div className="flex h-full min-h-0 flex-col gap-4">
      {/* Top Header: left "Skill" title, right SegmentedControl */}
      <div className="chat-channel-heading shrink-0">
        <div className="chat-channel-heading__copy">
          <h2>
            <BookOpenText aria-hidden="true" />
            <span>{t('skills.title', 'Skill')}</span>
          </h2>
        </div>
        <div className="chat-channel-heading__actions">
          <SegmentedControl
            value={leftTab}
            onChange={(value) => {
              const next = value as LeftTab;
              setLeftTab(next);
              if (next === 'market' && selection?.kind === 'local') {
                setSelection(null);
              }
            }}
            label={t('skills.title', 'Skill')}
            size="sm"
            layout="hug"
            className="dsh-plugin-mode-segmented"
          >
            <SegmentedControlItem
              value="local"
              label={t('skills.localTab')}
              icon={<BookOpenText aria-hidden="true" />}
            />
            <SegmentedControlItem
              value="market"
              label={t('skills.marketTab')}
              icon={<Store aria-hidden="true" />}
            />
          </SegmentedControl>
        </div>
      </div>

      {leftTab === 'market' ? (
        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto">
          {error ? (
            <div className="shrink-0">
              <Alert variant="destructive">
                <AlertCircle className="h-4 w-4" />
                <AlertDescription>{error}</AlertDescription>
              </Alert>
            </div>
          ) : null}
          {success ? (
            <div className="shrink-0">
              <Alert variant="success">
                <CheckCircle2 className="h-4 w-4" />
                <AlertDescription className="font-medium">
                  {t('skills.operationSuccess')}
                </AlertDescription>
              </Alert>
            </div>
          ) : null}

          {selection?.kind === 'market' && selectedMarket ? (
            <MarketSkillDetailView
              item={selectedMarket}
              detailText={marketDetailText}
              detailLoading={marketDescLoading}
              global={installGlobal}
              agents={installAgents}
              options={agentOptions}
              onGlobalChange={setInstallGlobal}
              onToggleAgent={(agent, next) =>
                setInstallAgents((prev) => ({ ...prev, [agent]: next }))
              }
              hostMode={hostMode}
              onHostModeChange={updateHostMode}
              installing={runningAction === 'install'}
              onInstall={() => void confirmInstall()}
              onBack={() => setSelection(null)}
            />
          ) : (
            <MarketLeaderboardView
              query={marketQuery}
              onQueryChange={setMarketQuery}
              view={marketView}
              onViewChange={handleViewChange}
              searching={searching}
              onSearch={() => void executeSearch()}
              results={results}
              onSelect={(skillId) =>
                setSelection({ kind: 'market', id: skillId })
              }
            />
          )}
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 gap-4">
          {/* Left panel: Local skills */}
          <aside className="flex w-[340px] shrink-0 flex-col gap-3">
            <LocalListPanel
              groups={groups}
              count={filtered.length}
              grouping={grouping}
              loading={localLoading}
              filter={localFilter}
              onFilterChange={setLocalFilter}
              activeId={selection?.kind === 'local' ? selection.id : null}
              onSelect={(id) => setSelection({ kind: 'local', id })}
              onRefresh={() => void refreshLocal()}
              onToggleGrouping={updateGrouping}
              hostMode={hostMode}
              onHostModeChange={updateHostMode}
            />
          </aside>

          {/* Right panel: Local skill detail */}
          <section className="flex min-w-0 flex-1 flex-col overflow-hidden rounded-xl border bg-card">
            {error ? (
              <div className="shrink-0 px-4 pt-4">
                <Alert variant="destructive">
                  <AlertCircle className="h-4 w-4" />
                  <AlertDescription>{error}</AlertDescription>
                </Alert>
              </div>
            ) : null}
            {success ? (
              <div className="shrink-0 px-4 pt-4">
                <Alert variant="success">
                  <CheckCircle2 className="h-4 w-4" />
                  <AlertDescription className="font-medium">
                    {t('skills.operationSuccess')}
                  </AlertDescription>
                </Alert>
              </div>
            ) : null}

            <div className="min-h-0 flex-1 overflow-y-auto p-5">
              {selection?.kind === 'local' && selectedSkill ? (
                <LocalDetail
                  skill={selectedSkill}
                  contentLoading={contentLoading}
                  frontmatter={preview.frontmatter}
                  body={preview.body}
                  global={localGlobal}
                  agents={localAgents}
                  options={agentOptions}
                  agentLabels={agentLabels}
                  onGlobalChange={setLocalGlobal}
                  onToggleAgent={(agent, next) =>
                    setLocalAgents((prev) => ({ ...prev, [agent]: next }))
                  }
                  hostMode={hostMode}
                  applying={runningAction === `host:${selectedSkill.id}`}
                  removing={runningAction === `uninstall:${selectedSkill.id}`}
                  onApply={() => void applyHosting()}
                  onUninstall={() => void uninstall(selectedSkill.id)}
                />
              ) : (
                <Placeholder tab="local" />
              )}
            </div>
          </section>
        </div>
      )}

      <Dialog
        open={pluginAssignmentOpen}
        onOpenChange={(open) => {
          if (!open) closePluginAssignment();
        }}
        role="dialog"
        aria-modal="true"
        aria-labelledby="plugin-skill-assignment-title"
      >
        <DialogContent className="max-w-lg">
          <DialogHeader>
            <div className="mb-1 flex h-9 w-9 items-center justify-center rounded-lg bg-primary/10 text-primary">
              <Puzzle className="h-4 w-4" />
            </div>
            <DialogTitle id="plugin-skill-assignment-title">
              {t('skills.pluginAssignmentTitle', {
                name: pluginCatalog?.name ?? pluginId,
              })}
            </DialogTitle>
            <DialogDescription>
              {t('skills.pluginAssignmentDescription')}
            </DialogDescription>
          </DialogHeader>

          {pluginAssignmentLoading ? (
            <div className="flex items-center gap-2 py-5 text-sm text-muted-foreground">
              <Loader2 className="h-4 w-4 animate-spin" />
              {t('skills.pluginAssignmentLoading')}
            </div>
          ) : (
            <div className="space-y-4">
              <div className="space-y-1.5">
                <Label className="text-xs text-muted-foreground">
                  {t('skills.pluginSkills')}
                </Label>
                <div className="flex flex-wrap gap-1.5">
                  {pluginCatalog?.skills.map((skill) => (
                    <Badge key={skill.id} variant="secondary">
                      {skill.id}
                    </Badge>
                  ))}
                </div>
              </div>
              <div className="space-y-1.5">
                <Label className="text-xs text-muted-foreground">
                  {t('skills.assignAgents')}
                </Label>
                <div className="grid grid-cols-1 gap-1 sm:grid-cols-2">
                  {agentOptions.map((agent) => (
                    <label
                      key={agent.value}
                      className="flex cursor-pointer items-center gap-2 rounded-md border px-2.5 py-2 text-xs"
                    >
                      <input
                        type="checkbox"
                        aria-label={agent.label}
                        checked={Boolean(pluginAgents[agent.value])}
                        onChange={(event) =>
                          setPluginAgents((previous) => ({
                            ...previous,
                            [agent.value]: event.target.checked,
                          }))
                        }
                      />
                      <AgentTypeIcon
                        agentType={agent.value}
                        className="h-4 w-4"
                      />
                      <span>{agent.label}</span>
                    </label>
                  ))}
                </div>
                <p className="text-xs text-muted-foreground">
                  {t('skills.pluginAssignmentHint')}
                </p>
              </div>
            </div>
          )}

          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={closePluginAssignment}
              disabled={runningAction === 'plugin-skills'}
            >
              {t('common:cancel')}
            </Button>
            <Button
              type="button"
              onClick={() => void savePluginAssignment()}
              disabled={
                pluginAssignmentLoading ||
                pluginCatalog == null ||
                runningAction === 'plugin-skills'
              }
            >
              {runningAction === 'plugin-skills' ? (
                <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
              ) : null}
              {t('skills.savePluginAssignment')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}

/* ── market: leaderboard view ────────────────────────────── */

