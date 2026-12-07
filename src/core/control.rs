//! The one switch every running agent carries. Stopping an agent flips it, and
//! everything underneath — the model request, a skill call, a wait — watches it.

use std::sync::Arc;

use tokio::sync::watch;

#[derive(Clone)]
pub struct Cancel {
    flag: Arc<watch::Sender<bool>>,
}

impl std::fmt::Debug for Cancel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cancel({})", self.is_cancelled())
    }
}

impl Default for Cancel {
    fn default() -> Self {
        Self::new()
    }
}

impl Cancel {
    pub fn new() -> Self {
        Cancel {
            flag: Arc::new(watch::channel(false).0),
        }
    }

    pub fn cancel(&self) {
        self.flag.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.flag.borrow()
    }

    /// Resolves once, and for ever after, when the switch is flipped.
    pub async fn cancelled(&self) {
        let mut watching = self.flag.subscribe();
        loop {
            if *watching.borrow_and_update() {
                return;
            }
            if watching.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }
}

tokio::task_local! {
    /// The switch of the agent whose task this is. A skill call reads it to
    /// know it should kill its process and give up.
    pub static CANCEL: Cancel;
}

pub fn current_cancel() -> Option<Cancel> {
    CANCEL.try_with(Cancel::clone).ok()
}

/// Like `cancelled`, but for code that may run outside any agent: with no
/// switch in scope it never resolves.
pub async fn cancelled_here() {
    match current_cancel() {
        Some(switch) => switch.cancelled().await,
        None => std::future::pending::<()>().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_switch_flipped_before_anyone_looks_is_still_seen() {
        let switch = Cancel::new();
        switch.cancel();

        tokio::time::timeout(std::time::Duration::from_secs(2), switch.cancelled())
            .await
            .expect("a switch already flipped was waited on");
        assert!(switch.is_cancelled());
    }

    #[tokio::test]
    async fn a_waiter_wakes_when_the_switch_is_flipped_later() {
        let switch = Cancel::new();
        let waiting = switch.clone();
        let woke = tokio::spawn(async move { waiting.cancelled().await });

        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert!(!woke.is_finished(), "it woke before anybody flipped it");

        switch.cancel();
        tokio::time::timeout(std::time::Duration::from_secs(2), woke)
            .await
            .expect("the waiter never woke")
            .unwrap();
    }

    #[tokio::test]
    async fn outside_any_agent_there_is_nothing_to_cancel() {
        assert!(current_cancel().is_none());
    }

    #[tokio::test]
    async fn inside_an_agent_the_skill_layer_can_see_its_switch() {
        let switch = Cancel::new();
        let seen = CANCEL
            .scope(switch.clone(), async { current_cancel() })
            .await
            .expect("the switch was not visible");

        switch.cancel();
        assert!(seen.is_cancelled());
    }
}
