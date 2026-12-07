use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tokio::task::AbortHandle;
use uuid::Uuid;

pub const DEFAULT_INPUT_EDIT_LEASE: Duration = Duration::from_secs(90);
pub const MAX_INPUT_EDIT_LEASE: Duration = Duration::from_secs(300);

#[derive(Debug)]
struct EditLockEntry {
    expires_at: Instant,
    wakeup: Option<AbortHandle>,
}

impl EditLockEntry {
    fn new(expires_at: Instant) -> Self {
        Self {
            expires_at,
            wakeup: None,
        }
    }

    fn abort_wakeup(&mut self) {
        if let Some(handle) = self.wakeup.take() {
            handle.abort();
        }
    }
}

fn prune_expired(entries: &mut HashMap<Uuid, EditLockEntry>, now: Instant) {
    entries.retain(|_, item| {
        if item.expires_at > now {
            true
        } else {
            item.abort_wakeup();
            false
        }
    });
}

/// Tracks queued and scheduled conversation inputs currently being edited by a
/// client so queue dispatch and delayed promotion never claim or jump past them.
#[derive(Debug, Clone, Default)]
pub struct ConversationInputEditLocks {
    inner: Arc<Mutex<HashMap<Uuid, HashMap<Uuid, EditLockEntry>>>>,
}

impl ConversationInputEditLocks {
    pub fn new() -> Self {
        Self::default()
    }

    /// Acquires or renews an edit hold for `(conversation_id, input_id)`.
    /// Any previously scheduled wakeup timer for this input is aborted.
    pub fn lock(&self, conversation_id: Uuid, input_id: Uuid, lease: Duration) -> Instant {
        let clamped = lease.clamp(Duration::from_secs(1), MAX_INPUT_EDIT_LEASE);
        let now = Instant::now();
        let expires_at = now + clamped;
        let mut guard = self.inner.lock().expect("input_edit_locks lock");
        let entry = guard.entry(conversation_id).or_default();
        prune_expired(entry, now);
        if let Some(mut previous) = entry.insert(input_id, EditLockEntry::new(expires_at)) {
            previous.abort_wakeup();
        }
        expires_at
    }

    /// Associates a wakeup timer task with the active edit hold for
    /// `(conversation_id, input_id)`. If the hold was already renewed or
    /// released, `handle` is aborted immediately; otherwise any older handle on
    /// the entry is aborted and replaced.
    pub fn set_wakeup(
        &self,
        conversation_id: Uuid,
        input_id: Uuid,
        expires_at: Instant,
        handle: AbortHandle,
    ) {
        let mut guard = self.inner.lock().expect("input_edit_locks lock");
        let Some(item) = guard
            .get_mut(&conversation_id)
            .and_then(|entry| entry.get_mut(&input_id))
        else {
            handle.abort();
            return;
        };
        if item.expires_at != expires_at {
            handle.abort();
            return;
        }
        if let Some(previous) = item.wakeup.replace(handle) {
            previous.abort();
        }
    }

    /// Releases an edit hold for `(conversation_id, input_id)`, aborting its
    /// expiry wakeup timer and waking the delayed-input promoter.
    pub fn unlock(&self, conversation_id: Uuid, input_id: Uuid) -> bool {
        let now = Instant::now();
        let removed = {
            let mut guard = self.inner.lock().expect("input_edit_locks lock");
            let Some(entry) = guard.get_mut(&conversation_id) else {
                return false;
            };
            prune_expired(entry, now);
            let removed = if let Some(mut previous) = entry.remove(&input_id) {
                previous.abort_wakeup();
                true
            } else {
                false
            };
            if entry.is_empty() {
                guard.remove(&conversation_id);
            }
            removed
        };
        if removed {
            crate::collaboration::notify_delayed_input_changed();
        }
        removed
    }

    /// Returns true if `(conversation_id, input_id)` currently has an unexpired edit hold.
    pub fn is_locked(&self, conversation_id: Uuid, input_id: Uuid) -> bool {
        let now = Instant::now();
        let mut guard = self.inner.lock().expect("input_edit_locks lock");
        let Some(entry) = guard.get_mut(&conversation_id) else {
            return false;
        };
        prune_expired(entry, now);
        let locked = entry.contains_key(&input_id);
        if entry.is_empty() {
            guard.remove(&conversation_id);
        }
        locked
    }

    /// Returns all currently locked input IDs for `conversation_id`.
    pub fn locked_input_ids(&self, conversation_id: Uuid) -> HashSet<Uuid> {
        let now = Instant::now();
        let mut guard = self.inner.lock().expect("input_edit_locks lock");
        let Some(entry) = guard.get_mut(&conversation_id) else {
            return HashSet::new();
        };
        prune_expired(entry, now);
        let ids: HashSet<Uuid> = entry.keys().copied().collect();
        if entry.is_empty() {
            guard.remove(&conversation_id);
        }
        ids
    }

    pub fn clear_conversation(&self, conversation_id: Uuid) {
        let had_entries = {
            let mut guard = self.inner.lock().expect("input_edit_locks lock");
            if let Some(mut entries) = guard.remove(&conversation_id) {
                for item in entries.values_mut() {
                    item.abort_wakeup();
                }
                !entries.is_empty()
            } else {
                false
            }
        };
        if had_entries {
            crate::collaboration::notify_delayed_input_changed();
        }
    }

    #[cfg(test)]
    pub(crate) fn lock_until(&self, conversation_id: Uuid, input_id: Uuid, expires_at: Instant) {
        let mut guard = self.inner.lock().expect("input_edit_locks lock");
        if let Some(mut previous) = guard
            .entry(conversation_id)
            .or_default()
            .insert(input_id, EditLockEntry::new(expires_at))
        {
            previous.abort_wakeup();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_unlock_and_expiry_work_per_conversation_input() {
        let locks = ConversationInputEditLocks::new();
        let conv = Uuid::new_v4();
        let input_a = Uuid::new_v4();
        let input_b = Uuid::new_v4();

        assert!(!locks.is_locked(conv, input_a));
        locks.lock(conv, input_a, Duration::from_secs(30));
        assert!(locks.is_locked(conv, input_a));
        assert!(!locks.is_locked(conv, input_b));
        assert_eq!(locks.locked_input_ids(conv), HashSet::from([input_a]));

        assert!(locks.unlock(conv, input_a));
        assert!(!locks.is_locked(conv, input_a));
        assert!(locks.locked_input_ids(conv).is_empty());

        // Expired entries are pruned automatically.
        locks.lock_until(conv, input_b, Instant::now() - Duration::from_secs(1));
        assert!(!locks.is_locked(conv, input_b));
        assert!(locks.locked_input_ids(conv).is_empty());
    }

    #[tokio::test]
    async fn lock_refresh_and_unlock_abort_previous_wakeup_handles() {
        let locks = ConversationInputEditLocks::new();
        let conv = Uuid::new_v4();
        let input = Uuid::new_v4();

        let first_exp = locks.lock(conv, input, Duration::from_secs(60));
        let first_task = tokio::spawn(tokio::time::sleep(Duration::from_secs(60)));
        locks.set_wakeup(conv, input, first_exp, first_task.abort_handle());

        // Heartbeat refresh must abort the first wakeup timer.
        let second_exp = locks.lock(conv, input, Duration::from_secs(60));
        let second_task = tokio::spawn(tokio::time::sleep(Duration::from_secs(60)));
        locks.set_wakeup(conv, input, second_exp, second_task.abort_handle());

        let first_err = first_task.await.unwrap_err();
        assert!(first_err.is_cancelled());

        // Unlocking must abort the active wakeup timer.
        assert!(locks.unlock(conv, input));
        let second_err = second_task.await.unwrap_err();
        assert!(second_err.is_cancelled());
    }
}
