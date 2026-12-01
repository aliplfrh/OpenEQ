use std::f64::consts::{PI, TAU};

pub const BAND_COUNT: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterKind {
    Peaking,
    LowPass,
    HighPass,
    LowShelf,
    HighShelf,
    Notch,
}

impl FilterKind {
    pub const ALL: [Self; 6] = [
        Self::Peaking,
        Self::LowPass,
        Self::HighPass,
        Self::LowShelf,
        Self::HighShelf,
        Self::Notch,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Peaking => "Peaking",
            Self::LowPass => "Low pass",
            Self::HighPass => "High pass",
            Self::LowShelf => "Low shelf",
            Self::HighShelf => "High shelf",
            Self::Notch => "Notch",
        }
    }

    pub fn uses_gain(self) -> bool {
        matches!(self, Self::Peaking | Self::LowShelf | Self::HighShelf)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub enabled: bool,
    pub kind: FilterKind,
    pub frequency_hz: f64,
    pub gain_db: f64,
    pub q: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub preamp_db: f64,
    pub bands: [Band; BAND_COUNT],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            preamp_db: 0.0,
            bands: [
                31.0, 62.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
            ]
            .map(|frequency_hz| Band {
                enabled: false,
                kind: FilterKind::Peaking,
                frequency_hz,
                gain_db: 0.0,
                q: std::f64::consts::FRAC_1_SQRT_2,
            }),
        }
    }
}

impl Settings {
    pub fn design(self, sample_rate: u32) -> Result<Design, String> {
        if sample_rate == 0 {
            return Err("The sample rate must be positive.".into());
        }
        if !(-30.0..=30.0).contains(&self.preamp_db) {
            return Err("Preamp must be between −30 and +30 dB.".into());
        }
        let mut filters = [None; BAND_COUNT];
        let nyquist = f64::from(sample_rate) / 2.0;
        for (index, band) in self.bands.into_iter().enumerate() {
            if !band.enabled {
                continue;
            }
            if !(band.frequency_hz.is_finite()
                && band.frequency_hz >= 1.0
                && band.frequency_hz < nyquist)
            {
                return Err(format!(
                    "Band {} frequency must be at least 1 Hz and below {} Hz.",
                    index + 1,
                    nyquist
                ));
            }
            if !(0.01..=100.0).contains(&band.q) || !(-30.0..=30.0).contains(&band.gain_db) {
                return Err(format!(
                    "Band {} requires Q between 0.01 and 100 and gain between −30 and +30 dB.",
                    index + 1
                ));
            }
            if self.enabled {
                filters[index] = Some(Coefficients::from_band(band, sample_rate));
            }
        }
        Ok(Design {
            filters,
            preamp: if self.enabled {
                10.0_f64.powf(self.preamp_db / 20.0)
            } else {
                1.0
            },
            sample_rate,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Coefficients {
    b: [f64; 3],
    a: [f64; 2],
}

impl Coefficients {
    fn from_band(band: Band, sample_rate: u32) -> Self {
        let q = band.q;
        let amplitude = 10.0_f64.powf(band.gain_db / 40.0);
        let root = amplitude.sqrt();
        let (numerator, denominator) = match band.kind {
            FilterKind::LowPass => ([1.0, 0.0, 0.0], [1.0, 1.0 / q, 1.0]),
            FilterKind::HighPass => ([0.0, 0.0, 1.0], [1.0, 1.0 / q, 1.0]),
            FilterKind::Notch => ([1.0, 0.0, 1.0], [1.0, 1.0 / q, 1.0]),
            FilterKind::Peaking => ([1.0, amplitude / q, 1.0], [1.0, 1.0 / (amplitude * q), 1.0]),
            FilterKind::LowShelf => (
                [amplitude * amplitude, amplitude * root / q, amplitude],
                [1.0, root / q, amplitude],
            ),
            FilterKind::HighShelf => (
                [amplitude, amplitude * root / q, amplitude * amplitude],
                [amplitude, root / q, 1.0],
            ),
        };
        let (sin, cos) = (PI * band.frequency_hz / f64::from(sample_rate)).sin_cos();
        let transform = |[p0, p1, p2]: [f64; 3]| {
            let low = p0 * sin * sin;
            let middle = p1 * sin * cos;
            let high = p2 * cos * cos;
            [low + middle + high, 2.0 * (low - high), low - middle + high]
        };
        let numerator = transform(numerator);
        let [a0, a1, a2] = transform(denominator);
        Self {
            b: numerator.map(|value| value / a0),
            a: [a1 / a0, a2 / a0],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Design {
    filters: [Option<Coefficients>; BAND_COUNT],
    preamp: f64,
    sample_rate: u32,
}

impl Design {
    pub fn response_db(self, frequency_hz: f64) -> f64 {
        let angle = TAU * frequency_hz / f64::from(self.sample_rate);
        let (sin1, cos1) = angle.sin_cos();
        let (sin2, cos2) = (2.0 * angle).sin_cos();
        let power = |[p0, p1, p2]: [f64; 3]| {
            (p0 + p1 * cos1 + p2 * cos2).powi(2) + (p1 * sin1 + p2 * sin2).powi(2)
        };
        let filters_db: f64 = self
            .filters
            .iter()
            .flatten()
            .map(|filter| 10.0 * (power(filter.b) / power([1.0, filter.a[0], filter.a[1]])).log10())
            .sum();
        filters_db + 20.0 * self.preamp.log10()
    }
}

struct Chain {
    design: Design,
    state: [[f64; 2]; BAND_COUNT],
}

impl Chain {
    fn new(design: Design) -> Self {
        Self {
            design,
            state: [[0.0; 2]; BAND_COUNT],
        }
    }

    fn process(&mut self, input: f32) -> f64 {
        let mut sample = f64::from(input) * self.design.preamp;
        for (filter, state) in self.design.filters.iter().zip(&mut self.state) {
            if let Some(filter) = filter {
                let output = filter.b[0] * sample + state[0];
                state[0] = filter.b[1] * sample - filter.a[0] * output + state[1];
                state[1] = filter.b[2] * sample - filter.a[1] * output;
                sample = output;
            }
        }
        sample
    }
}

pub struct Crossfade {
    active: Chain,
    incoming: Option<Chain>,
    pending: Option<Design>,
    length: u32,
    progressed: u32,
}

impl Crossfade {
    pub fn new(design: Design, length: u32) -> Self {
        Self {
            active: Chain::new(design),
            incoming: None,
            pending: None,
            length: length.max(1),
            progressed: 0,
        }
    }

    pub fn set_target(&mut self, target: Design) {
        if let Some(incoming) = &self.incoming {
            self.pending = (incoming.design != target).then_some(target);
        } else if self.active.design != target {
            self.incoming = Some(Chain::new(target));
            self.progressed = 0;
        }
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let current = self.active.process(input);
        let Some(incoming) = &mut self.incoming else {
            return current as f32;
        };
        self.progressed += 1;
        let weight = f64::from(self.progressed) / f64::from(self.length);
        let mixed = current * (1.0 - weight) + incoming.process(input) * weight;
        if self.progressed == self.length {
            self.active = self.incoming.take().expect("crossfade is in progress");
            if let Some(pending) = self.pending.take() {
                self.set_target(pending);
            }
        }
        mixed as f32
    }
}
