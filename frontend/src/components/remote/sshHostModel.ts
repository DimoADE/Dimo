import type {
  HostClientProfile,
  SshHistoryRecord,
  SshProvisionJob,
  SshTargetInput,
} from '@/lib/api';

export const SSH_STEP_IDS = [
  'login',
  'probe',
  'download',
  'install',
  'start',
  'tunnel',
  'connect',
] as const;

export type SshStepId = (typeof SSH_STEP_IDS)[number];

export type SshErrorKind =
  | 'hostKey'
  | 'auth'
  | 'refused'
  | 'unreachable'
  | 'missingSsh'
  | 'glibc'
  | 'unsupported'
  | 'download'
  | 'install'
  | 'start'
  | 'tunnel'
  | 'cancelled'
  | 'generic';

export function classifySshError(
  raw: string | null | undefined,
  step?: string | null
): SshErrorKind {
  const message = String(raw || '').trim();
  const lower = message.toLowerCase();
  if (!message) return 'generic';
  if (lower === 'cancelled' || lower.includes('cancelled')) return 'cancelled';
  if (
    lower.includes('host key verification failed') ||
    lower.includes('remote host identification has changed') ||
    lower.includes('offending')
  ) {
    return 'hostKey';
  }
  if (
    lower.includes('permission denied') ||
    lower.includes('authentication failed') ||
    lower.includes('too many authentication failures') ||
    lower.includes('incorrect password')
  ) {
    return 'auth';
  }
  if (lower.includes('connection refused')) return 'refused';
  if (
    lower.includes('could not resolve hostname') ||
    lower.includes('name or service not known') ||
    lower.includes('no route to host') ||
    lower.includes('network is unreachable') ||
    lower.includes('operation timed out') ||
    lower.includes('connection timed out') ||
    lower.includes('timed out')
  ) {
    return 'unreachable';
  }
  if (
    lower.includes('openssh') ||
    lower.includes('enoent') ||
    lower.includes('not found')
  ) {
    if (lower.includes('ssh')) return 'missingSsh';
  }
  if (lower.includes('glibc')) return 'glibc';
  if (
    lower.includes('unsupported platform') ||
    lower.includes('unsupported arch') ||
    lower.includes('unsupported os')
  ) {
    return 'unsupported';
  }
  if (step === 'download' || lower.includes('download')) return 'download';
  if (step === 'install') return 'install';
  if (step === 'start') return 'start';
  if (step === 'tunnel' || lower.includes('forward')) return 'tunnel';
  return 'generic';
}

export function formatElapsed(ms: number): string {
  const totalSec = Math.max(0, Math.floor(ms / 1000));
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  return `${mins}:${secs.toString().padStart(2, '0')}`;
}

export function jobProgress(job: SshProvisionJob | null): number {
  if (!job) return 0;
  if (job.status === 'completed') return 100;
  const total = SSH_STEP_IDS.length;
  const steps = Array.isArray(job.steps) ? job.steps : [];
  let done = 0;
  let running = 0;
  for (const step of steps) {
    if (step.state === 'done' || step.state === 'skipped') {
      done += 1;
    } else if (step.state === 'running') {
      running += 1;
    }
  }
  const pct = Math.round(((done + running * 0.4) / total) * 100);
  return Math.max(4, Math.min(96, pct));
}

export function jobStepState(
  job: SshProvisionJob | null,
  stepId: SshStepId
): 'pending' | 'running' | 'done' | 'skipped' | 'failed' {
  if (!job) return 'pending';
  const found = job.steps?.find((item) => item.id === stepId);
  if (!found) return 'pending';
  if (
    found.state === 'running' ||
    found.state === 'done' ||
    found.state === 'skipped' ||
    found.state === 'failed'
  ) {
    return found.state;
  }
  return 'pending';
}

export function historyIdentity(entry: SshHistoryRecord): string {
  const port = entry.port && entry.port > 0 ? entry.port : 22;
  const portPart = port === 22 ? '' : `:${port}`;
  const jumpPart = entry.jump?.trim() ? ` via ${entry.jump.trim()}` : '';
  return `${entry.user}@${entry.host}${portPart}${jumpPart}`;
}

export function historyTitle(entry: SshHistoryRecord): string {
  const name = entry.name?.trim();
  if (name) return name;
  return entry.user && entry.host
    ? `${entry.user}@${entry.host}`
    : entry.host || '';
}

export function formatHistoryWhen(at: number): string {
  if (!Number.isFinite(at) || at <= 0) return '';
  try {
    return new Date(at).toLocaleString();
  } catch {
    return '';
  }
}

export function extractSshTargetFromProfile(
  profile: Pick<HostClientProfile, 'name' | 'provision'>
): Partial<SshTargetInput> | null {
  const provision = profile.provision;
  if (!provision || typeof provision !== 'object') return null;
  const host = typeof provision.host === 'string' ? provision.host.trim() : '';
  const user = typeof provision.user === 'string' ? provision.user.trim() : '';
  if (!host && !user) return null;
  const rawPort = Number(provision.port);
  const port =
    Number.isInteger(rawPort) && rawPort >= 1 && rawPort <= 65535
      ? rawPort
      : 22;
  const jump = typeof provision.jump === 'string' ? provision.jump.trim() : '';
  const dataDir =
    typeof provision.dataDir === 'string' ? provision.dataDir.trim() : '';
  return {
    name: profile.name?.trim() || host,
    host,
    port,
    user,
    jump,
    dataDir,
  };
}
