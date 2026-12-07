//! What does one `Queue::write_buffer` call cost on this device, and does it depend on where in the
//! frame it runs? (Round 28, Claude reply #11: the on-device test of the write-stall mechanism.
//! Off unless the `write_probe` toggle word is set and profiling is on; it perturbs the thing it
//! measures in the second it runs, which is the price of the answer.)

use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResult {
    pub min_us: u64,
    pub median_us: u64,
    pub max_us: u64,
    pub big_us: u64,
}

pub fn summarize(mut small_us: Vec<u64>, big_us: u64) -> ProbeResult {
    small_us.sort_unstable();
    ProbeResult { min_us: small_us.first().copied().unwrap_or(0), median_us: small_us.get(small_us.len() / 2).copied().unwrap_or(0), max_us: small_us.last().copied().unwrap_or(0), big_us }
}

fn micros(t: Instant) -> u64 {
    u64::try_from(t.elapsed().as_micros()).unwrap_or(u64::MAX)
}

pub struct WriteProbe {
    buffer: wgpu::Buffer,
    next: [Option<Instant>; 2],
}

impl WriteProbe {
    pub fn new(device: &wgpu::Device) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("write probe"), size: 64 << 10, usage: wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        Self { buffer, next: [None, None] }
    }

    /// 8 timed writes of 4 KB and one of 32 KB, at most once a second per `slot` (0 = before the sort, 1 = after present).
    pub fn run(&mut self, slot: usize, queue: &wgpu::Queue) -> Option<ProbeResult> {
        let now = Instant::now();
        let due = self.next.get_mut(slot)?;
        if due.is_some_and(|t| now < t) {
            return None;
        }
        *due = Some(now + Duration::from_secs(1));
        let data = vec![0u8; 32 << 10];
        let small = (0..8)
            .map(|_| {
                let t = Instant::now();
                queue.write_buffer(&self.buffer, 0, &data[..4096]);
                micros(t)
            })
            .collect();
        let t = Instant::now();
        queue.write_buffer(&self.buffer, 0, &data);
        Some(summarize(small, micros(t)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_reports_min_median_max() {
        assert_eq!(summarize(vec![9, 1, 5, 3, 7], 40), ProbeResult { min_us: 1, median_us: 5, max_us: 9, big_us: 40 });
        assert_eq!(summarize(Vec::new(), 2), ProbeResult { min_us: 0, median_us: 0, max_us: 0, big_us: 2 });
    }
}
