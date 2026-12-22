use std::sync::atomic::{AtomicUsize, Ordering};

static ENROLLING: AtomicUsize = AtomicUsize::new(0);
static SPEAKING: AtomicUsize = AtomicUsize::new(0);

pub struct Enrolment(());

impl Enrolment {
    pub fn begin() -> Enrolment {
        ENROLLING.fetch_add(1, Ordering::SeqCst);
        Enrolment(())
    }
}

impl Drop for Enrolment {
    fn drop(&mut self) {
        ENROLLING.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn enrolling() -> bool {
    ENROLLING.load(Ordering::SeqCst) > 0
}

pub struct Speaking(());

impl Speaking {
    pub fn begin() -> Speaking {
        SPEAKING.fetch_add(1, Ordering::SeqCst);
        Speaking(())
    }
}

impl Drop for Speaking {
    fn drop(&mut self) {
        SPEAKING.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn speaking() -> bool {
    SPEAKING.load(Ordering::SeqCst) > 0
}

#[cfg(test)]
pub(crate) static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enrolling_is_on_for_exactly_as_long_as_the_hold_lives() {
        let _serial = TEST_LOCK.blocking_lock();
        assert!(!enrolling());
        let hold = Enrolment::begin();
        assert!(enrolling());
        drop(hold);
        assert!(!enrolling());
    }

    #[test]
    fn a_failed_enrolment_releases_the_hold_too() {
        let _serial = TEST_LOCK.blocking_lock();
        let outcome: Result<(), ()> = {
            let _hold = Enrolment::begin();
            Err(())
        };
        assert!(outcome.is_err());
        assert!(!enrolling());
    }

    #[test]
    fn speaking_is_on_while_a_reply_is_being_spoken_only() {
        let _serial = TEST_LOCK.blocking_lock();
        let said = Speaking::begin();
        assert!(speaking());
        drop(said);
        assert!(!speaking());
    }
}
