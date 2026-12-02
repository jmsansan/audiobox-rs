//! Spectral overlap of two aligned signals (#125).
use audiobox::analyze::{MAX_OVERLAP_BANDS, OverlapOptions};
use audiobox::{Audio, ErrorCode};

const RATE: u32 = 48_000;

/// One second of the sum of sines of these frequencies, each of amplitude 0.25.
fn tones(hz: &[f64]) -> Vec<f32> {
    (0..RATE as usize)
        .map(|i| {
            let t = i as f64 / f64::from(RATE);
            hz.iter()
                .map(|f| 0.25 * (2.0 * std::f64::consts::PI * f * t).sin())
                .sum::<f64>() as f32
        })
        .collect()
}

fn mono(hz: &[f64]) -> Audio {
    Audio::new(vec![tones(hz)], RATE).unwrap()
}

/// The band holding `hz`.
fn band_of(overlap: &audiobox::analyze::SpectralOverlap, hz: f64) -> usize {
    overlap
        .bands
        .iter()
        .position(|b| b.lower_hz <= hz && hz < b.upper_hz)
        .unwrap()
}

#[test]
fn disjoint_partly_overlapping_and_identical_spectra() {
    let options = OverlapOptions::new(4096, 2048);
    // Far apart: no band is active in both.
    let low = mono(&[110.0]);
    let high = mono(&[5_000.0]);
    let disjoint = low.spectral_overlap(&high, &options).unwrap();
    let summary = disjoint.summary(0..RATE as usize).unwrap();
    assert!(summary.iter().all(|b| b.both_active == 0));
    assert!(summary.iter().any(|b| b.a_active > 0));
    assert!(summary.iter().any(|b| b.b_active > 0));
    // Sharing one tone, at the same level: that band overlaps fully, the others not
    // at all.
    let a = mono(&[300.0, 2_000.0]);
    let b = mono(&[2_000.0, 9_000.0]);
    let partly = a.spectral_overlap(&b, &options).unwrap();
    let summary = partly.summary(0..RATE as usize).unwrap();
    let shared = band_of(&partly, 2_000.0);
    assert_eq!(summary[shared].both_active, summary[shared].frames);
    let mean = summary[shared].mean_overlap.unwrap();
    assert!((mean - 1.0).abs() < 1e-3, "{mean}");
    for hz in [300.0, 9_000.0] {
        assert_eq!(summary[band_of(&partly, hz)].both_active, 0, "{hz}");
    }
    // The same tone 20 dB quieter in B: an overlap of a hundredth of the energy.
    let quiet = Audio::new(
        vec![tones(&[2_000.0]).iter().map(|s| s * 0.1).collect()],
        RATE,
    )
    .unwrap();
    let ratio = mono(&[2_000.0]).spectral_overlap(&quiet, &options).unwrap();
    let summary = ratio.summary(0..RATE as usize).unwrap();
    let band = &summary[band_of(&ratio, 2_000.0)];
    let mean = band.mean_overlap.unwrap();
    assert!((mean - 0.01).abs() < 1e-4, "{mean}");
    let energy = band.energy_overlap.unwrap();
    assert!((energy - 0.01).abs() < 1e-4, "{energy}");
    // A signal against itself: every band active in it overlaps by exactly 1.
    let identical = a.spectral_overlap(&a, &options).unwrap();
    for cell in &identical.cells {
        assert_eq!(cell.a_db, cell.b_db);
        if cell.a_db.is_some() {
            assert_eq!(cell.overlap, Some(1.0));
        }
    }
}

#[test]
fn bands_frames_and_channels() {
    let options = OverlapOptions::new(2048, 1024);
    let a = mono(&[440.0]);
    let overlap = a.spectral_overlap(&a, &options).unwrap();
    // 24 bands from 40 Hz to 16 kHz, contiguous, widening with frequency.
    assert_eq!(overlap.bands.len(), 24);
    assert_eq!(overlap.bands[0].lower_hz, 40.0);
    assert_eq!(overlap.bands[23].upper_hz, 16_000.0);
    for pair in overlap.bands.windows(2) {
        assert_eq!(pair[0].upper_hz, pair[1].lower_hz);
        assert!(pair[1].upper_hz - pair[1].lower_hz > pair[0].upper_hz - pair[0].lower_hz);
    }
    // Whole frames of the shared length, one cell per frame and band.
    let frames = (RATE as usize - 2048) / 1024 + 1;
    assert_eq!(overlap.frame_starts.len(), frames);
    assert_eq!(overlap.cells.len(), frames * 24);
    assert_eq!(overlap.frame(0).unwrap().len(), 24);
    assert!(overlap.frame(frames).is_none());
    // A shorter B: only the frames both hold.
    let short = Audio::new(vec![tones(&[440.0])[..10_000].to_vec()], RATE).unwrap();
    let shared = a.spectral_overlap(&short, &options).unwrap();
    assert_eq!(shared.input_frames, 10_000);
    // Stereo: a tone panned hard left overlaps a mono one on channel 0 and in the
    // mid signal, not on channel 1.
    let left = Audio::new(vec![tones(&[440.0]), vec![0.0; RATE as usize]], RATE).unwrap();
    let both = Audio::new(vec![tones(&[440.0]), tones(&[440.0])], RATE).unwrap();
    let band = band_of(&overlap, 440.0);
    let active = |channel: Option<usize>| {
        let o = left
            .spectral_overlap(&both, &OverlapOptions { channel, ..options })
            .unwrap();
        o.summary(0..RATE as usize).unwrap()[band].both_active
    };
    assert!(active(Some(0)) > 0);
    assert!(active(None) > 0);
    assert_eq!(active(Some(1)), 0);
}

#[test]
fn silence_short_inputs_and_errors() {
    let options = OverlapOptions::new(2048, 1024);
    // Silence is never active.
    let silent = Audio::new(vec![vec![0.0; RATE as usize]], RATE).unwrap();
    let o = silent.spectral_overlap(&mono(&[440.0]), &options).unwrap();
    assert!(
        o.cells
            .iter()
            .all(|c| c.a_db.is_none() && c.overlap.is_none())
    );
    assert!(
        o.summary(0..RATE as usize)
            .unwrap()
            .iter()
            .all(|b| b.mean_overlap.is_none())
    );
    // A short input is one padded frame; an empty one has none.
    let short = Audio::new(vec![tones(&[440.0])[..100].to_vec()], RATE).unwrap();
    assert_eq!(
        short
            .spectral_overlap(&short, &options)
            .unwrap()
            .frame_starts,
        [0]
    );
    let empty = Audio::new(vec![Vec::new()], RATE).unwrap();
    let none = empty.spectral_overlap(&empty, &options).unwrap();
    assert!(none.cells.is_empty());
    assert!(none.summary(0..0).unwrap().iter().all(|b| b.frames == 0));
    // Every value is finite.
    let o = mono(&[440.0, 3_000.0])
        .spectral_overlap(&mono(&[3_000.0]), &options)
        .unwrap();
    for c in &o.cells {
        for v in [c.a_db, c.b_db, c.overlap].into_iter().flatten() {
            assert!(v.is_finite());
        }
    }
    // Invalid options and inputs.
    let a = mono(&[440.0]);
    let other_rate = Audio::new(vec![tones(&[440.0])], 44_100).unwrap();
    let invalid = |o: OverlapOptions, b: &Audio| a.spectral_overlap(b, &o).unwrap_err().code;
    assert_eq!(invalid(options, &other_rate), ErrorCode::InvalidArgument);
    for bad in [
        OverlapOptions { hop: 0, ..options },
        OverlapOptions {
            bands: 0,
            ..options
        },
        OverlapOptions {
            bands: MAX_OVERLAP_BANDS + 1,
            ..options
        },
        OverlapOptions {
            min_hz: 0.0,
            ..options
        },
        OverlapOptions {
            min_hz: 30_000.0,
            ..options
        },
        OverlapOptions {
            floor_db: 3.0,
            ..options
        },
        OverlapOptions {
            floor_db: f64::NAN,
            ..options
        },
        OverlapOptions {
            channel: Some(1),
            ..options
        },
        OverlapOptions {
            fft_size: 1000,
            ..options
        },
    ] {
        assert_eq!(invalid(bad, &a), ErrorCode::InvalidArgument, "{bad:?}");
    }
    assert!(o.summary(0..RATE as usize + 1).is_err());
    // Too many cells for the limit.
    let long = Audio::new(vec![vec![0.1; RATE as usize * 60]], RATE).unwrap();
    let e = long
        .spectral_overlap(&long, &OverlapOptions { hop: 1, ..options })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::LimitExceeded);
}

#[test]
fn review_regressions() {
    let a = mono(&[1_000.0]);
    let options = OverlapOptions::new(1024, 512);
    let o = a.spectral_overlap(&a, &options).unwrap();
    // Frames past the last, however far, are `None`.
    assert!(o.frame(usize::MAX / 2 + 1).is_none());
    assert!(o.frame(usize::MAX).is_none());
    // A result whose cells were changed by hand is refused, not indexed.
    let mut starts = o.clone();
    starts.frame_starts.clear();
    assert!(starts.frame(0).is_none());
    let mut broken = o.clone();
    broken.cells.clear();
    assert_eq!(
        broken.summary(0..1).unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    // The floor is in dB of level: a tone 40 dB below another is active at −60 dB.
    let loud_quiet: Vec<f32> = tones(&[1_000.0])
        .iter()
        .zip(tones(&[5_000.0]))
        .map(|(l, q)| l + 0.01 * q)
        .collect();
    let b = Audio::new(vec![loud_quiet], RATE).unwrap();
    let o = b.spectral_overlap(&b, &options).unwrap();
    let quiet = band_of(&o, 5_000.0);
    assert!(o.frame(0).unwrap()[quiet].a_db.is_some());
    // A NaN upper edge is refused.
    let nan = OverlapOptions {
        max_hz: f64::NAN,
        ..options
    };
    let e = a.spectral_overlap(&a, &nan).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidArgument);
    // A tiny range still has increasing edges.
    let tiny = OverlapOptions {
        min_hz: 1e-14,
        max_hz: 2e-14,
        bands: 2,
        ..options
    };
    let o = a.spectral_overlap(&a, &tiny).unwrap();
    assert!(
        o.bands.iter().all(|b| b.lower_hz < b.upper_hz),
        "{:?}",
        o.bands
    );
    assert!(o.bands[0].upper_hz > 1e-14 && o.bands[0].upper_hz < 2e-14);
    // One frame at the largest hop reads only that frame.
    let o = a
        .spectral_overlap(
            &a,
            &OverlapOptions {
                hop: usize::MAX,
                ..options
            },
        )
        .unwrap();
    assert_eq!(o.frame_starts, [0]);
}
