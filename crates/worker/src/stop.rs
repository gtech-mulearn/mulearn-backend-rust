//! The stop signal shared by the worker's loops, and the OS signals that
//! raise it.

use tokio::sync::watch;

/// Raises the stop (dropping it raises it too).
#[derive(Debug)]
pub struct Trigger(watch::Sender<bool>);

/// Waits for the stop. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Stop(watch::Receiver<bool>);

/// A new stop signal.
///
/// ```
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let (trigger, mut stop) = worker::stop::channel();
/// assert!(!stop.is_raised());
/// trigger.raise();
/// stop.wait().await;
/// assert!(stop.is_raised());
/// # });
/// ```
pub fn channel() -> (Trigger, Stop) {
    let (tx, rx) = watch::channel(false);
    (Trigger(tx), Stop(rx))
}

impl Trigger {
    /// Raises the stop.
    pub fn raise(&self) {
        self.0.send_replace(true);
    }
}

impl Stop {
    /// Resolves once the stop is raised or its trigger is gone.
    pub async fn wait(&mut self) {
        let _ = self.0.wait_for(|raised| *raised).await;
    }

    /// Whether the stop is raised.
    pub fn is_raised(&self) -> bool {
        *self.0.borrow() || self.0.has_changed().is_err()
    }
}

/// Resolves on SIGINT or SIGTERM ([`platform::shutdown::signal`], shared with `mulearn-api`).
pub use platform::shutdown::signal;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_dropped_trigger_stops_too() {
        let (trigger, mut stop) = channel();
        let other = stop.clone();
        drop(trigger);
        stop.wait().await;
        assert!(stop.is_raised() && other.is_raised());
    }
}
