use phone_protocol::Command;
use std::{collections::VecDeque, sync::Mutex};
use tokio::sync::Notify;

#[derive(Default)]
pub(super) struct Commands {
    queue: Mutex<VecDeque<Command>>,
    changed: Notify,
}
impl Commands {
    pub fn push(&self, command: Command) -> bool {
        let mut queue = self
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(last) = queue.back_mut()
            && let Some(sum) = merge(last, &command)
        {
            *last = sum;
            return true;
        }
        if queue.len() >= 128 {
            return false;
        }
        queue.push_back(command);
        self.changed.notify_one();
        true
    }
    pub async fn next(&self) -> Command {
        loop {
            if let Some(cmd) = self
                .queue
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pop_front()
            {
                return cmd;
            }
            self.changed.notified().await;
        }
    }
}

// Never move a click, key or stream transition across a gesture.
fn merge(last: &Command, next: &Command) -> Option<Command> {
    let sum = match (last, next) {
        (Command::Move(x, y), Command::Move(a, b)) => {
            Command::Move(x.checked_add(*a)?, y.checked_add(*b)?)
        }
        (Command::Scroll(x), Command::Scroll(y)) => Command::Scroll(x.checked_add(*y)?),
        _ => return None,
    };
    sum.allowed(false).then_some(sum)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "current_thread")]
    async fn bursts_preserve_click_position_and_bounds() {
        let q = Commands::default();
        for _ in 0..500 {
            assert!(q.push(Command::Move(1, -2)));
        }
        for cmd in [Command::Click, Command::Move(45, 0), Command::Move(4096, 0)] {
            assert!(q.push(cmd));
        }
        assert_eq!(q.next().await, Command::Move(500, -1000));
        assert_eq!(q.next().await, Command::Click);
        assert_eq!(q.next().await, Command::Move(45, 0));
        assert_eq!(q.next().await, Command::Move(4096, 0));
    }
}
