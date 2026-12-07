import { hostRequestJson } from './hostHttp';

export type SecretDeliveryMode = 'secret_ref' | 'file';

export interface SecretFieldSpec {
  id: string;
  label: string;
  description?: string | null;
  required: boolean;
  placeholder?: string | null;
  delivery: SecretDeliveryMode;
}

export interface SecretRequestSpec {
  title: string;
  reason?: string | null;
  fields: SecretFieldSpec[];
}

export interface PendingSecretRequest {
  request_id: string;
  conversation_id: string;
  spec: SecretRequestSpec;
  created_at: string;
  expires_at: string;
}

export type DeliveredSecretField =
  | {
      delivery: 'secret_ref';
      field_id: string;
      secret_ref: string;
      expires_at: string;
    }
  | {
      delivery: 'file';
      field_id: string;
      file_path: string;
      trailing_newline: boolean;
      expires_at: string;
    }
  | {
      delivery: 'omitted';
      field_id: string;
    };

export interface SecretResolutionSummary {
  request_id: string;
  conversation_id: string;
  fields: DeliveredSecretField[];
}

type PendingSecretListResponse =
  | PendingSecretRequest[]
  | {
      requests?: PendingSecretRequest[];
      pending?: PendingSecretRequest[];
    };

export async function listPendingSecretRequests(
  conversationId: string
): Promise<PendingSecretRequest[]> {
  const query = encodeURIComponent(conversationId);
  const data = await hostRequestJson<PendingSecretListResponse>(
    `/api/v1/secrets/pending?conversation_id=${query}`
  );
  if (Array.isArray(data)) {
    return data;
  }
  if (data && Array.isArray(data.requests)) {
    return data.requests;
  }
  if (data && Array.isArray(data.pending)) {
    return data.pending;
  }
  return [];
}

type SubmitSecretResponse =
  | SecretResolutionSummary
  | {
      summary?: SecretResolutionSummary;
    };

export async function submitSecretRequest(
  requestId: string,
  values: Record<string, string>
): Promise<SecretResolutionSummary> {
  const data = await hostRequestJson<SubmitSecretResponse>(
    `/api/v1/secrets/${encodeURIComponent(requestId)}/submit`,
    {
      method: 'POST',
      body: { values },
    }
  );
  if (data && 'summary' in data && data.summary) {
    return data.summary;
  }
  return data as SecretResolutionSummary;
}

export async function declineSecretRequest(requestId: string): Promise<void> {
  await hostRequestJson<unknown>(
    `/api/v1/secrets/${encodeURIComponent(requestId)}/decline`,
    {
      method: 'POST',
    }
  );
}
