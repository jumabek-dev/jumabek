pub const SAMPLE_RATE: u32 = 16_000;
pub const FRAME_SAMPLES: usize = 480;

pub const FRAME_MS: usize = FRAME_SAMPLES * 1000 / SAMPLE_RATE as usize;
const SILENCE_TIMEOUT_MS: usize = 900;
const SILENCE_FRAMES: usize = SILENCE_TIMEOUT_MS / FRAME_MS;
const MIN_VOICED_FRAMES: usize = 8;
const MIN_SPEECH_SAMPLES: usize = MIN_VOICED_FRAMES * FRAME_SAMPLES;
const BRIDGED_GAP_FRAMES: usize = 2;
const IMPACT_PEAK_WITHIN: usize = 3;
const IMPACT_MEDIAN_OF_PEAK: f64 = 0.3;
const MAX_SPEECH_SAMPLES: usize = SAMPLE_RATE as usize * 30;

const MIN_RMS_FOR_VOICE: f64 = 50.0;
const START_FACTOR: f64 = 3.5;
const KEEP_FACTOR: f64 = 2.0;
const NOISE_FLOOR_MIN: f64 = 10.0;

#[derive(Debug, PartialEq)]
pub enum VadEvent {
    Quiet,
    Speaking,
    Utterance(Vec<i16>),
    TooShort,
}

const TRAILING_SILENCE_KEPT: usize = 2;

pub struct Vad {
    noise_floor: f64,
    last_rms: f64,
    speaking: bool,
    silent_frames: usize,
    voiced_samples: usize,
    gap_frames: usize,
    run_frames: usize,
    best_run: usize,
    levels: Vec<f64>,
    buffer: Vec<i16>,
    hpf: HighPass,
}

impl Vad {
    pub fn new() -> Self {
        Vad {
            noise_floor: 80.0,
            last_rms: 0.0,
            speaking: false,
            silent_frames: 0,
            voiced_samples: 0,
            gap_frames: 0,
            run_frames: 0,
            best_run: 0,
            levels: Vec::new(),
            buffer: Vec::new(),
            hpf: HighPass::new(),
        }
    }

    pub fn reset(&mut self) {
        self.speaking = false;
        self.silent_frames = 0;
        self.clear_shape();
        self.buffer.clear();
    }

    fn clear_shape(&mut self) {
        self.voiced_samples = 0;
        self.gap_frames = 0;
        self.run_frames = 0;
        self.best_run = 0;
        self.levels.clear();
    }

    pub fn noise_floor(&self) -> f64 {
        self.noise_floor
    }

    pub fn last_rms(&self) -> f64 {
        self.last_rms
    }

    pub fn threshold(&self) -> f64 {
        let factor = if self.speaking {
            KEEP_FACTOR
        } else {
            START_FACTOR
        };
        (self.noise_floor * factor).max(MIN_RMS_FOR_VOICE)
    }

    pub fn push_frame(&mut self, frame: &[i16]) -> VadEvent {
        let mut frame = frame.to_vec();
        self.hpf.process(&mut frame);

        let rms = rms(&frame);
        self.last_rms = rms;
        let factor = if self.speaking {
            KEEP_FACTOR
        } else {
            START_FACTOR
        };
        let is_voice = rms > self.noise_floor * factor && rms > MIN_RMS_FOR_VOICE;

        if !is_voice {
            self.noise_floor = (self.noise_floor * 0.95 + rms * 0.05).max(NOISE_FLOOR_MIN);
        }

        if is_voice {
            if !self.speaking {
                self.speaking = true;
                self.buffer.clear();
                self.clear_shape();
            }
            self.buffer.extend_from_slice(&frame);
            self.voiced_samples += frame.len();
            self.silent_frames = 0;
            self.levels.push(rms);
            if self.gap_frames <= BRIDGED_GAP_FRAMES {
                self.run_frames += self.gap_frames + 1;
            } else {
                self.run_frames = 1;
            }
            self.gap_frames = 0;
            self.best_run = self.best_run.max(self.run_frames);

            if self.buffer.len() >= MAX_SPEECH_SAMPLES {
                return self.finish();
            }

            return VadEvent::Speaking;
        }

        if !self.speaking {
            return VadEvent::Quiet;
        }

        self.buffer.extend_from_slice(&frame);
        self.silent_frames += 1;
        self.gap_frames += 1;
        self.levels.push(rms);

        if self.silent_frames >= SILENCE_FRAMES {
            return self.finish();
        }

        VadEvent::Speaking
    }

    fn finish(&mut self) -> VadEvent {
        let trailing = self.silent_frames.saturating_sub(TRAILING_SILENCE_KEPT) * FRAME_SAMPLES;
        let voiced = self.voiced_samples;
        let sustained = self.best_run >= MIN_VOICED_FRAMES;
        let last_voiced = self.levels.len().saturating_sub(self.silent_frames);
        let impact = is_impact(&self.levels[..last_voiced]);

        self.speaking = false;
        self.silent_frames = 0;
        self.clear_shape();

        let mut captured = std::mem::take(&mut self.buffer);

        if voiced < MIN_SPEECH_SAMPLES || !sustained || impact {
            return VadEvent::TooShort;
        }

        let keep = captured.len().saturating_sub(trailing);
        captured.truncate(keep);

        normalize(&mut captured);
        VadEvent::Utterance(captured)
    }
}

impl Default for Vad {
    fn default() -> Self {
        Self::new()
    }
}

fn is_impact(levels: &[f64]) -> bool {
    let Some((peak_at, peak)) = levels
        .iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
    else {
        return false;
    };
    if peak_at >= IMPACT_PEAK_WITHIN {
        return false;
    }

    let mut sorted = levels.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[sorted.len() / 2] < peak * IMPACT_MEDIAN_OF_PEAK
}

fn rms(frame: &[i16]) -> f64 {
    if frame.is_empty() {
        return 0.0;
    }
    (frame.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / frame.len() as f64).sqrt()
}

fn normalize(samples: &mut [i16]) {
    let peak = samples.iter().map(|&s| s.unsigned_abs()).max().unwrap_or(0);
    if peak == 0 {
        return;
    }

    let gain = (0.95 * 32768.0 / peak as f64).min(10.0);
    for sample in samples.iter_mut() {
        *sample = ((*sample as f64) * gain).round().clamp(-32768.0, 32767.0) as i16;
    }
}

struct HighPass {
    prev_x: f64,
    prev_y: f64,
}

impl HighPass {
    fn new() -> Self {
        HighPass {
            prev_x: 0.0,
            prev_y: 0.0,
        }
    }

    fn process(&mut self, frame: &mut [i16]) {
        for sample in frame.iter_mut() {
            let x = *sample as f64;
            let y = x - self.prev_x + 0.999 * self.prev_y;
            self.prev_x = x;
            self.prev_y = y;
            *sample = y.round().clamp(-32768.0, 32767.0) as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn silence() -> Vec<i16> {
        vec![0; FRAME_SAMPLES]
    }

    fn tone(amplitude: f64) -> Vec<i16> {
        (0..FRAME_SAMPLES)
            .map(|i| {
                let t = i as f64 / SAMPLE_RATE as f64;
                (amplitude * (2.0 * std::f64::consts::PI * 440.0 * t).sin()) as i16
            })
            .collect()
    }

    fn feed(vad: &mut Vad, frame: &[i16], times: usize) -> Vec<VadEvent> {
        (0..times).map(|_| vad.push_frame(frame)).collect()
    }

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as f64 / (1u64 << 31) as f64) * 2.0 - 1.0
        }
    }

    fn at(samples: &mut [f64], start_ms: usize, burst: &[f64]) {
        let start = start_ms * SAMPLE_RATE as usize / 1000;
        for (i, value) in burst.iter().enumerate() {
            if let Some(slot) = samples.get_mut(start + i) {
                *slot += value;
            }
        }
    }

    fn thump(rng: &mut Lcg, hz: f64, decay_ms: f64, amplitude: f64, hiss: f64) -> Vec<f64> {
        let len = (decay_ms * 6.0 * SAMPLE_RATE as f64 / 1000.0) as usize;
        (0..len)
            .map(|i| {
                let t = i as f64 / SAMPLE_RATE as f64;
                let envelope = (-t * 1000.0 / decay_ms).exp();
                let tone = (2.0 * std::f64::consts::PI * hz * t).sin();
                amplitude * envelope * (tone + hiss * rng.next())
            })
            .collect()
    }

    fn room(rng: &mut Lcg, total_ms: usize) -> Vec<f64> {
        (0..total_ms * SAMPLE_RATE as usize / 1000)
            .map(|_| 45.0 * rng.next())
            .collect()
    }

    fn to_pcm(samples: &[f64]) -> Vec<i16> {
        samples
            .iter()
            .map(|s| s.round().clamp(-32768.0, 32767.0) as i16)
            .collect()
    }

    fn noise_clips() -> Vec<(&'static str, Vec<i16>)> {
        let mut rng = Lcg(7);
        let mut clips = Vec::new();

        let mut one = room(&mut rng, 2500);
        let burst = thump(&mut rng, 300.0, 25.0, 9000.0, 0.6);
        at(&mut one, 1000, &burst);
        clips.push(("single_knock", to_pcm(&one)));

        let mut many = room(&mut rng, 3500);
        for ms in [1000, 1250, 1500, 1800, 2050] {
            let burst = thump(&mut rng, 300.0 + ms as f64 / 20.0, 25.0, 9000.0, 0.6);
            at(&mut many, ms, &burst);
        }
        clips.push(("several_knocks", to_pcm(&many)));

        let mut clap = room(&mut rng, 2500);
        let burst = thump(&mut rng, 1800.0, 30.0, 14000.0, 4.0);
        at(&mut clap, 1000, &burst);
        let burst = thump(&mut rng, 1800.0, 60.0, 8000.0, 4.0);
        at(&mut clap, 1060, &burst);
        clips.push(("clap", to_pcm(&clap)));

        let mut door = room(&mut rng, 3000);
        let burst = thump(&mut rng, 90.0, 120.0, 16000.0, 0.3);
        at(&mut door, 1000, &burst);
        let burst = thump(&mut rng, 400.0, 40.0, 6000.0, 1.0);
        at(&mut door, 1010, &burst);
        clips.push(("door_thud", to_pcm(&door)));

        let mut keys = room(&mut rng, 4500);
        for k in 0..14 {
            let burst = thump(&mut rng, 2500.0, 6.0, 6000.0, 3.0);
            at(&mut keys, 1000 + k * 190 + (k % 3) * 30, &burst);
        }
        clips.push(("keyboard_taps", to_pcm(&keys)));

        clips
    }

    fn verdicts(clip: &[i16]) -> (usize, usize) {
        let mut vad = Vad::new();
        let mut utterances = 0;
        let mut too_short = 0;
        let mut padded = clip.to_vec();
        padded.extend(vec![0; SAMPLE_RATE as usize * 2]);
        for frame in padded.as_chunks::<FRAME_SAMPLES>().0 {
            match vad.push_frame(frame) {
                VadEvent::Utterance(_) => utterances += 1,
                VadEvent::TooShort => too_short += 1,
                _ => {}
            }
        }
        (utterances, too_short)
    }

    fn read_wav(path: &std::path::Path) -> Vec<i16> {
        let bytes = std::fs::read(path).unwrap();
        let mut at = 12;
        while at + 8 <= bytes.len() {
            let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
            if &bytes[at..at + 4] == b"data" {
                let end = (at + 8 + size).min(bytes.len());
                return bytes[at + 8..end]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i16::from_le_bytes(*b))
                    .collect();
            }
            at += 8 + size;
        }
        Vec::new()
    }

    fn lead_in(clip: &[i16]) -> Vec<i16> {
        let mut rng = Lcg(3);
        let mut out = to_pcm(&room(&mut rng, 1000));
        out.extend_from_slice(clip);
        out
    }

    fn noise_clip(name: &str) -> Vec<i16> {
        noise_clips()
            .into_iter()
            .find(|(n, _)| *n == name)
            .unwrap()
            .1
    }

    #[test]
    fn a_single_knock_does_not_open_an_utterance() {
        assert_eq!(verdicts(&noise_clip("single_knock")).0, 0);
    }

    #[test]
    fn several_knocks_do_not_add_up_to_an_utterance() {
        assert_eq!(verdicts(&noise_clip("several_knocks")).0, 0);
    }

    #[test]
    fn a_clap_does_not_open_an_utterance() {
        assert_eq!(verdicts(&noise_clip("clap")).0, 0);
    }

    #[test]
    fn a_door_thud_does_not_open_an_utterance() {
        assert_eq!(verdicts(&noise_clip("door_thud")).0, 0);
    }

    #[test]
    fn keyboard_taps_do_not_open_an_utterance() {
        assert_eq!(verdicts(&noise_clip("keyboard_taps")).0, 0);
    }

    #[test]
    fn a_fast_onset_word_that_fades_slowly_still_opens_an_utterance() {
        for fade_ms in [350.0, 250.0] {
            let mut rng = Lcg(21);
            let mut clip = to_pcm(&room(&mut rng, 1000));
            for i in 0..(SAMPLE_RATE as usize * 4 / 10) {
                let t = i as f64 / SAMPLE_RATE as f64;
                let envelope = (1.0 - t * 1000.0 / (fade_ms * 1.15)).max(0.1);
                let syllable = 1.0 + 0.2 * (2.0 * std::f64::consts::PI * 5.0 * t).sin();
                let voice = 7000.0 * envelope * syllable;
                clip.push((voice * (2.0 * std::f64::consts::PI * 160.0 * t).sin()) as i16);
            }
            assert_eq!(verdicts(&clip).0, 1, "fade {fade_ms} ms");
        }
    }

    #[test]
    fn a_short_spoken_word_still_opens_an_utterance() {
        let mut rng = Lcg(11);
        let mut clip = to_pcm(&room(&mut rng, 1000));
        for i in 0..(SAMPLE_RATE as usize * 3 / 10) {
            let t = i as f64 / SAMPLE_RATE as f64;
            let swell = (std::f64::consts::PI * i as f64 / (SAMPLE_RATE as f64 * 0.3)).sin();
            let voice = 5000.0 * swell * (2.0 * std::f64::consts::PI * 180.0 * t).sin();
            clip.push(voice as i16);
        }
        assert_eq!(verdicts(&clip).0, 1);
    }

    #[test]
    fn a_dying_ring_does_not_open_an_utterance() {
        let ring: Vec<f64> = (0..SAMPLE_RATE as usize / 2)
            .map(|i| {
                let t = i as f64 / SAMPLE_RATE as f64;
                8000.0 * (-t * 14.0).exp() * (2.0 * std::f64::consts::PI * 200.0 * t).sin()
            })
            .collect();
        let mut rng = Lcg(5);
        let mut clip = to_pcm(&room(&mut rng, 1000));
        clip.extend(to_pcm(&ring));
        assert_eq!(verdicts(&clip).0, 0);
    }

    #[test]
    #[ignore = "diagnostic: JUMABEK_NOISE_OUT dumps the noise wavs, JUMABEK_SPEECH_DIR runs speech wavs"]
    fn diagnose_the_detector_on_noise_and_speech() {
        for (name, clip) in noise_clips() {
            let (utterances, too_short) = verdicts(&clip);
            println!("VAD {name}: utterances={utterances} too_short={too_short}");
            if let Ok(dir) = std::env::var("JUMABEK_NOISE_OUT") {
                let path = std::path::Path::new(&dir).join(format!("{name}.wav"));
                std::fs::write(path, crate::voice::wav::pcm_to_wav(&clip)).unwrap();
            }
        }
        if let Ok(dir) = std::env::var("JUMABEK_SPEECH_DIR") {
            let mut files: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "wav"))
                .filter(|p| {
                    !p.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("full_")
                })
                .collect();
            files.sort();
            for file in files {
                let clip = lead_in(&read_wav(&file));
                let (utterances, too_short) = verdicts(&clip);
                println!(
                    "VAD {}: utterances={utterances} too_short={too_short}",
                    file.file_name().unwrap().to_string_lossy()
                );
            }
        }
    }

    #[test]
    fn silence_stays_quiet() {
        let mut vad = Vad::new();
        for event in feed(&mut vad, &silence(), 40) {
            assert_eq!(event, VadEvent::Quiet);
        }
    }

    #[test]
    fn speech_then_silence_yields_an_utterance() {
        let mut vad = Vad::new();
        feed(&mut vad, &silence(), 20);

        let during = feed(&mut vad, &tone(6000.0), 40);
        assert!(during.iter().all(|e| *e == VadEvent::Speaking));

        let mut got = None;
        for _ in 0..SILENCE_FRAMES + 5 {
            if let VadEvent::Utterance(samples) = vad.push_frame(&silence()) {
                got = Some(samples);
                break;
            }
        }

        let samples = got.expect("utterance was never emitted");
        assert!(samples.len() >= MIN_SPEECH_SAMPLES);
    }

    #[test]
    fn trailing_silence_is_trimmed_off_the_utterance() {
        let mut vad = Vad::new();
        feed(&mut vad, &silence(), 20);

        let voiced_frames = 40;
        feed(&mut vad, &tone(6000.0), voiced_frames);

        let mut got = None;
        for _ in 0..SILENCE_FRAMES + 5 {
            if let VadEvent::Utterance(samples) = vad.push_frame(&silence()) {
                got = Some(samples);
                break;
            }
        }

        let samples = got.expect("utterance was never emitted");
        let voiced = voiced_frames * FRAME_SAMPLES;
        let cap = voiced + (TRAILING_SILENCE_KEPT + 1) * FRAME_SAMPLES;

        assert!(
            samples.len() <= cap,
            "kept {} samples, expected at most {} — trailing silence was not trimmed",
            samples.len(),
            cap
        );
    }

    #[test]
    fn a_short_blip_is_discarded() {
        let mut vad = Vad::new();
        feed(&mut vad, &silence(), 20);
        feed(&mut vad, &tone(6000.0), 2);

        let mut verdict = None;
        for _ in 0..SILENCE_FRAMES + 5 {
            match vad.push_frame(&silence()) {
                VadEvent::Speaking => {}
                other => {
                    verdict = Some(other);
                    break;
                }
            }
        }

        assert_eq!(verdict, Some(VadEvent::TooShort));
    }

    #[test]
    fn quiet_room_noise_does_not_trigger_speech() {
        let mut vad = Vad::new();
        for event in feed(&mut vad, &tone(20.0), 60) {
            assert_eq!(event, VadEvent::Quiet, "noise floor {}", vad.noise_floor());
        }
    }

    #[test]
    fn endless_speech_is_cut_at_the_cap() {
        let mut vad = Vad::new();
        feed(&mut vad, &silence(), 20);

        let frames_needed = MAX_SPEECH_SAMPLES / FRAME_SAMPLES + 2;
        let mut cut = false;
        for _ in 0..frames_needed {
            if let VadEvent::Utterance(samples) = vad.push_frame(&tone(6000.0)) {
                assert!(samples.len() >= MAX_SPEECH_SAMPLES);
                cut = true;
                break;
            }
        }

        assert!(cut, "speech was never cut off");
    }

    #[test]
    fn reset_drops_a_half_captured_utterance() {
        let mut vad = Vad::new();
        feed(&mut vad, &silence(), 20);
        feed(&mut vad, &tone(6000.0), 30);

        vad.reset();

        for _ in 0..SILENCE_FRAMES + 5 {
            assert_eq!(vad.push_frame(&silence()), VadEvent::Quiet);
        }
    }

    #[test]
    fn normalize_lifts_a_quiet_signal() {
        let mut samples = tone(1000.0);
        normalize(&mut samples);
        let peak = samples.iter().map(|&s| s.unsigned_abs()).max().unwrap();
        assert!(peak > 8_000, "peak stayed at {peak}");
    }
}
