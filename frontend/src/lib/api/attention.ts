import type { AttentionDismissArgs, AttentionInbox } from 'shared/types';

import { backendCall } from './base';

export const attentionApi = {
  list(): Promise<AttentionInbox> {
    return backendCall<AttentionInbox>('attention_inbox_list');
  },
  dismiss(args: AttentionDismissArgs): Promise<null> {
    return backendCall<null>('attention_inbox_dismiss', args);
  },
};
