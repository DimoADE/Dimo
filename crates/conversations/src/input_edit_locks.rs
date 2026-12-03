use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use uuid::Uuid;

pub const DEFAULT_INPUT_EDIT_LEASE: Duration = Duration::from_secs(90);
pub const MAX_INPUT_EDIT_LEASE: Duration = Duration::from_secs(300);

/// Tracks queued conversation inputs currently being edited by a client so the
/// queue pump never claims them or jumps past them to later queued items.
#[derive(Debug, Clone, Default)]
pub struct ConversationInputEditLocks {
    inner: Arc<Mutex<HashMap<Uuid, HashMap<Uuid, Instant>>>>,
}

impl ConversationInputEditLocks {
    pub fn new() -> Self {
        Self::default()
    }

    /// Acquires or renews an edit hold for `(conversation_id, input_id)`.
    pub fn lock(&self, conversation_id: Uuid, input_id: Uuid, lease: Duration) -> Instant {
        let clamped = lease.clamp(Duration::from_secs(1), MAX_INPUT_EDIT_LEASE);
        let now = Instant::now();
        let expires_at = now + clamped;
        let mut guard = self.inner.lock().expect("input_edit_locks lock");
        let entry = guard.entry(conversation_id).or_default();
        entry.retain(|_, deadline| *deadline > now);
        entry.insert(input_id, expires_at);
        expires_at
    }

    /// Releases an edit hold for `(conversation_id, input_id)`.
    pub fn unlock(&self, conversation_id: Uuid, input_id: Uuid) -> bool {
        let now = Instant::now();
        let mut guard = self.inner.lock().expect("input_edit_locks lock");
        let Some(entry) = guard.get_mut(&conversation_id) else {
            return false;
        };
        entry.retain(|_, deadline| *deadline > now);
        let removed = entry.remove(&input_id).is_some();
        if entry.is_empty() {
            guard.remove(&conversation_id);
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
        entry.retain(|_, deadline| *deadline > now);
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
        entry.retain(|_, deadline| *deadline > now);
        let ids: HashSet<Uuid> = entry.keys().copied().collect();
        if entry.is_empty() {
            guard.remove(&conversation_id);
        }
        ids
    }

    pub fn clear_conversation(&self, conversation_id: Uuid) {
        let mut guard = self.inner.lock().expect("input_edit_locks lock");
        guard.remove(&conversation_id);
    }

    #[cfg(test)]
    pub(crate) fn lock_until(&self, conversation_id: Uuid, input_id: Uuid, expires_at: Instant) {
        let mut guard = self.inner.lock().expect("input_edit_locks lock");
        guard
            .entry(conversation_id)
            .or_default()
            .insert(input_id, expires_at);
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
}
