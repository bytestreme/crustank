use std::{collections::VecDeque, future::pending, time::Duration};

use tokio::time::{Instant, sleep_until};

pub struct Delayed<T> {
    by: Duration,
    waiting: VecDeque<(Instant, T)>,
}

impl<T> Delayed<T> {
    pub fn new(by: Duration) -> Self {
        Self {
            by,
            waiting: VecDeque::new(),
        }
    }

    pub fn push(&mut self, item: T) {
        self.waiting.push_back((Instant::now() + self.by, item));
    }

    pub async fn next(&mut self) -> T {
        let Some(&(due, _)) = self.waiting.front() else {
            return pending().await;
        };
        if due > Instant::now() {
            sleep_until(due).await;
        }
        let (_, item) = self.waiting.pop_front().expect("it was there");
        item
    }
}

#[cfg(test)]
mod tests {
    use tokio::time::timeout;

    use super::*;

    #[tokio::test]
    async fn items_come_out_in_order_and_not_before_the_delay() {
        let delay = Duration::from_millis(30);
        let mut line = Delayed::new(delay);
        let start = Instant::now();
        line.push(1);
        line.push(2);

        assert_eq!((line.next().await, line.next().await), (1, 2));

        assert!(start.elapsed() >= delay);
    }

    #[tokio::test]
    async fn giving_up_waiting_does_not_lose_the_item() {
        let mut line = Delayed::new(Duration::from_millis(30));
        line.push(1);

        assert!(
            timeout(Duration::from_millis(5), line.next())
                .await
                .is_err()
        );

        assert_eq!(line.next().await, 1);
    }
}
