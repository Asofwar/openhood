use anyhow::{Context, Result};
use wgpu::*;

/// GPU execution times in nanoseconds for the depth and color passes.
#[derive(Debug)]
pub struct SceneTimes {
    pub shadow_passes_ns: Vec<f64>,
    pub color_pass_ns: f64,
    /// The view from above that keeps rain out of houses, while it rains.
    pub rain_cover_ns: Option<f64>,
}

/// Timestamp readback submitted with a scene frame.
pub struct PendingSceneTiming {
    frame: TimestampReadback,
    terrain_shadow: Option<TimestampReadback>,
    rain_cover: bool,
}

pub(super) struct TimestampReadback {
    buffer: Buffer,
    period: f64,
}

impl PendingSceneTiming {
    /// The pass of the rain cover, if there is one, has the last pair of times.
    pub(super) fn new(
        frame: TimestampReadback,
        terrain_shadow: Option<TimestampReadback>,
        rain_cover: bool,
    ) -> Self {
        Self {
            frame,
            terrain_shadow,
            rain_cover,
        }
    }

    /// Waits for this measurement and reads the individual pass durations.
    pub fn read(self, device: &Device) -> Result<SceneTimes> {
        let mut times = self.frame.read(device)?;
        let rain_cover_ns = self.rain_cover.then(|| times.pop()).flatten();
        let color_pass_ns = times.pop().context("missing camera pass timing")?;
        if let Some(shadow) = self.terrain_shadow {
            let time = shadow
                .read(device)?
                .pop()
                .context("missing terrain shadow pass timing")?;
            times.push(time);
        }
        Ok(SceneTimes {
            shadow_passes_ns: times,
            color_pass_ns,
            rain_cover_ns,
        })
    }
}

impl TimestampReadback {
    fn read(self, device: &Device) -> Result<Vec<f64>> {
        let (send, receive) = std::sync::mpsc::channel();
        let slice = self.buffer.slice(..);
        slice.map_async(MapMode::Read, move |result| {
            let _ = send.send(result);
        });
        device.poll(PollType::wait_indefinitely())?;
        receive.recv_timeout(std::time::Duration::from_secs(5))??;
        let mapped = slice.get_mapped_range()?;
        let (pairs, _) = mapped.as_chunks::<16>();
        Ok(pairs
            .iter()
            .map(|bytes| {
                let (values, _) = bytes.as_chunks::<8>();
                let start = u64::from_le_bytes(values[0]);
                let end = u64::from_le_bytes(values[1]);
                end.wrapping_sub(start) as f64 * self.period
            })
            .collect())
    }
}

pub(super) struct FrameQueries {
    queries: QuerySet,
    count: u32,
}

impl FrameQueries {
    pub fn new(device: &Device, passes: usize) -> Self {
        let count = 2 * passes as u32;
        let queries = device.create_query_set(&QuerySetDescriptor {
            label: Some("Lot pass timestamps"),
            ty: QueryType::Timestamp,
            count,
        });
        Self { queries, count }
    }

    pub fn writes(&self, pass: usize) -> RenderPassTimestampWrites<'_> {
        let begin = 2 * pass as u32;
        RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(begin),
            end_of_pass_write_index: Some(begin + 1),
        }
    }

    pub fn resolve(
        &self,
        device: &Device,
        queue: &Queue,
        encoder: &mut CommandEncoder,
    ) -> TimestampReadback {
        let size = u64::from(self.count) * 8;
        let resolved = device.create_buffer(&BufferDescriptor {
            label: Some("Lot timestamps resolved"),
            size,
            usage: BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("Lot timestamps readback"),
            size,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.resolve_query_set(&self.queries, 0..self.count, &resolved, 0);
        encoder.copy_buffer_to_buffer(&resolved, 0, &buffer, 0, size);
        TimestampReadback {
            buffer,
            period: f64::from(queue.get_timestamp_period()),
        }
    }
}
