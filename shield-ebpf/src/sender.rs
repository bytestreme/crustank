pub const SECOND: u64 = 1_000_000_000;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sender {
    pub dropped: u64,
    pub since: u64,
    pub packets: u64,
}

impl Sender {
    #[inline(always)]
    pub fn admit(&mut self, now: u64, limit: u64) -> bool {
        if now.wrapping_sub(self.since) >= SECOND {
            self.since = now;
            self.packets = 0;
        }
        self.packets += 1;
        let is_welcome = limit == 0 || self.packets <= limit;
        if !is_welcome {
            self.dropped += 1;
        }
        is_welcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u64 = 5 * SECOND;

    fn admitted(sender: &mut Sender, now: u64, packets: usize, limit: u64) -> usize {
        (0..packets).filter(|_| sender.admit(now, limit)).count()
    }

    #[test]
    fn only_the_first_packets_of_a_second_get_in() {
        let mut sender = Sender::default();

        assert_eq!(admitted(&mut sender, START, 150, 100), 100);
        assert_eq!(admitted(&mut sender, START + SECOND - 1, 10, 100), 0);
        assert_eq!(sender.dropped, 60);
    }

    #[test]
    fn next_second_starts_from_scratch() {
        let mut sender = Sender::default();
        admitted(&mut sender, START, 150, 100);

        assert_eq!(admitted(&mut sender, START + SECOND, 150, 100), 100);
        assert_eq!(sender.dropped, 100);
    }

    #[test]
    fn without_a_limit_everyone_gets_in() {
        let mut sender = Sender::default();

        assert_eq!(admitted(&mut sender, START, 10_000, 0), 10_000);
        assert_eq!(sender.dropped, 0);
    }
}
