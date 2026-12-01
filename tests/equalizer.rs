use openeq::dsp::{Band, Crossfade, FilterKind, Settings};
use openeq::presets::{
    PresetSource, built_in, from_sonar_database, from_sonar_factory_database, from_sonar_json,
};
use openeq::routing::{RouteSample, SampleBridge};
use ringbuf::{HeapRb, traits::*};

#[test]
fn peaking_filter_hits_its_center_gain_at_each_sample_rate() {
    let mut settings = Settings::default();
    settings.bands[0].enabled = true;
    settings.bands[0].gain_db = 6.0;

    for rate in [44_100, 48_000, 96_000] {
        let frequency = settings.bands[0].frequency_hz;
        let gain = settings.design(rate).unwrap().response_db(frequency);
        assert!((gain - 6.0).abs() < 1e-8, "{gain} dB at {rate} Hz");
    }
}

#[test]
fn shelves_reach_the_expected_endpoints_and_midpoint() {
    for (kind, low_gain, high_gain) in [
        (FilterKind::LowShelf, 8.0, 0.0),
        (FilterKind::HighShelf, 0.0, 8.0),
    ] {
        let mut settings = Settings::default();
        settings.bands[0] = Band {
            enabled: true,
            kind,
            frequency_hz: 800.0,
            gain_db: 8.0,
            q: 1.2,
        };
        let design = settings.design(48_000).unwrap();
        assert!((design.response_db(0.0) - low_gain).abs() < 1e-8);
        assert!((design.response_db(24_000.0) - high_gain).abs() < 1e-8);
        assert!((design.response_db(800.0) - 4.0).abs() < 1e-8);
    }
}

#[test]
fn bypass_is_unity_even_with_preamp_and_enabled_filters() {
    let mut settings = Settings {
        enabled: false,
        preamp_db: 9.0,
        ..Settings::default()
    };
    settings.bands[0].enabled = true;
    settings.bands[0].gain_db = 12.0;
    let design = settings.design(48_000).unwrap();

    let mut dsp = Crossfade::new(design, 4);
    assert_eq!(dsp.process(0.25), 0.25);
    assert_eq!(design.response_db(1_000.0), 0.0);
}

#[test]
fn disabled_band_sentinel_is_ignored_but_active_nyquist_is_rejected() {
    let mut settings = Settings::default();
    settings.bands[0].frequency_hz = 20_001.0;
    assert!(settings.design(32_000).is_ok());
    settings.bands[0].enabled = true;
    assert!(settings.design(32_000).is_err());
}

#[test]
fn crossfade_finishes_each_transition_and_keeps_the_latest_pending_design() {
    let design = |preamp_db| {
        Settings {
            preamp_db,
            ..Settings::default()
        }
        .design(48_000)
        .unwrap()
    };
    let mut dsp = Crossfade::new(design(0.0), 4);
    dsp.set_target(design(20.0));
    assert!((dsp.process(1.0) - 3.25).abs() < 1e-6);
    dsp.set_target(design(12.0));
    dsp.set_target(design(0.0));
    for expected in [5.5, 7.75, 10.0, 7.75, 5.5, 3.25, 1.0, 1.0] {
        assert!((dsp.process(1.0) - expected).abs() < 1e-6);
    }
}

#[test]
fn sonar_json_preserves_active_filter_parameters_and_ignores_other_effects() {
    let settings = from_sonar_json(
        r#"{
            "noiseGateState": {"enabled": true},
            "parametricEQ": {
                "enabled": true,
                "filter1": {"enabled": true, "type": "highPass", "frequency": 80, "gain": 0, "qFactor": 0.7071},
                "filter3": {"enabled": true, "type": "peakingEQ", "frequency": 1250, "gain": -3, "qFactor": 1.2},
                "filter7": {"enabled": false},
                "filter10": {"enabled": false, "type": "unused", "frequency": 20001, "gain": 0, "qFactor": 0.7}
            }
        }"#,
    )
    .unwrap();

    assert_eq!(settings.bands[0].kind, FilterKind::HighPass);
    assert_eq!(settings.bands[0].frequency_hz, 80.0);
    assert!(!settings.bands[1].enabled);
    assert_eq!(settings.bands[2].gain_db, -3.0);
    assert_eq!(settings.bands[2].q, 1.2);
    assert!(!settings.bands[6].enabled);
    assert!(!settings.bands[9].enabled);
}

#[test]
fn sonar_json_rejects_an_unknown_active_filter() {
    let result = from_sonar_json(
        r#"{"parametricEQ":{"enabled":true,"filter1":{"enabled":true,"type":"unknown","frequency":80,"gain":0,"qFactor":1}}}"#,
    );
    assert!(result.unwrap_err().contains("filter1"));
}

#[test]
fn sonar_database_lists_mic_presets_and_skips_incompatible_records() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("sonar.sqlite");
    let database = rusqlite::Connection::open(&path).unwrap();
    database
        .execute_batch("CREATE TABLE configs (name TEXT, vad INTEGER, data TEXT);")
        .unwrap();
    let valid = r#"{"parametricEQ":{"enabled":true}}"#;
    for (name, vad, data) in [
        ("Game", 1, valid),
        ("Natural", 2, valid),
        ("Broken", 2, "{}"),
        ("Chat", 3, valid),
    ] {
        database
            .execute("INSERT INTO configs VALUES (?1, ?2, ?3)", (name, vad, data))
            .unwrap();
    }
    let imported = from_sonar_database(&path).unwrap();
    assert_eq!(imported.skipped, 1);
    assert_eq!(imported.presets.len(), 1);
    assert_eq!(imported.presets[0].name, "Natural");
}

#[test]
fn built_in_microphone_presets_include_a_flat_starting_point() {
    let presets = built_in();
    assert_eq!(presets[0].name, "Flat");
    assert_eq!(presets[0].settings, Settings::default());

    for preset in &presets {
        assert_eq!(preset.source, PresetSource::BuiltIn);
        for rate in [16_000, 44_100, 48_000, 96_000] {
            let design = preset.settings.design(rate).unwrap();
            for frequency in [60.0, 300.0, 1_000.0, 3_000.0, 7_000.0] {
                assert!(design.response_db(frequency).is_finite());
            }
        }
    }
}

#[test]
fn walkie_talkie_preset_emphasizes_mids_over_bass_and_treble() {
    let preset = built_in()
        .into_iter()
        .find(|preset| preset.name == "Walkie Talkie")
        .unwrap();
    let design = preset.settings.design(48_000).unwrap();
    let midrange = design.response_db(1_000.0);
    assert!(midrange > design.response_db(80.0) + 10.0);
    assert!(midrange > design.response_db(12_000.0) + 10.0);
}

#[test]
fn sonar_factory_catalog_uses_defaults_and_excludes_custom_and_other_channels() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("sonar.sqlite");
    let database = rusqlite::Connection::open(&path).unwrap();
    database
        .execute_batch(
            "CREATE TABLE configs (name TEXT, vad INTEGER, is_preset INTEGER, data TEXT, default_data TEXT);",
        )
        .unwrap();
    let user_data = r#"{"parametricEQ":{"enabled":false}}"#;
    let factory_data = r#"{"parametricEQ":{"enabled":true,"filter1":{"enabled":true,"type":"peakingEQ","frequency":250,"gain":-3,"qFactor":1}}}"#;
    for (name, vad, is_preset, data, default_data) in [
        ("Broadcast", 2, 1, user_data, Some(factory_data)),
        ("Broken", 2, 1, user_data, Some("{}")),
        ("Clarity", 2, 1, factory_data, None),
        ("Custom", 2, 0, user_data, None),
        ("Game", 1, 1, factory_data, Some(factory_data)),
    ] {
        database
            .execute(
                "INSERT INTO configs VALUES (?1, ?2, ?3, ?4, ?5)",
                (name, vad, is_preset, data, default_data),
            )
            .unwrap();
    }

    let catalog = from_sonar_factory_database(&path).unwrap();
    assert_eq!(catalog.skipped, 1);
    assert_eq!(catalog.presets.len(), 2);
    assert_eq!(catalog.presets[0].name, "Broadcast");
    assert_eq!(catalog.presets[1].name, "Clarity");
    for preset in catalog.presets {
        assert_eq!(preset.source, PresetSource::Sonar);
        assert!(preset.settings.enabled);
        assert_eq!(preset.settings.bands[0].gain_db, -3.0);
    }
}

#[test]
fn route_primes_and_recovers_after_capture_runs_dry() {
    let (mut writer, mut reader) = HeapRb::<f32>::new(32).split();
    let mut bridge = SampleBridge::new(48_000, 48_000, 4);
    assert!(matches!(bridge.next(&mut reader), RouteSample::Waiting));
    for _ in 0..4 {
        writer.try_push(0.5).unwrap();
    }
    assert!(matches!(bridge.next(&mut reader), RouteSample::Frame(0.5)));
    let observed = (0..8).any(|_| matches!(bridge.next(&mut reader), RouteSample::Underrun));
    assert!(observed);
    assert!(matches!(bridge.next(&mut reader), RouteSample::Waiting));
    for _ in 0..4 {
        writer.try_push(-0.25).unwrap();
    }
    assert!(matches!(
        bridge.next(&mut reader),
        RouteSample::Frame(-0.25)
    ));
}

#[test]
fn route_interpolates_when_the_output_rate_is_twice_the_input_rate() {
    let (mut writer, mut reader) = HeapRb::<f32>::new(32).split();
    let mut bridge = SampleBridge::new(24_000, 48_000, 4);
    for value in [0.0, 0.25, 0.5, 0.75] {
        writer.try_push(value).unwrap();
    }
    for expected in [0.0, 0.125, 0.25, 0.375, 0.5, 0.625] {
        assert!(matches!(
            bridge.next(&mut reader),
            RouteSample::Frame(value) if (value - expected).abs() < f32::EPSILON
        ));
    }
}
