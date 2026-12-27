pub struct Audio {
    pub rate: u32,
    pub samples: Vec<f32>,
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

pub fn parse(data: &[u8]) -> Result<Audio, &'static str> {
    if data.get(..4) != Some(b"RIFF") || data.get(8..12) != Some(b"WAVE") {
        return Err("not a WAV file");
    }
    let mut at = 12;
    let mut format = None;
    while let Some(size) = u32_at(data, at + 4) {
        let id = &data[at..at + 4];
        let start = at + 8;
        let end = start.saturating_add(size as usize).min(data.len());
        if id == b"fmt " {
            let tag = u16_at(data, start).ok_or("short fmt chunk")?;
            let channels = u16_at(data, start + 2).ok_or("short fmt chunk")?;
            let rate = u32_at(data, start + 4).ok_or("short fmt chunk")?;
            let bits = u16_at(data, start + 14).ok_or("short fmt chunk")?;
            if !(tag == 1 || tag == 0xfffe) || bits != 16 || channels == 0 {
                return Err("WAV must be PCM 16-bit");
            }
            if !(8000..=192000).contains(&rate) {
                return Err("unsupported sample rate");
            }
            format = Some((usize::from(channels), rate));
        } else if id == b"data" {
            let (channels, rate) = format.ok_or("data chunk before fmt chunk")?;
            let samples = data[start..end]
                .chunks_exact(2 * channels)
                .map(|frame| {
                    let sum: f32 = frame
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
                        .sum();
                    sum / channels as f32
                })
                .collect();
            return Ok(Audio { rate, samples });
        }
        at = start.saturating_add(size as usize + (size as usize & 1));
    }
    Err("WAV has no data chunk")
}
