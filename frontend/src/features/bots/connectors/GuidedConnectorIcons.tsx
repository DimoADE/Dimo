import {
  CheckSquare,
  GitPullRequest,
  Hash,
  Mail,
  MessageSquare,
  PlayCircle,
  FolderGit2,
  Search,
  ListTodo,
} from 'lucide-react';
import { cn } from '@/lib/utils';
import type { GuidedConnectorProviderId } from './guidedConnectorProviders';

export function GuidedProviderBrandIcon({
  providerId,
  className,
  colored = false,
}: {
  providerId: GuidedConnectorProviderId;
  className?: string;
  colored?: boolean;
}) {
  switch (providerId) {
    case 'google':
      if (colored) {
        return (
          <svg
            viewBox="0 0 24 24"
            className={cn('h-4 w-4', className)}
            aria-hidden="true"
          >
            <path
              fill="#4285F4"
              d="M22.56 12.25c0-.78-.07-1.53-.2-2.25H12v4.26h5.92a5.06 5.06 0 0 1-2.2 3.32v2.77h3.57c2.08-1.92 3.28-4.74 3.28-8.1z"
            />
            <path
              fill="#34A853"
              d="M12 23c2.97 0 5.46-.98 7.28-2.66l-3.57-2.77c-.98.66-2.23 1.06-3.71 1.06-2.86 0-5.29-1.93-6.16-4.53H2.18v2.84C3.99 20.53 7.7 23 12 23z"
            />
            <path
              fill="#FBBC05"
              d="M5.84 14.09c-.22-.66-.35-1.36-.35-2.09s.13-1.43.35-2.09V7.07H2.18C1.43 8.55 1 10.22 1 12s.43 3.45 1.18 4.93l2.85-2.22.81-.62z"
            />
            <path
              fill="#EA4335"
              d="M12 5.38c1.62 0 3.06.56 4.21 1.64l3.15-3.15C17.45 2.09 14.97 1 12 1 7.7 1 3.99 3.47 2.18 7.07l3.66 2.84c.87-2.6 3.3-4.53 6.16-4.53z"
            />
          </svg>
        );
      }
      return (
        <svg
          viewBox="0 0 24 24"
          className={cn('h-4 w-4', className)}
          aria-hidden="true"
        >
          <path
            fill="currentColor"
            d="M21.35 11.1h-9.18v2.92h5.27c-.23 1.48-1.69 4.34-5.27 4.34-3.17 0-5.76-2.63-5.76-5.86s2.59-5.86 5.76-5.86c1.81 0 3.02.77 3.71 1.43l2.53-2.44C16.79 4.1 14.69 3.2 12.17 3.2 7.16 3.2 3.1 7.26 3.1 12.5s4.06 9.3 9.07 9.3c5.23 0 8.71-3.68 8.71-8.86 0-.6-.07-1.05-.16-1.84z"
          />
        </svg>
      );
    case 'slack':
      return (
        <svg
          viewBox="0 0 24 24"
          className={cn('h-4 w-4', className)}
          aria-hidden="true"
        >
          <path
            fill="#E01E5A"
            d="M6.2 15.1a2.1 2.1 0 1 1-2.1-2.1h2.1v2.1zm1.05 0a2.1 2.1 0 1 1 4.2 0v5.25a2.1 2.1 0 1 1-4.2 0V15.1z"
          />
          <path
            fill="#36C5F0"
            d="M9.35 6.2a2.1 2.1 0 1 1 2.1-2.1v2.1h-2.1zm0 1.05a2.1 2.1 0 1 1 0 4.2H4.1a2.1 2.1 0 1 1 0-4.2h5.25z"
          />
          <path
            fill="#2EB67D"
            d="M17.8 9.35a2.1 2.1 0 1 1 2.1 2.1h-2.1v-2.1zm-1.05 0a2.1 2.1 0 1 1-4.2 0V4.1a2.1 2.1 0 1 1 4.2 0v5.25z"
          />
          <path
            fill="#ECB22E"
            d="M14.65 17.8a2.1 2.1 0 1 1-2.1 2.1v-2.1h2.1zm0-1.05a2.1 2.1 0 1 1 0-4.2h5.25a2.1 2.1 0 1 1 0 4.2h-5.25z"
          />
        </svg>
      );
    case 'linear':
      return (
        <svg
          viewBox="0 0 24 24"
          className={cn('h-4 w-4', className)}
          aria-hidden="true"
        >
          <path
            fill="currentColor"
            d="M3.15 13.72a9.16 9.16 0 0 0 7.13 7.13l-7.13-7.13zm-.24-2.5 9.87 9.87a9.2 9.2 0 0 0 1.88-.32L3.23 9.34a9.2 9.2 0 0 0-.32 1.88zm1.13-3.54 12.28 12.28a9.15 9.15 0 0 0 1.38-.95L4.99 6.3c-.36.43-.68.9-.95 1.38zm2.36-2.55L18.87 17.6A9.18 9.18 0 0 0 6.4 5.13z"
          />
        </svg>
      );
    case 'github':
      return (
        <svg
          viewBox="0 0 24 24"
          className={cn('h-4 w-4', className)}
          aria-hidden="true"
        >
          <path
            fill="currentColor"
            fillRule="evenodd"
            clipRule="evenodd"
            d="M12 2C6.48 2 2 6.58 2 12.24c0 4.52 2.87 8.35 6.84 9.7.5.1.68-.22.68-.49 0-.24-.01-.88-.01-1.73-2.78.62-3.37-1.37-3.37-1.37-.45-1.18-1.11-1.5-1.11-1.5-.91-.64.07-.63.07-.63 1 .07 1.53 1.06 1.53 1.06.9 1.57 2.36 1.12 2.94.85.09-.66.35-1.12.64-1.38-2.22-.26-4.56-1.14-4.56-5.06 0-1.12.39-2.03 1.03-2.75-.1-.26-.45-1.3.1-2.71 0 0 .84-.28 2.75 1.05A9.38 9.38 0 0 1 12 6.84c.85 0 1.71.12 2.51.35 1.91-1.33 2.75-1.05 2.75-1.05.55 1.41.2 2.45.1 2.71.64.72 1.03 1.63 1.03 2.75 0 3.93-2.34 4.8-4.57 5.05.36.32.68.94.68 1.9 0 1.38-.01 2.49-.01 2.83 0 .27.18.59.69.49A10.26 10.26 0 0 0 22 12.24C22 6.58 17.52 2 12 2z"
          />
        </svg>
      );
  }
}

export function GuidedServiceIcon({
  providerId,
  serviceId,
}: {
  providerId: GuidedConnectorProviderId;
  serviceId: string;
}) {
  if (providerId === 'google') {
    if (serviceId === 'gmail') {
      return (
        <span className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-[var(--border-subtle)] bg-[var(--surface-card)]">
          <svg viewBox="0 0 24 24" className="h-4 w-4" aria-hidden="true">
            <path
              fill="#EA4335"
              d="M4 6.5v11a1.5 1.5 0 0 0 1.5 1.5H7V10.5l5 3.75 5-3.75V19h1.5a1.5 1.5 0 0 0 1.5-1.5v-11A1.5 1.5 0 0 0 17.6 5.3L12 9.5 6.4 5.3A1.5 1.5 0 0 0 4 6.5z"
            />
            <path
              fill="#4285F4"
              d="M4 6.5V17.5A1.5 1.5 0 0 0 5.5 19H7V10.5L4 8.25V6.5z"
            />
            <path
              fill="#34A853"
              d="M20 6.5V17.5A1.5 1.5 0 0 1 18.5 19H17V10.5l3-2.25V6.5z"
            />
            <path
              fill="#FBBC05"
              d="M17 10.5V6.75l1.6-1.2A1.5 1.5 0 0 1 20 6.5v1.75l-3 2.25z"
            />
          </svg>
        </span>
      );
    }
    if (serviceId === 'calendar') {
      return (
        <span className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-[var(--border-subtle)] bg-[var(--surface-card)]">
          <svg viewBox="0 0 24 24" className="h-4 w-4" aria-hidden="true">
            <rect x="4" y="4" width="16" height="16" rx="3" fill="#4285F4" />
            <rect x="7" y="7" width="10" height="10" rx="1.5" fill="#FFFFFF" />
            <path fill="#34A853" d="M17 17h3v-3h-3z" />
            <path fill="#FBBC05" d="M4 17h3v3H5.5A1.5 1.5 0 0 1 4 18.5V17z" />
            <path fill="#EA4335" d="M17 4h1.5A1.5 1.5 0 0 1 20 5.5V7h-3V4z" />
            <text
              x="12"
              y="14.6"
              textAnchor="middle"
              fontSize="7"
              fontWeight="700"
              fill="#1A73E8"
              fontFamily="system-ui, sans-serif"
            >
              31
            </text>
          </svg>
        </span>
      );
    }
    if (serviceId === 'drive') {
      return (
        <span className="inline-flex shrink-0 items-center -space-x-2">
          <span className="inline-flex h-8 w-8 items-center justify-center rounded-full border border-[var(--border-subtle)] bg-[var(--surface-card)]">
            <svg viewBox="0 0 24 24" className="h-4 w-4" aria-hidden="true">
              <path fill="#0F9D58" d="M8.5 4.5 3 14l2.75 4.75 5.5-9.5z" />
              <path fill="#FFC107" d="M15.5 4.5h-7l5.5 9.5h7z" />
              <path fill="#4285F4" d="M8.5 14 5.75 18.75h12.5L21 14z" />
            </svg>
          </span>
          <span className="inline-flex h-8 w-8 items-center justify-center rounded-full border border-[var(--border-subtle)] bg-[var(--surface-card)]">
            <svg viewBox="0 0 24 24" className="h-3.5 w-3.5" aria-hidden="true">
              <path
                fill="#4285F4"
                d="M6 3h8l4 4v14a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z"
              />
              <path
                fill="#FFFFFF"
                d="M8 11h8v1.5H8zm0 3h8v1.5H8zm0 3h5v1.5H8z"
              />
            </svg>
          </span>
          <span className="inline-flex h-8 w-8 items-center justify-center rounded-full border border-[var(--border-subtle)] bg-[var(--surface-card)]">
            <svg viewBox="0 0 24 24" className="h-3.5 w-3.5" aria-hidden="true">
              <path
                fill="#0F9D58"
                d="M6 3h8l4 4v14a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z"
              />
              <path
                fill="#FFFFFF"
                d="M8 11h8v6H8v-6zm1.5 1.5v1h2v-1h-2zm3 0v1h2v-1h-2zm-3 2v1h2v-1h-2zm3 0v1h2v-1h-2z"
              />
            </svg>
          </span>
        </span>
      );
    }
  }

  const iconClass = 'h-4 w-4 text-foreground';
  const wrap = (node: React.ReactNode) => (
    <span className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-[var(--border-subtle)] bg-[var(--surface-card)]">
      {node}
    </span>
  );

  if (providerId === 'slack') {
    if (serviceId === 'channels_read')
      return wrap(<Hash className={iconClass} />);
    if (serviceId === 'chat_write')
      return wrap(<MessageSquare className={iconClass} />);
    return wrap(<Search className={iconClass} />);
  }
  if (providerId === 'linear') {
    if (serviceId === 'read') return wrap(<ListTodo className={iconClass} />);
    return wrap(<CheckSquare className={iconClass} />);
  }
  if (providerId === 'github') {
    if (serviceId === 'repo_read')
      return wrap(<FolderGit2 className={iconClass} />);
    if (serviceId === 'issues_prs')
      return wrap(<GitPullRequest className={iconClass} />);
    return wrap(<PlayCircle className={iconClass} />);
  }
  return wrap(<Mail className={iconClass} />);
}
