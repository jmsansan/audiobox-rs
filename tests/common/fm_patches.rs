//! Deterministic FM patches that visit every field's range, including both ends,
//! shared by the FM test suites.
use audiobox::synth::*;

struct Lcg(u64);
impl Lcg {
    fn next(&mut self, min: i64, max: i64) -> i64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let span = (max - min + 1) as u64;
        match (self.0 >> 33) % 5 {
            0 => min,
            1 => max,
            _ => min + ((self.0 >> 20) % span) as i64,
        }
    }
    fn four(&mut self) -> [u8; 4] {
        [0; 4].map(|_| self.next(0, 99) as u8)
    }
    fn curve(&mut self) -> FmCurve {
        [
            FmCurve::NegativeLinear,
            FmCurve::NegativeExponential,
            FmCurve::PositiveExponential,
            FmCurve::PositiveLinear,
        ][self.next(0, 3) as usize]
    }
}
pub fn generated(seed: u64) -> FmPatch {
    let mut r = Lcg(seed);
    let algorithm = r.next(1, 32) as u8;
    let routing = FmRouting::algorithm(algorithm).unwrap();
    let mut operators = [None; FM_OPERATORS];
    for (index, slot) in operators.iter_mut().enumerate() {
        let carrier = routing.is_carrier(index as u8 + 1);
        if !carrier && r.next(0, 3) == 0 {
            continue;
        }
        let frequency = if r.next(0, 2) == 0 {
            FmFrequency::Fixed {
                decade: r.next(0, 3) as u8,
                fine: r.next(0, 99) as u8,
            }
        } else {
            FmFrequency::Ratio {
                coarse: r.next(0, 31) as u8,
                fine: r.next(0, 99) as u8,
            }
        };
        *slot = Some(FmOperator {
            frequency,
            detune: r.next(-7, 7) as i8,
            level: r.next(0, 99) as u8,
            envelope: FmEnvelope {
                rates: r.four(),
                levels: r.four(),
            },
            scaling: FmScaling {
                break_point: r.next(0, 99) as u8,
                left_depth: r.next(0, 99) as u8,
                right_depth: r.next(0, 99) as u8,
                left_curve: r.curve(),
                right_curve: r.curve(),
            },
            rate_scaling: r.next(0, 7) as u8,
            velocity: r.next(0, 7) as u8,
            amplitude_sensitivity: r.next(0, 3) as u8,
        });
    }
    let mono = r.next(0, 3) == 0;
    let unison = r.next(1, 8) as u8;
    let voices = if mono {
        1
    } else {
        r.next(1, (32 / unison as i64).min(16)) as u8
    };
    let waves = [
        FmLfoWave::Triangle,
        FmLfoWave::SawDown,
        FmLfoWave::SawUp,
        FmLfoWave::Square,
        FmLfoWave::Sine,
        FmLfoWave::SampleHold,
    ];
    FmPatch {
        name: format!("p_{seed}-x"),
        volume: r.next(0, 15) as u8,
        voice: Fm {
            algorithm,
            feedback: r.next(0, 7) as u8,
            key_sync: r.next(0, 1) == 0,
            transpose: r.next(-24, 24) as i8,
            operators,
            pitch_envelope: FmEnvelope {
                rates: r.four(),
                levels: r.four(),
            },
            lfo: FmLfo {
                wave: waves[r.next(0, 5) as usize],
                speed: r.next(0, 99) as u8,
                delay: r.next(0, 99) as u8,
                pitch_depth: r.next(0, 99) as u8,
                amplitude_depth: r.next(0, 99) as u8,
                key_sync: r.next(0, 1) == 0,
                pitch_sensitivity: r.next(0, 7) as u8,
                beats: (r.next(0, 1) == 0).then(|| (r.next(1, 64) as u16, r.next(1, 64) as u16)),
                seed: r.next(0, u32::MAX as i64) as u32,
            },
            voices,
            unison,
            unison_detune: r.next(0, 100) as u16,
            spread: r.next(0, 100) as u8,
            pan: r.next(-100, 100) as i8,
            glide_ms: if mono { r.next(0, 60000) as u32 } else { 0 },
            legato: mono && r.next(0, 1) == 0,
            oversample: r.next(1, 2) as u8,
        },
    }
}
