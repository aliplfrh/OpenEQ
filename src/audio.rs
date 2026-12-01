use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use openeq::dsp::{Crossfade, Design, Settings};
use openeq::routing::{RouteSample, SampleBridge};
use ringbuf::{HeapCons, HeapProd, HeapRb, traits::*};

pub struct Endpoint {
    pub name: String,
    pub sample_rate: Option<u32>,
    device: cpal::Device,
}

pub struct Devices {
    pub microphones: Vec<Endpoint>,
    pub outputs: Vec<Endpoint>,
}

pub const VIRTUAL_OUTPUT: &str = "CABLE Input (VB-Audio Virtual Cable)";

#[allow(dead_code)]
pub fn virtual_output_fallback() -> &'static str {
    VIRTUAL_OUTPUT
}

#[allow(dead_code)]
pub fn unique_device_index<'a>(
    names: impl IntoIterator<Item = &'a str>,
    expected: &str,
) -> Option<usize> {
    let mut found = None;
    for (index, name) in names.into_iter().enumerate() {
        if name == expected {
            if found.is_some() {
                return None;
            }
            found = Some(index);
        }
    }
    found
}

pub fn is_system_input(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "stereo mix",
        "what u hear",
        "wave out mix",
        "loopback",
        "sound mapper",
    ]
    .iter()
    .any(|marker| name.contains(marker))
}

impl Devices {
    pub fn discover() -> Result<Self, String> {
        let host = cpal::default_host();
        let inputs = host.input_devices().map_err(|error| error.to_string())?;
        let outputs = host.output_devices().map_err(|error| error.to_string())?;
        let endpoint =
            |device: cpal::Device, config: Result<cpal::SupportedStreamConfig, _>| Endpoint {
                name: device.name().unwrap_or_else(|_| "Unnamed device".into()),
                sample_rate: config.ok().map(|config| config.sample_rate().0),
                device,
            };
        Ok(Self {
            microphones: inputs
                .map(|device| {
                    let config = device.default_input_config();
                    endpoint(device, config)
                })
                .collect(),
            outputs: outputs
                .map(|device| {
                    let config = device.default_output_config();
                    endpoint(device, config)
                })
                .collect(),
        })
    }
}

#[derive(Default)]
struct AudioStats {
    peak: AtomicU32,
    clipped: AtomicU64,
    underruns: AtomicU64,
    dropped: AtomicU64,
    failure: AtomicU8,
}

pub struct AudioStatus {
    pub peak: f32,
    pub clipped: u64,
    pub underruns: u64,
    pub dropped: u64,
    pub error: Option<&'static str>,
}

pub struct AudioRoute {
    _input: Stream,
    _output: Stream,
    updates: HeapProd<Design>,
    stats: Arc<AudioStats>,
    pub output_rate: u32,
}

macro_rules! stream_for_format {
    ($format:expr, $build:ident $(, $argument:expr)*) => {
        match $format {
            SampleFormat::I8 => $build::<i8>($($argument),*),
            SampleFormat::I16 => $build::<i16>($($argument),*),
            SampleFormat::I32 => $build::<i32>($($argument),*),
            SampleFormat::I64 => $build::<i64>($($argument),*),
            SampleFormat::U8 => $build::<u8>($($argument),*),
            SampleFormat::U16 => $build::<u16>($($argument),*),
            SampleFormat::U32 => $build::<u32>($($argument),*),
            SampleFormat::U64 => $build::<u64>($($argument),*),
            SampleFormat::F32 => $build::<f32>($($argument),*),
            SampleFormat::F64 => $build::<f64>($($argument),*),
            format => return Err(format!("Unsupported sample format: {format:?}.")),
        }
    };
}

impl AudioRoute {
    pub fn start(input: &Endpoint, output: &Endpoint, settings: Settings) -> Result<Self, String> {
        let input_config = input
            .device
            .default_input_config()
            .map_err(|error| format!("Microphone format: {error}"))?;
        let output_config = output
            .device
            .default_output_config()
            .map_err(|error| format!("Output format: {error}"))?;
        let input_rate = input_config.sample_rate().0;
        let output_rate = output_config.sample_rate().0;
        let design = settings.design(output_rate)?;
        if input_rate == 0 || input_config.channels() == 0 || output_config.channels() == 0 {
            return Err("The selected devices did not provide a usable audio format.".into());
        }

        let (writer, reader) = HeapRb::new((input_rate as usize / 5).max(2)).split();
        let (updates, designs) = HeapRb::new(2).split();
        let stats = Arc::new(AudioStats::default());
        let input_stream = stream_for_format!(
            input_config.sample_format(),
            build_input,
            &input.device,
            &input_config.config(),
            writer,
            Arc::clone(&stats)
        )
        .map_err(|error| format!("Could not open the microphone: {error}"))?;
        let renderer = Renderer {
            bridge: SampleBridge::new(input_rate, output_rate, input_rate as usize / 40),
            reader,
            dsp: Crossfade::new(design, output_rate / 40),
            designs,
        };
        let output_stream = stream_for_format!(
            output_config.sample_format(),
            build_output,
            &output.device,
            &output_config.config(),
            renderer,
            Arc::clone(&stats)
        )
        .map_err(|error| format!("Could not open the output: {error}"))?;

        input_stream
            .play()
            .map_err(|error| format!("Could not start microphone capture: {error}"))?;
        output_stream
            .play()
            .map_err(|error| format!("Could not start audio output: {error}"))?;
        Ok(Self {
            _input: input_stream,
            _output: output_stream,
            updates,
            stats,
            output_rate,
        })
    }

    pub fn try_update(&mut self, design: Design) -> bool {
        self.updates.try_push(design).is_ok()
    }

    pub fn status(&self) -> AudioStatus {
        AudioStatus {
            peak: f32::from_bits(self.stats.peak.swap(0, Ordering::Relaxed)),
            clipped: self.stats.clipped.load(Ordering::Relaxed),
            underruns: self.stats.underruns.load(Ordering::Relaxed),
            dropped: self.stats.dropped.load(Ordering::Relaxed),
            error: match self.stats.failure.load(Ordering::Relaxed) {
                1 => Some("The microphone stream stopped. Check the device and start again."),
                2 => Some("The output stream stopped. Check the device and start again."),
                _ => None,
            },
        }
    }
}

fn build_input<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut queue: HeapProd<f32>,
    stats: Arc<AudioStats>,
) -> Result<Stream, cpal::BuildStreamError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let errors = Arc::clone(&stats);
    device.build_input_stream(
        config,
        move |data: &[T], _| {
            let mut dropped = 0;
            for frame in data.chunks_exact(channels) {
                let sum = frame
                    .iter()
                    .copied()
                    .map(|sample| {
                        let value = sample.to_sample::<f32>();
                        if value.is_finite() { value } else { 0.0 }
                    })
                    .sum::<f32>();
                if queue.try_push(sum / channels as f32).is_err() {
                    dropped += 1;
                }
            }
            stats.dropped.fetch_add(dropped, Ordering::Relaxed);
        },
        move |_| errors.failure.store(1, Ordering::Relaxed),
        None,
    )
}

struct Renderer {
    bridge: SampleBridge,
    reader: HeapCons<f32>,
    dsp: Crossfade,
    designs: HeapCons<Design>,
}

fn build_output<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut renderer: Renderer,
    stats: Arc<AudioStats>,
) -> Result<Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let errors = Arc::clone(&stats);
    device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            if let Some(latest) = renderer.designs.pop_iter().last() {
                renderer.dsp.set_target(latest);
            }
            renderer
                .bridge
                .update_backlog(renderer.reader.occupied_len());
            let mut clipped = 0;
            let mut underruns = 0;
            let mut peak = 0.0_f32;
            for frame in data.chunks_exact_mut(channels) {
                let sample = match renderer.bridge.next(&mut renderer.reader) {
                    RouteSample::Frame(sample) => renderer.dsp.process(sample),
                    missing => {
                        underruns += u64::from(matches!(missing, RouteSample::Underrun));
                        renderer.dsp.process(0.0);
                        0.0
                    }
                };
                let magnitude = sample.abs();
                peak = peak.max(magnitude);
                clipped += u64::from(magnitude >= 1.0);
                frame.fill(T::from_sample(sample.clamp(-1.0, 1.0 - f32::EPSILON / 2.0)));
            }
            stats.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
            stats.clipped.fetch_add(clipped, Ordering::Relaxed);
            stats.underruns.fetch_add(underruns, Ordering::Relaxed);
        },
        move |_| errors.failure.store(2, Ordering::Relaxed),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::{is_system_input, unique_device_index};

    #[test]
    fn virtual_route_accepts_only_one_exact_playback_device() {
        let output = "CABLE Input (VB-Audio Virtual Cable)";
        assert_eq!(
            unique_device_index(
                ["Speakers", "CABLE In 16ch (VB-Audio Virtual Cable)", output],
                output
            ),
            Some(2)
        );
        assert_eq!(
            unique_device_index(["Speakers", "CABLE Input Monitor"], output),
            None
        );
        assert_eq!(unique_device_index([output, output], output), None);
    }

    #[test]
    fn system_loopback_inputs_are_not_offered_as_microphones() {
        assert!(is_system_input("Stereo Mix (Realtek(R) Audio)"));
        assert!(is_system_input("What U Hear (Sound Blaster)"));
        assert!(!is_system_input("Microphone Array (Realtek(R) Audio)"));
    }
}
