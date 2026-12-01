use ringbuf::traits::Consumer;

pub enum RouteSample {
    Waiting,
    Underrun,
    Frame(f32),
}

pub struct SampleBridge {
    target_frames: usize,
    nominal_step: f64,
    correction: f64,
    phase: f64,
    pair: Option<[f32; 2]>,
}

impl SampleBridge {
    pub fn new(input_rate: u32, output_rate: u32, target_frames: usize) -> Self {
        Self {
            target_frames: target_frames.max(2),
            nominal_step: f64::from(input_rate) / f64::from(output_rate),
            correction: 0.0,
            phase: 0.0,
            pair: None,
        }
    }

    pub fn update_backlog(&mut self, queued_frames: usize) {
        let error = queued_frames as f64 / self.target_frames as f64 - 1.0;
        let target_correction = (error * 0.002).clamp(-0.005, 0.005);
        self.correction += (target_correction - self.correction) * 0.1;
    }

    pub fn next(&mut self, reader: &mut impl Consumer<Item = f32>) -> RouteSample {
        let mut pair = match self.pair {
            Some(pair) => pair,
            None if reader.occupied_len() < self.target_frames => return RouteSample::Waiting,
            None => {
                self.phase = 0.0;
                self.correction = 0.0;
                [
                    reader.try_pop().expect("at least two frames queued"),
                    reader.try_pop().expect("at least two frames queued"),
                ]
            }
        };

        while self.phase >= 1.0 {
            let Some(frame) = reader.try_pop() else {
                self.pair = None;
                return RouteSample::Underrun;
            };
            pair = [pair[1], frame];
            self.phase -= 1.0;
        }

        let frame = pair[0] + (pair[1] - pair[0]) * self.phase as f32;
        self.phase += self.nominal_step * (1.0 + self.correction);
        self.pair = Some(pair);
        RouteSample::Frame(frame)
    }
}
