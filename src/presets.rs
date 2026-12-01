use std::path::Path;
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
}

pub struct PresetImport {
    pub presets: Vec<Preset>,
    pub skipped: usize,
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
    let database = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    database.busy_timeout(Duration::from_millis(250))?;
    let mut statement = database
        .prepare("SELECT name, data FROM configs WHERE vad = 2 ORDER BY name COLLATE NOCASE")?;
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
                from_sonar_json(&data).map(|settings| Preset { name, settings })
            }) {
            Ok(preset) => result.presets.push(preset),
            Err(_) => result.skipped += 1,
        }
    }
    Ok(result)
}
