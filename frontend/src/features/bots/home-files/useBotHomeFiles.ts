import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type {
  BotHomeFileContent,
  BotHomeFileEntry,
  BotRecord,
} from 'shared/types';

import { useBackendTransport } from '@/lib/transport';

export interface BotBundleExportResult {
  botId: string;
  archivePath: string;
  fileCount: number;
  sha256: string;
}

export interface ExportBotBundleInput {
  destZipPath?: string | null;
}

export interface ImportBotBundleInput {
  archivePath: string;
  overrideSlug?: string | null;
  overrideName?: string | null;
}

export interface SaveBotHomeFileInput {
  relativePath: string;
  content: string;
}

export const botHomeFilesKeys = {
  all: (botId: string) => ['bot_v2', 'home_files', botId] as const,
  list: (botId: string, subdir: string | null = null) =>
    ['bot_v2', 'home_files', botId, 'list', subdir ?? ''] as const,
  file: (botId: string, relativePath: string | null) =>
    ['bot_v2', 'home_files', botId, 'file', relativePath ?? ''] as const,
};

export function useBotHomeFileList(
  botId: string,
  subdir: string | null = null
) {
  const transport = useBackendTransport();

  return useQuery<BotHomeFileEntry[]>({
    queryKey: botHomeFilesKeys.list(botId, subdir),
    enabled: Boolean(botId),
    queryFn: async () => {
      const payload = subdir ? { botId, subdir } : { botId };
      return (await transport.call(
        'bot_v2.home_list_files',
        payload
      )) as BotHomeFileEntry[];
    },
  });
}

export function useBotHomeFileContent(
  botId: string,
  relativePath: string | null
) {
  const transport = useBackendTransport();

  return useQuery<BotHomeFileContent>({
    queryKey: botHomeFilesKeys.file(botId, relativePath),
    enabled: Boolean(botId && relativePath),
    queryFn: async () => {
      return (await transport.call('bot_v2.home_read_file', {
        botId,
        relativePath: relativePath ?? '',
      })) as BotHomeFileContent;
    },
  });
}

export function useSaveBotHomeFile(botId: string) {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  return useMutation<BotHomeFileContent, Error, SaveBotHomeFileInput>({
    mutationFn: async ({ relativePath, content }) => {
      return (await transport.call('bot_v2.home_write_file', {
        botId,
        relativePath,
        content,
      })) as BotHomeFileContent;
    },
    onSuccess: (saved) => {
      queryClient.setQueryData(
        botHomeFilesKeys.file(botId, saved.relativePath),
        saved
      );
      void queryClient.invalidateQueries({
        queryKey: botHomeFilesKeys.all(botId),
      });
      if (
        saved.relativePath === 'MEMORY.md' ||
        saved.relativePath === 'SOUL.md' ||
        saved.relativePath.startsWith('memory/')
      ) {
        void queryClient.invalidateQueries({
          queryKey: ['bot_v2', 'memory', botId],
        });
      }
    },
  });
}

export function useDeleteBotHomeFile(botId: string) {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  return useMutation<boolean, Error, { relativePath: string }>({
    mutationFn: async ({ relativePath }) => {
      return Boolean(
        await transport.call('bot_v2.home_delete_file', {
          botId,
          relativePath,
        })
      );
    },
    onSuccess: (_deleted, { relativePath }) => {
      queryClient.removeQueries({
        queryKey: botHomeFilesKeys.file(botId, relativePath),
      });
      void queryClient.invalidateQueries({
        queryKey: botHomeFilesKeys.all(botId),
      });
      if (
        relativePath === 'MEMORY.md' ||
        relativePath === 'SOUL.md' ||
        relativePath.startsWith('memory/')
      ) {
        void queryClient.invalidateQueries({
          queryKey: ['bot_v2', 'memory', botId],
        });
      }
    },
  });
}

export function useExportBotBundle(botId: string) {
  const transport = useBackendTransport();

  return useMutation<BotBundleExportResult, Error, ExportBotBundleInput | void>(
    {
      mutationFn: async (input) => {
        const destZipPath = input?.destZipPath?.trim() || null;
        return (await transport.call('bot_v2.export_bundle', {
          botId,
          ...(destZipPath ? { destZipPath } : {}),
        })) as BotBundleExportResult;
      },
    }
  );
}

export function useImportBotBundle(botId?: string) {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  return useMutation<BotRecord, Error, ImportBotBundleInput>({
    mutationFn: async ({ archivePath, overrideSlug, overrideName }) => {
      return (await transport.call('bot_v2.import_bundle', {
        archivePath: archivePath.trim(),
        overrideSlug: overrideSlug?.trim() || null,
        overrideName: overrideName?.trim() || null,
      })) as BotRecord;
    },
    onSuccess: (importedBot) => {
      void queryClient.invalidateQueries({ queryKey: ['bot_v2', 'bots'] });
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'list', 'for-groups'],
      });
      if (botId) {
        void queryClient.invalidateQueries({
          queryKey: botHomeFilesKeys.all(botId),
        });
      }
      if (importedBot?.id) {
        void queryClient.invalidateQueries({
          queryKey: botHomeFilesKeys.all(importedBot.id),
        });
      }
    },
  });
}
