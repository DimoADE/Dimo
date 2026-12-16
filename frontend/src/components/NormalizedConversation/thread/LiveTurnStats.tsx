import { useEffect, useMemo, useRef, useState } from 'react';
import { useSurfaceVisible } from '@/contexts/SurfaceVisibilityContext';
import { TurnStats, type TurnStatsProps } from './TurnStats';
import { liveElapsedMs } from './turnClock';

export type LiveTurnStatsProps = Omit<TurnStatsProps, 'live' | 'stats'> & {
  stats?: TurnStatsProps['stats'];
  startedAt?: string | null;
};

export function LiveTurnStats({
  stats,
  startedAt,
  ...props
}: LiveTurnStatsProps) {
  const surfaceVisible = useSurfaceVisible();
  const [nowMs, setNowMs] = useState(() => Date.now());
  const wasVisibleRef = useRef(surfaceVisible);

  useEffect(() => {
    const wasVisible = wasVisibleRef.current;
    wasVisibleRef.current = surfaceVisible;
    if (!surfaceVisible) return;
    if (!wasVisible) {
      setNowMs(Date.now());
    }
    const interval = window.setInterval(() => {
      if (
        typeof document !== 'undefined' &&
        document.visibilityState === 'hidden'
      ) {
        return;
      }
      setNowMs(Date.now());
    }, 1000);
    return () => window.clearInterval(interval);
  }, [surfaceVisible]);

  const liveStats = useMemo(
    () => ({
      ...stats,
      elapsedMs: liveElapsedMs(startedAt, nowMs, stats?.elapsedMs),
    }),
    [nowMs, startedAt, stats]
  );

  return <TurnStats {...props} stats={liveStats} live />;
}
