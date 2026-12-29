//! The newest output of a terminal, with the position of every byte.

use std::collections::VecDeque;

pub struct Buffer {
    keep: usize,
    /// The position of the first byte kept.
    start: u64,
    bytes: VecDeque<u8>,
}

impl Buffer {
    pub fn new(keep: usize) -> Self {
        Self {
            keep,
            start: 0,
            bytes: VecDeque::new(),
        }
    }

    pub fn push(&mut self, b: &[u8]) {
        // Room is made before it is used. A buffer that grows by doubling
        // would otherwise end up with twice what it is to keep.
        let over = (self.bytes.len() + b.len()).saturating_sub(self.keep);
        let old = over.min(self.bytes.len());
        self.bytes.drain(..old);
        let b = &b[over - old..];
        let needs = self.bytes.len() + b.len();
        if needs > self.bytes.capacity() {
            let room = needs.max(2 * self.bytes.capacity()).min(self.keep);
            self.bytes.reserve_exact(room - self.bytes.len());
        }
        self.bytes.extend(b);
        self.start += over as u64;
    }

    /// The position after the last byte.
    pub fn end(&self) -> u64 {
        self.start + self.bytes.len() as u64
    }

    /// Up to `most` bytes from position `at`, and where they start. That is
    /// later than asked when the bytes between are no longer kept; it is
    /// then the start of a line, since a piece cut anywhere else can begin
    /// inside a character or a control sequence.
    pub fn after(&self, at: u64, most: usize) -> (u64, Vec<u8>) {
        let from = if at >= self.start {
            (usize::try_from(at - self.start).unwrap_or(usize::MAX)).min(self.bytes.len())
        } else {
            self.bytes
                .iter()
                .take(64 * 1024)
                .position(|b| *b == b'\n')
                .map_or(0, |i| i + 1)
        };
        let out = self.bytes.iter().skip(from).take(most).copied().collect();
        (self.start + from as u64, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_takes_no_more_room_than_it_is_to_keep() {
        let mut b = Buffer::new(1000);
        for n in 0..100_u8 {
            b.push(&[n; 77]);
        }
        assert!(b.bytes.capacity() <= 1000, "{}", b.bytes.capacity());
        assert_eq!((b.end(), b.bytes.len()), (7700, 1000));
        // More at once than it keeps: the end of it.
        b.push(&[7; 3000]);
        assert_eq!(b.after(0, 5000), (9700, vec![7; 1000]));
    }

    #[test]
    fn positions_survive_dropping_old_output() {
        let mut b = Buffer::new(10);
        b.push(b"one\ntwo\n");
        assert_eq!(b.after(4, 100), (4, b"two\n".to_vec()));
        assert_eq!(b.after(0, 2), (0, b"on".to_vec()));
        assert_eq!(b.after(8, 100), (8, Vec::new()));
        b.push(b"three\n");
        assert_eq!(b.end(), 14);
        // "one\n" is gone, so it starts at the next whole line.
        assert_eq!(b.after(1, 100), (8, b"three\n".to_vec()));
        assert_eq!(b.after(8, 100), (8, b"three\n".to_vec()));
    }
}
