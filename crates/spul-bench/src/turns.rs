//! Taking turns: two measurements that run at once each do one thing at a
//! time, so that neither is timed while the other works.

use tokio::sync::{Mutex, MutexGuard};

/// Whose turn it is. A lock is given in the order it was asked for, so two
/// measurements that share one alternate, sample by sample.
#[derive(Debug, Default)]
pub struct Turns(Mutex<()>);

impl Turns {
    /// Waits for the next turn, which lasts until what this gives is dropped.
    pub async fn next(&self) -> MutexGuard<'_, ()> {
        self.0.lock().await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as Shared;

    use super::*;

    #[tokio::test]
    async fn two_that_share_turns_alternate() {
        let turns = Turns::default();
        let said = Shared::new(String::new());
        let speak = |name: char| {
            let (turns, said) = (&turns, &said);
            async move {
                for _ in 0..3 {
                    let _turn = turns.next().await;
                    said.lock().unwrap().push(name);
                    tokio::task::yield_now().await;
                    said.lock().unwrap().push(name);
                }
            }
        };
        tokio::join!(speak('a'), speak('b'));
        assert_eq!(*said.lock().unwrap(), "aabbaabbaabb");
    }
}
