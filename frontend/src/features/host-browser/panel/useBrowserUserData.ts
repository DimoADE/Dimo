import { useCallback, useEffect, useState, type MutableRefObject } from 'react';
import type { TFunction } from 'i18next';
import { toast } from '@/components/ui/toast';
import { getInvokeErrorMessage } from '@/lib/errors';
import type {
  BrowserBookmarkItem,
  BrowserCredentialSummary,
  BrowserFrequentHistoryItem,
} from '../BrowserUserDataControls';
import { completeBrowserAddress } from '../completeAddress';
import { faviconFor, provisionalTitle } from './browserHelpers';
import type { BrowserDispatchFn, BrowserTab } from './types';

interface UseBrowserUserDataOptions {
  dispatch: BrowserDispatchFn;
  activeProfileId: string;
  activeProfileIdRef: MutableRefObject<string>;
  tab: BrowserTab | null;
  tabIdRef: MutableRefObject<string | null>;
  currentUrl: string;
  t: TFunction<'panels'>;
}

export function useBrowserUserData({
  dispatch,
  activeProfileId,
  activeProfileIdRef,
  tab,
  tabIdRef,
  currentUrl,
  t,
}: UseBrowserUserDataOptions) {
  const [frequentHistory, setFrequentHistory] = useState<
    BrowserFrequentHistoryItem[]
  >([]);
  const [bookmarks, setBookmarks] = useState<BrowserBookmarkItem[]>([]);
  const [matchingCredentials, setMatchingCredentials] = useState<
    BrowserCredentialSummary[]
  >([]);
  const [fillingCredentialId, setFillingCredentialId] = useState<string | null>(
    null
  );

  const loadUserDataProfile = useCallback(
    async (profileId: string) => {
      if (!profileId || profileId === 'ephemeral') {
        setFrequentHistory([]);
        setBookmarks([]);
        return;
      }
      try {
        const [histRes, bmRes] = await Promise.all([
          dispatch('userdata.history.list', { profileId, limit: 200 }).catch(
            () => null
          ),
          dispatch('userdata.bookmarks.list', { profileId }).catch(() => null),
        ]);
        if (profileId !== activeProfileIdRef.current) return;
        const hist = (histRes as { history?: unknown } | null)?.history;
        if (Array.isArray(hist)) {
          setFrequentHistory(hist as BrowserFrequentHistoryItem[]);
        }
        const bms = (bmRes as { bookmarks?: unknown } | null)?.bookmarks;
        if (Array.isArray(bms)) {
          setBookmarks(bms as BrowserBookmarkItem[]);
        }
      } catch {
        // Ignore transient or mocked transport rejections
      }
    },
    [activeProfileIdRef, dispatch]
  );

  const loadMatchingCredentials = useCallback(
    async (profileId: string, url: string) => {
      const trimmedUrl = url.trim();
      if (
        !profileId ||
        profileId === 'ephemeral' ||
        !/^https?:\/\//i.test(trimmedUrl)
      ) {
        setMatchingCredentials([]);
        return;
      }
      try {
        const res = await dispatch('userdata.credentials.list', {
          profileId,
          url: trimmedUrl,
        });
        if (profileId !== activeProfileIdRef.current) return;
        const list = (res as { credentials?: unknown } | null)?.credentials;
        setMatchingCredentials(
          Array.isArray(list) ? (list as BrowserCredentialSummary[]) : []
        );
      } catch {
        setMatchingCredentials([]);
      }
    },
    [activeProfileIdRef, dispatch]
  );

  useEffect(() => {
    setFrequentHistory([]);
    setBookmarks([]);
    setMatchingCredentials([]);
    void loadUserDataProfile(activeProfileId);
  }, [activeProfileId, loadUserDataProfile]);

  useEffect(() => {
    if (!tab?.tabId || !tab.url) {
      setMatchingCredentials([]);
      return;
    }
    void loadMatchingCredentials(activeProfileId, tab.url);
  }, [activeProfileId, loadMatchingCredentials, tab?.tabId, tab?.url]);

  useEffect(() => {
    const onUserDataChanged = () => {
      void loadUserDataProfile(activeProfileIdRef.current);
      if (tabIdRef.current && tab?.url) {
        void loadMatchingCredentials(activeProfileIdRef.current, tab.url);
      }
    };
    const onWindowFocus = () => {
      void loadUserDataProfile(activeProfileIdRef.current);
    };
    window.addEventListener('dimo:browser-userdata-changed', onUserDataChanged);
    window.addEventListener('focus', onWindowFocus);
    return () => {
      window.removeEventListener(
        'dimo:browser-userdata-changed',
        onUserDataChanged
      );
      window.removeEventListener('focus', onWindowFocus);
    };
  }, [
    activeProfileIdRef,
    loadMatchingCredentials,
    loadUserDataProfile,
    tab?.url,
    tabIdRef,
  ]);

  const handleAddBookmarkCurrent = () => {
    const targetUrl = completeBrowserAddress(currentUrl);
    if (!targetUrl) {
      toast.error(t('browserPanel.badAddress'));
      return;
    }
    const profileId = activeProfileIdRef.current;
    void dispatch('userdata.bookmarks.add', {
      profileId,
      url: targetUrl,
      title: tab?.title || provisionalTitle(targetUrl) || targetUrl,
      favicon: faviconFor(targetUrl),
    })
      .then(() => {
        toast.success(t('browserPanel.bookmarkAdded'));
        window.dispatchEvent(new CustomEvent('dimo:browser-userdata-changed'));
        return loadUserDataProfile(profileId);
      })
      .catch((cause: unknown) => {
        toast.error(getInvokeErrorMessage(cause));
      });
  };

  const handleRemoveBookmark = (id?: string, url?: string) => {
    const profileId = activeProfileIdRef.current;
    void dispatch('userdata.bookmarks.remove', {
      profileId,
      ...(id ? { id } : {}),
      ...(url ? { url } : {}),
    })
      .then(() => {
        toast.success(t('browserPanel.bookmarkRemoved'));
        window.dispatchEvent(new CustomEvent('dimo:browser-userdata-changed'));
        return loadUserDataProfile(profileId);
      })
      .catch((cause: unknown) => {
        toast.error(getInvokeErrorMessage(cause));
      });
  };

  const handleFillCredential = async (credentialId: string) => {
    const tabId = tabIdRef.current;
    if (!tabId) return;
    setFillingCredentialId(credentialId);
    try {
      const outcome = (await dispatch('userdata.credentials.fill', {
        tabId,
        credentialId,
        profileId: activeProfileIdRef.current,
      })) as {
        ok?: boolean;
        filledUsername?: boolean;
        filledPassword?: boolean;
      };
      if (outcome?.ok && (outcome.filledUsername || outcome.filledPassword)) {
        toast.success(t('browserPanel.autofillSuccess'));
      } else {
        toast.error(t('browserPanel.autofillNoField'));
      }
    } catch (cause) {
      toast.error(getInvokeErrorMessage(cause));
    } finally {
      setFillingCredentialId(null);
    }
  };

  return {
    frequentHistory,
    bookmarks,
    matchingCredentials,
    fillingCredentialId,
    handleAddBookmarkCurrent,
    handleRemoveBookmark,
    handleFillCredential,
  };
}
