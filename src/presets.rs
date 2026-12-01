use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;

use crate::dsp::{Band, FilterKind, Settings};

#[derive(Deserialize)]
struct SonarConfig {
    #[serde(rename = "parametricEQ")]
    eq: SonarEqualizer,
}

#[derive(Deserialize)]
struct SonarEqualizer {
    enabled: bool,
    #[serde(flatten)]
    filters: std::collections::HashMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SonarBand {
    frequency: f64,
    gain: f64,
    q_factor: f64,
    #[serde(rename = "type")]
    kind: String,
}

pub struct Preset {
    pub name: String,
    pub settings: Settings,
    pub source: PresetSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetSource {
    BuiltIn,
    Sonar,
    Imported,
}

impl PresetSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::BuiltIn => "OpenEQ",
            Self::Sonar => "SteelSeries Sonar",
            Self::Imported => "Imported",
        }
    }
}

pub struct PresetImport {
    pub presets: Vec<Preset>,
    pub skipped: usize,
}

pub fn built_in() -> Vec<Preset> {
    use FilterKind::{HighPass, HighShelf, LowPass, LowShelf, Peaking};

    vec![
        voice_preset("Flat", 0.0, &[]),
        voice_preset(
            "Balanced",
            -2.0,
            &[
                band(HighPass, 70.0, 0.0, 0.71),
                band(Peaking, 260.0, -1.5, 1.0),
                band(Peaking, 3_000.0, 1.5, 0.9),
            ],
        ),
        voice_preset(
            "Broadcast",
            -4.0,
            &[
                band(HighPass, 75.0, 0.0, 0.71),
                band(LowShelf, 155.0, 2.5, 0.7),
                band(Peaking, 340.0, -2.5, 1.15),
                band(Peaking, 2_750.0, 2.5, 1.1),
                band(HighShelf, 5_800.0, -2.0, 0.7),
            ],
        ),
        voice_preset(
            "Clarity",
            -4.0,
            &[
                band(HighPass, 95.0, 0.0, 0.71),
                band(Peaking, 300.0, -2.5, 1.0),
                band(Peaking, 3_450.0, 3.0, 1.0),
                band(HighShelf, 5_600.0, 1.0, 0.75),
            ],
        ),
        voice_preset(
            "Deep Voice",
            -4.0,
            &[
                band(HighPass, 58.0, 0.0, 0.71),
                band(LowShelf, 185.0, 3.0, 0.75),
                band(Peaking, 390.0, -2.0, 1.1),
                band(HighShelf, 4_400.0, -1.5, 0.7),
            ],
        ),
        voice_preset(
            "Less Nasal",
            -2.0,
            &[
                band(HighPass, 75.0, 0.0, 0.71),
                band(Peaking, 950.0, -3.5, 1.8),
                band(Peaking, 1_550.0, -1.5, 1.25),
                band(Peaking, 3_250.0, 1.25, 0.9),
            ],
        ),
        voice_preset(
            "Walkie Talkie",
            -3.0,
            &[
                band(HighPass, 330.0, 0.0, 0.71),
                band(LowPass, 2_850.0, 0.0, 0.71),
                band(Peaking, 1_375.0, 2.5, 1.0),
            ],
        ),
    ]
}

fn band(kind: FilterKind, frequency_hz: f64, gain_db: f64, q: f64) -> Band {
    Band {
        enabled: true,
        kind,
        frequency_hz,
        gain_db,
        q,
    }
}

fn voice_preset(name: &str, preamp_db: f64, bands: &[Band]) -> Preset {
    let mut settings = Settings {
        preamp_db,
        ..Settings::default()
    };
    settings.bands[..bands.len()].copy_from_slice(bands);
    Preset {
        name: name.into(),
        settings,
        source: PresetSource::BuiltIn,
    }
}

pub fn from_sonar_json(json: &str) -> Result<Settings, String> {
    let config: SonarConfig = serde_json::from_str(json).map_err(|error| error.to_string())?;
    let mut settings = Settings {
        enabled: config.eq.enabled,
        ..Settings::default()
    };
    for (index, band) in settings.bands.iter_mut().enumerate() {
        let key = format!("filter{}", index + 1);
        let Some(filter) = config.eq.filters.get(&key) else {
            continue;
        };
        match filter.get("enabled").and_then(serde_json::Value::as_bool) {
            Some(false) => continue,
            Some(true) => {}
            None => return Err(format!("{key}: Missing or invalid enabled flag.")),
        }
        if filter.get("type").and_then(serde_json::Value::as_str) == Some("byPass") {
            continue;
        }
        let filter: SonarBand =
            serde_json::from_value(filter.clone()).map_err(|error| format!("{key}: {error}"))?;
        let kind = match filter.kind.as_str() {
            "peakingEQ" => FilterKind::Peaking,
            "lowPass" => FilterKind::LowPass,
            "highPass" => FilterKind::HighPass,
            "lowShelving" => FilterKind::LowShelf,
            "highShelving" => FilterKind::HighShelf,
            "notchFilter" => FilterKind::Notch,
            other => return Err(format!("{key}: Unsupported Sonar filter type '{other}'.")),
        };
        *band = Band {
            enabled: true,
            kind,
            frequency_hz: filter.frequency,
            gain_db: filter.gain,
            q: filter.q_factor,
        };
    }
    Ok(settings)
}

pub fn from_sonar_database(path: &Path) -> rusqlite::Result<PresetImport> {
    read_sonar_database(
        path,
        "SELECT name, data FROM configs WHERE vad = 2 ORDER BY name COLLATE NOCASE",
        PresetSource::Imported,
    )
}

pub fn from_sonar_factory_database(path: &Path) -> rusqlite::Result<PresetImport> {
    read_sonar_database(
        path,
        "SELECT name, COALESCE(NULLIF(trim(default_data), ''), data) FROM configs
         WHERE vad = 2 AND is_preset = 1 ORDER BY name COLLATE NOCASE",
        PresetSource::Sonar,
    )
}

pub fn installed_sonar_presets() -> Vec<Preset> {
    let Some(program_data) = std::env::var_os("ProgramData") else {
        return Vec::new();
    };
    let path = PathBuf::from(program_data).join("SteelSeries/GG/apps/sonar/db/database.db");
    from_sonar_factory_database(&path)
        .map(|catalog| catalog.presets)
        .unwrap_or_default()
}

fn read_sonar_database(
    path: &Path,
    sql: &str,
    source: PresetSource,
) -> rusqlite::Result<PresetImport> {
    let database = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    database.busy_timeout(Duration::from_millis(250))?;
    let mut statement = database.prepare(sql)?;
    let mut records = statement.query([])?;
    let mut result = PresetImport {
        presets: Vec::new(),
        skipped: 0,
    };
    while let Some(record) = records.next()? {
        let record = record.get::<_, String>(0).and_then(|name| {
            let data = record.get::<_, String>(1)?;
            Ok((name, data))
        });
        match record
            .map_err(|error| error.to_string())
            .and_then(|(name, data)| {
                from_sonar_json(&data).map(|settings| Preset {
                    name,
                    settings,
                    source,
                })
            }) {
            Ok(preset) => result.presets.push(preset),
            Err(_) => result.skipped += 1,
        }
    }
    Ok(result)
}
