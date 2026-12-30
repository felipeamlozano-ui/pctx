use crate::SidecarError;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Default inactivity window before a lazily loaded model is unloaded.
pub const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(120);

type LoaderFn<T> = Box<dyn Fn() -> Result<T, SidecarError> + Send + Sync>;

struct GuardState<T> {
    value: Option<Arc<T>>,
    last_used: Option<Instant>,
}

/// Generic lazy-load and automatic idle-unload wrapper for sidecar models.
pub struct IdleGuard<T> {
    ttl: Duration,
    loader: LoaderFn<T>,
    state: Mutex<GuardState<T>>,
}

impl<T> IdleGuard<T> {
    /// Create a new guard with a custom idle `ttl` and loader closure.
    pub fn new<F>(ttl: Duration, loader: F) -> Self
    where
        F: Fn() -> Result<T, SidecarError> + Send + Sync + 'static,
    {
        Self {
            ttl,
            loader: Box::new(loader),
            state: Mutex::new(GuardState {
                value: None,
                last_used: None,
            }),
        }
    }

    /// Create a new guard using [`DEFAULT_IDLE_TTL`] (120 seconds).
    pub fn with_default_ttl<F>(loader: F) -> Self
    where
        F: Fn() -> Result<T, SidecarError> + Send + Sync + 'static,
    {
        Self::new(DEFAULT_IDLE_TTL, loader)
    }

    /// Configured idle time-to-live.
    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// Return the loaded value, invoking the loader lazily if not yet resident.
    /// Refreshes the idle timer on every call.
    pub fn get_or_load(&self) -> Result<Arc<T>, SidecarError> {
        let mut guard = self.state.lock().map_err(|_| SidecarError::LockPoisoned)?;
        if let Some(existing) = guard.value.as_ref().map(Arc::clone) {
            guard.last_used = Some(Instant::now());
            return Ok(existing);
        }
        let loaded = Arc::new((self.loader)()?);
        guard.value = Some(Arc::clone(&loaded));
        guard.last_used = Some(Instant::now());
        Ok(loaded)
    }

    /// Unload the cached value if it has been idle for at least `self.ttl`.
    /// Returns `true` if a loaded value was evicted.
    pub fn maybe_unload(&self) -> bool {
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        if guard.value.is_none() {
            return false;
        }
        let should_unload = guard
            .last_used
            .map(|ts| ts.elapsed() >= self.ttl)
            .unwrap_or(true);
        if should_unload {
            guard.value = None;
            guard.last_used = None;
            return true;
        }
        false
    }

    /// Immediately unload the cached value if currently resident.
    /// Returns `true` if a value was unloaded.
    pub fn unload_now(&self) -> bool {
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        let was_loaded = guard.value.take().is_some();
        guard.last_used = None;
        was_loaded
    }

    /// Returns `true` if the guarded value is currently loaded in memory.
    pub fn is_loaded(&self) -> bool {
        self.state
            .lock()
            .map(|guard| guard.value.is_some())
            .unwrap_or(false)
    }

    /// Duration elapsed since the last `get_or_load` call, if currently loaded.
    pub fn idle_elapsed(&self) -> Option<Duration> {
        let guard = self.state.lock().ok()?;
        guard.value.as_ref()?;
        guard.last_used.map(|ts| ts.elapsed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    #[test]
    fn lazy_loads_once_and_reuses_until_unloaded() {
        let loads = Arc::new(AtomicUsize::new(0));
        let loads_clone = Arc::clone(&loads);
        let guard = IdleGuard::with_default_ttl(move || {
            let count = loads_clone.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(format!("model-v{count}"))
        });

        assert_eq!(guard.ttl(), Duration::from_secs(120));
        assert!(!guard.is_loaded());
        assert_eq!(loads.load(Ordering::SeqCst), 0);

        let v1 = guard.get_or_load().unwrap();
        let v2 = guard.get_or_load().unwrap();
        assert_eq!(*v1, "model-v1");
        assert_eq!(*v2, "model-v1");
        assert!(guard.is_loaded());
        assert_eq!(loads.load(Ordering::SeqCst), 1);

        assert!(guard.unload_now());
        assert!(!guard.is_loaded());
        assert!(!guard.unload_now());

        let v3 = guard.get_or_load().unwrap();
        assert_eq!(*v3, "model-v2");
        assert_eq!(loads.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn maybe_unload_evicts_after_ttl_expires() {
        let guard = IdleGuard::new(Duration::from_millis(30), || Ok(42_u32));
        let _ = guard.get_or_load().unwrap();
        assert!(guard.is_loaded());
        assert!(!guard.maybe_unload());

        thread::sleep(Duration::from_millis(45));
        assert!(guard.maybe_unload());
        assert!(!guard.is_loaded());
        assert!(guard.idle_elapsed().is_none());
    }
}
