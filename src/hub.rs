use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::extract::ws::WebSocket;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

use crate::Limits;
use crate::address::Addresses;

struct Instance {
    /// Tells apart two connections of one instance: the latest wins.
    connection: u64,
    calls: mpsc::Sender<String>,
    tunnels: Arc<Semaphore>,
}

/// Who waits here, and the phones waiting for an answer. In memory only: after
/// a restart, everybody dials again.
pub struct Hub {
    pub limits: Limits,
    /// Instances, from their first word on: proving who one is holds a place too.
    pub waiting: Arc<Addresses>,
    pub calling: Arc<Addresses>,
    instances: Mutex<HashMap<String, Instance>>,
    tickets: Mutex<HashMap<String, oneshot::Sender<WebSocket>>>,
    tunnels: Arc<Semaphore>,
    connections: AtomicU64,
}

/// The right to open one tunnel, given back when dropped.
pub struct Slot {
    pub calls: mpsc::Sender<String>,
    pub permits: [OwnedSemaphorePermit; 2],
}

pub enum Refusal {
    Unknown,
    Full,
}

/// No code panics while holding a lock, and a map stays whole if one did.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Hub {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            waiting: Addresses::new(limits.instances_per_address),
            calling: Addresses::new(limits.tunnels_per_address),
            instances: Mutex::default(),
            tickets: Mutex::default(),
            tunnels: Arc::new(Semaphore::new(limits.tunnels)),
            connections: AtomicU64::new(0),
        }
    }

    /// Replaces an older connection of the same instance, which then closes.
    pub fn register(&self, id: &str, calls: mpsc::Sender<String>) -> Option<u64> {
        let mut instances = lock(&self.instances);
        if instances.len() >= self.limits.instances && !instances.contains_key(id) {
            return None;
        }
        let connection = self.connections.fetch_add(1, Ordering::Relaxed);
        let tunnels = Arc::new(Semaphore::new(self.limits.tunnels_per_instance));
        let instance = Instance {
            connection,
            calls,
            tunnels,
        };
        instances.insert(id.to_owned(), instance);
        Some(connection)
    }

    pub fn unregister(&self, id: &str, connection: u64) {
        let mut instances = lock(&self.instances);
        if instances
            .get(id)
            .is_some_and(|one| one.connection == connection)
        {
            instances.remove(id);
        }
    }

    pub fn reserve(&self, id: &str) -> Result<Slot, Refusal> {
        let (calls, tunnels) = {
            let instances = lock(&self.instances);
            let instance = instances.get(id).ok_or(Refusal::Unknown)?;
            (instance.calls.clone(), instance.tunnels.clone())
        };
        let own = tunnels.try_acquire_owned().map_err(|_| Refusal::Full)?;
        let all = self.tunnels.clone().try_acquire_owned();
        Ok(Slot {
            calls,
            permits: [own, all.map_err(|_| Refusal::Full)?],
        })
    }

    pub fn wait_for(&self, ticket: &str) -> oneshot::Receiver<WebSocket> {
        let (answer, answered) = oneshot::channel();
        lock(&self.tickets).insert(ticket.to_owned(), answer);
        answered
    }

    /// A ticket serves once.
    pub fn take(&self, ticket: &str) -> Option<oneshot::Sender<WebSocket>> {
        lock(&self.tickets).remove(ticket)
    }
}
