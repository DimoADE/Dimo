import { hostRequestJson, resolveHostOrigin } from './hostHttp';

export type McpOAuthScope = 'mcp:read' | 'mcp:operate' | 'mcp:full';

export interface McpOAuthGrantSummary {
  grant_id: string;
  client_id: string;
  client_name: string;
  scope: McpOAuthScope;
  created_at: string;
  last_used_at: string | null;
  last_rotated_at: string;
  access_token_expires_at: string;
  revoked_at: string | null;
  active: boolean;
}

export interface PendingAuthorizationSummary {
  request_id: string;
  client_id: string;
  client_name: string;
  redirect_uri: string;
  requested_scope: McpOAuthScope;
  state: string | null;
  resource: string | null;
  created_at: string;
  expires_at: string;
}

type GrantsListResponse =
  | McpOAuthGrantSummary[]
  | {
      grants?: McpOAuthGrantSummary[];
    };

export function getExternalMcpEndpointUrl(origin?: string): string {
  const normalized = (origin ?? resolveHostOrigin()).replace(/\/+$/, '');
  return `${normalized}/mcp`;
}

export async function listMcpOAuthGrants(): Promise<McpOAuthGrantSummary[]> {
  const data = await hostRequestJson<GrantsListResponse>(
    '/api/v1/mcp-oauth/grants'
  );
  if (Array.isArray(data)) {
    return data;
  }
  if (data && Array.isArray(data.grants)) {
    return data.grants;
  }
  return [];
}

export async function revokeMcpOAuthGrant(grantId: string): Promise<void> {
  await hostRequestJson<unknown>(
    `/api/v1/mcp-oauth/grants/${encodeURIComponent(grantId)}`,
    {
      method: 'DELETE',
    }
  );
}
