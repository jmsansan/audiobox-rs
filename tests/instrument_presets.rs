#![cfg(feature = "synth")]
//! The built-in instrument presets: they parse, override cleanly, stay bounded and are
//! pinned.
use audiobox::ErrorCode;
use audiobox::synth::*;

const RATE: u32 = 32_000;
const GUIDE: &str = include_str!("../docs/instrument-presets.md");

/// The instrument that a score line with these keys defines.
fn line(keys: &str) -> Result<Instrument, ParseError> {
    let score = Score::parse(&format!("instrument p {keys}\nchannel a=@p c"))?;
    Ok(score.instruments()[0].1.clone())
}
fn preset(name: &str) -> Instrument {
    Instrument::preset(name).unwrap()
}
fn wide(instrument: &mut Instrument) -> &mut Synthwave {
    instrument.synthwave.as_mut().unwrap()
}
fn filter(instrument: &mut Instrument) -> &mut VoiceFilter {
    wide(instrument).filter.as_mut().unwrap()
}
fn chords(name: &str) -> bool {
    preset(name).synthwave.is_some_and(|w| w.voices > 1)
}
/// Interleaved stereo at full gain.
fn render(name: &str, notes: &str) -> Vec<f32> {
    let options = RenderOptions {
        gain: 1.0,
        ..RenderOptions::default()
    };
    let text = format!("tempo 120\ninstrument p preset={name}\nchannel a=@p {notes}");
    let score = Score::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let audio = score.render_stereo_with(RATE, &options).unwrap();
    audio.to_interleaved()
}
fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |m, &x| m.max(x.abs()))
}

#[test]
fn every_preset_is_the_instrument_its_guide_prints() {
    // A Windows checkout may turn the guide's line ends into CRLF.
    let guide = GUIDE.replace("\r\n", "\n");
    assert_eq!(INSTRUMENT_PRESETS.len(), 12);
    for name in INSTRUMENT_PRESETS {
        let instrument = preset(name);
        instrument.validate().unwrap();
        assert_eq!(
            line(&format!("preset={name}")).unwrap(),
            instrument,
            "{name}"
        );
        // The first text block under the preset's heading holds all its keys.
        let entry = guide.split(&format!("### `{name}`\n")).nth(1);
        let block = entry
            .and_then(|text| text.split("```text\n").nth(1))
            .and_then(|text| text.split("```").next())
            .unwrap_or_else(|| panic!("{name} is missing from the guide"));
        let keys = block.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(line(&keys).unwrap(), instrument, "{name} in the guide");
        assert!(
            guide.contains(&format!("\n| `{name}` |")),
            "{name} is measured"
        );
    }
    for unknown in ["", "Pad", "pad ", "piano"] {
        assert!(Instrument::preset(unknown).is_none(), "{unknown:?}");
    }
}

#[test]
fn a_key_changes_only_what_it_names() {
    for name in INSTRUMENT_PRESETS {
        let mut expected = preset(name);
        expected.volume = 3;
        expected.envelope.release_ms = 77;
        // `preset=` may stand anywhere on the line.
        for text in [
            format!("preset={name} volume=3 release=77"),
            format!("volume=3 preset={name} release=77"),
            format!("release=77 volume=3 preset={name}"),
        ] {
            assert_eq!(line(&text).unwrap(), expected, "{text}");
        }
    }
    let check = |text: &str, change: &dyn Fn(&mut Instrument)| {
        let name = text.split("preset=").nth(1).unwrap();
        let mut expected = preset(name.split(' ').next().unwrap());
        let before = expected.clone();
        change(&mut expected);
        assert_ne!(expected, before, "{text} changes something");
        assert_eq!(line(text).unwrap(), expected, "{text}");
    };
    // A key the preset sets, one it leaves at its default, and one of every kind.
    check("preset=bass cutoff=700", &|i| filter(i).cutoff_hz = 700);
    check("preset=bass detune=9", &|i| wide(i).detune = 9);
    check("keytrack=0 preset=pluck", &|i| filter(i).keytrack = 0);
    check("preset=lead osc2-level=0", &|i| {
        wide(i).osc2.as_mut().unwrap().level = 0
    });
    check("preset=lead voices=6 glide=0 legato=off", &|i| {
        let wide = wide(i);
        (wide.voices, wide.glide_ms, wide.legato) = (6, 0, false);
    });
    check("preset=acid filter=lowpass drive=0", &|i| {
        filter(i).mode = FilterMode::LowPass;
        filter(i).drive = 0;
    });
    check("preset=strings strings=0,100,0", &|i| {
        i.strings = Some(StringMachine {
            cello: 0,
            viola: 100,
            violin: 0,
            ..i.strings.unwrap()
        })
    });
    check("preset=chip-lead duty=75", &|i| {
        i.waveform = Waveform::Pulse(Duty::ThreeQuarters);
        i.duty_sweep = None;
    });
    check("preset=chip-arp arpeggio=0,3,7", &|i| {
        i.arpeggio.as_mut().unwrap().offsets = vec![0, 3, 7]
    });
    check("preset=chip-arp arpeggio-step=60", &|i| {
        i.arpeggio.as_mut().unwrap().step_ms = 60
    });
    check("preset=brass adsr=1,2,3,4", &|i| {
        i.envelope = Envelope {
            attack_ms: 1,
            decay_ms: 2,
            sustain: 3,
            release_ms: 4,
        }
    });
    // Stages take the place of the attack, decay and sustain; the release stays,
    // unless the line sets one.
    let stages = || EnvelopeStages::new(&[EnvelopeStage { ms: 900, level: 70 }]).unwrap();
    let staged = |name: &str, release_ms: u32| Instrument {
        stages: Some(stages()),
        envelope: Envelope {
            release_ms,
            ..Envelope::default()
        },
        ..preset(name)
    };
    assert_eq!(line("preset=pad env=900:70").unwrap(), staged("pad", 1300));
    assert_eq!(
        line("env=900:70 preset=pad release=50").unwrap(),
        staged("pad", 50)
    );
}

#[test]
fn errors_point_at_the_word_that_caused_them() {
    let at = |keys: &str, column: usize, code: ErrorCode| -> String {
        let e = line(keys).unwrap_err();
        assert_eq!(
            (e.line, e.column, e.code),
            (1, 14 + column, code),
            "{keys}: {e}"
        );
        e.message
    };
    let (syntax, invalid) = (ErrorCode::Syntax, ErrorCode::InvalidArgument);
    // An unknown name lists the known ones.
    let message = at("volume=3 preset=piano", 16, invalid);
    assert!(message.contains("piano") && message.contains("chip-lead, chip-bass"));
    at("preset= volume=3", 7, invalid);
    at("preset=pad volume=3 preset=bass", 20, syntax);
    // The line's own keys report themselves.
    at("preset=pad cutoff=x", 18, syntax);
    at("preset=pad cutoff=0", 18, invalid);
    at("preset=pad volume=16", 18, invalid);
    at("preset=pad cutoff=900 cutoff=800", 29, syntax);
    at("preset=pad wobble=3", 11, syntax);
    at("preset=pad loud", 11, syntax);
    // Errors come in the order of the line.
    at("volume=16 loud preset=pad", 7, invalid);
    // A conflict with a key of the preset names it.
    let message = at("wave=triangle preset=chip-lead", 21, invalid);
    assert!(message.contains("preset chip-lead"), "{message}");
    let message = at("preset=acid filter=lowpass", 7, invalid);
    assert!(message.contains("preset acid"), "{message}");
    at("preset=lead voices=4", 7, invalid);
    at("pluck=on preset=pad", 16, invalid);
    at("drum=kick preset=pad", 17, invalid);
    // So does one that only shows in the instrument as a whole.
    for keys in [
        "preset=chip-bass arpeggio=0,4,7",
        "preset=strings wave=saw",
        "preset=pad wave=noise",
        "preset=pad table=basic",
        "preset=bass macro-volume=15,8",
    ] {
        let message = at(keys, 7, invalid);
        assert!(message.contains("keys of the preset"), "{keys}: {message}");
    }
    // What the line gets wrong without the preset too stays the line's own error.
    for (keys, column) in [
        ("preset=chip-bass macro-volume=99", 30),
        ("preset=pad legato=on", 18),
        ("preset=pad glide=40", 17),
        ("glide=40 preset=pad", 6),
    ] {
        let message = at(keys, column, invalid);
        assert!(!message.contains("preset"), "{keys}: {message}");
    }
    // And a conflict among its own keys is reported as without a preset.
    let own = "arpeggio=0,4 macro-arpeggio=0,4";
    let expected = line(own).unwrap_err();
    let found = line(&format!("{own} preset=chip-arp")).unwrap_err();
    assert_eq!(found.to_string(), expected.to_string());
}

#[test]
fn presets_stay_bounded_and_end_in_silence() {
    for name in INSTRUMENT_PRESETS {
        // From the bottom of the keyboard to the top, at full velocity.
        for octave in 1..=7 {
            let samples = render(name, &format!("o{octave} c4!127"));
            assert!(samples.iter().all(|x| x.is_finite()), "{name} at C{octave}");
            let high = peak(&samples);
            assert!((0.05..=2.5).contains(&high), "{name} at C{octave}: {high}");
            // The last half millisecond of even the shortest release, 20 ms, is faint.
            assert!(
                peak(&samples[samples.len() - 32..]) < high * 0.03,
                "{name} at C{octave} ends in silence"
            );
        }
        // The longest tail is the pad's, 1.3 s after a quarter note of half a second.
        assert!(
            render(name, "o4 c4").len() < RATE as usize * 2 * 2,
            "{name}"
        );
    }
}

#[test]
fn preset_samples_are_pinned() {
    let pinned: [u64; 12] = [
        0x245693d8d9dbd255,
        0xaf923a64fb4c3e35,
        0x5803437828180871,
        0x8f0addf74693f3f8,
        0xb0390e07d48086f5,
        0xf6f813138a2c8d59,
        0x8b7f5d650944271d,
        0xdda8cead05c610b6,
        0xc342e9c969830fe0,
        0x33fe752ed0116f9a,
        0xa3540e62e8059252,
        0x0bb74a0017fbac6b,
    ];
    let got = INSTRUMENT_PRESETS.map(|name| {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for notes in ["o2 c4!60 r8", "o4 c4 e8!127 r8", "o5 {c e g}4!90 r8"] {
            if notes.contains('{') && !chords(name) {
                continue;
            }
            for sample in render(name, notes) {
                for byte in sample.to_bits().to_le_bytes() {
                    hash = (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3);
                }
            }
        }
        hash
    });
    let show = |hashes: &[u64]| {
        hashes
            .iter()
            .map(|h| format!("{h:#018x}"))
            .collect::<Vec<_>>()
            .join(",\n        ")
    };
    assert_eq!(show(&got), show(&pinned));
}
