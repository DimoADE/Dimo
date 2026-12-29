import { configuredBackendTransport } from '@/lib/backendTransport';

export interface SessionMcpServerView {
  name: string;
  displayName: string;
  source: 'plugin' | 'local' | string;
  transport: 'plugin' | 'stdio' | 'http' | 'sse' | string;
  status:
    | 'connected'
    | 'disabled'
    | 'needs_auth'
    | 'failed'
    | 'stopped'
    | string;
  enabled: boolean;
  toolCount: number;
  tools: string[];
  url?: string | null;
  error?: string | null;
  pluginId?: string | null;
}

export interface SessionMcpStatusReport {
  conversationId: string;
  servers: SessionMcpServerView[];
  connectedCount: number;
  totalCount: number;
}

export interface SanitizedMcpAppCsp {
  connectDomains: string[];
  resourceDomains: string[];
  frameDomains: string[];
  baseUriDomains: string[];
}

export interface SessionMcpAppResource {
  uri: string;
  mimeType: string;
  html: string;
  csp: SanitizedMcpAppCsp;
  prefersBorder: boolean;
  title?: string | null;
}

export const sessionMcpApi = {
  async getStatus(conversationId: string): Promise<SessionMcpStatusReport> {
    return (await configuredBackendTransport.call('session_mcp_status', {
      request: { conversationId },
    })) as SessionMcpStatusReport;
  },

  async toggleServer(params: {
    conversationId: string;
    serverName: string;
    enabled: boolean;
    pluginId?: string | null;
  }): Promise<SessionMcpStatusReport> {
    return (await configuredBackendTransport.call('session_mcp_toggle_server', {
      request: params,
    })) as SessionMcpStatusReport;
  },

  async reconnectServer(params: {
    conversationId: string;
    serverName: string;
    source?: string;
  }): Promise<SessionMcpStatusReport> {
    return (await configuredBackendTransport.call(
      'session_mcp_reconnect_server',
      {
        request: params,
      }
    )) as SessionMcpStatusReport;
  },

  async readResource(params: {
    serverName: string;
    resourceUri: string;
    conversationId?: string | null;
  }): Promise<SessionMcpAppResource> {
    return (await configuredBackendTransport.call('session_mcp_read_resource', {
      request: params,
    })) as SessionMcpAppResource;
  },
};
