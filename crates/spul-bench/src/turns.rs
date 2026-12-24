//! Taking turns: two measurements that run at once each do one thing at a
//! time, so that neither is timed while the other works.

use std::{
    sync::{Arc, Mutex as Shared, PoisonError},
    time::{Duration, Instant},
};

use tokio::sync::{Mutex, OwnedMutexGuard};

/// One measurement's share of the turns. A lock is given in the order it was
/// asked for, so two that share one alternate, sample by sample.
#[derive(Debug, Default)]
pub struct Turns {
    lock: Arc<Mutex<()>>,
    clock: Shared<Clock>,
}

/// How long a measurement's turns have lasted.
#[derive(Debug, Default)]
struct Clock {
    past: Duration,
    /// When the turn it is having began.
    now: Option<Instant>,
}

/// A turn, which lasts until this is dropped.
pub struct Turn<'a> {
    turns: &'a Turns,
    _held: OwnedMutexGuard<()>,
}

impl Turns {
    /// The turns of two measurements that share them.
    pub fn shared() -> (Self, Self) {
        let one = Self::default();
        let other = Self {
            lock: one.lock.clone(),
            clock: Shared::default(),
        };
        (one, other)
    }

    /// Waits for the next turn.
    pub async fn next(&self) -> Turn<'_> {
        let held = self.lock.clone().lock_owned().await;
        self.clock(|clock| clock.now = Some(Instant::now()));
        Turn {
            turns: self,
            _held: held,
        }
    }

    /// Waits until this measurement's own turns have lasted `most` in all.
    /// The other's do not count, so one that hangs is the one cut off.
    pub async fn spent(&self, most: Duration) {
        loop {
            let used = self.clock(|c| c.past + c.now.map_or(Duration::ZERO, |t| t.elapsed()));
            match most.checked_sub(used) {
                Some(left) if !left.is_zero() => tokio::time::sleep(left).await,
                _ => return,
            }
        }
    }

    fn clock<T>(&self, f: impl FnOnce(&mut Clock) -> T) -> T {
        f(&mut self.clock.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.turns.clock(|clock| {
            if let Some(began) = clock.now.take() {
                clock.past += began.elapsed();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn two_that_share_turns_alternate() {
        let (one, other) = Turns::shared();
        let said = Shared::new(String::new());
        let speak = |name: char, turns: Turns| {
            let said = &said;
            async move {
                for _ in 0..3 {
                    let _turn = turns.next().await;
                    said.lock().unwrap().push(name);
                    tokio::task::yield_now().await;
                    said.lock().unwrap().push(name);
                }
            }
        };
        tokio::join!(speak('a', one), speak('b', other));
        assert_eq!(*said.lock().unwrap(), "aabbaabbaabb");
    }

    #[tokio::test]
    async fn one_that_hangs_is_cut_off_and_the_other_goes_on() {
        let (stuck, other) = Turns::shared();
        let most = Duration::from_millis(100);
        let hang = async {
            let _turn = stuck.next().await;
            std::future::pending::<()>().await;
        };
        let hung = async {
            tokio::select! { () = hang => false, () = stuck.spent(most) => true }
        };
        let work = async { drop(other.next().await) };
        let worked = async {
            tokio::select! { () = work => true, () = other.spent(most) => false }
        };
        assert_eq!(tokio::join!(hung, worked), (true, true));
    }
}
