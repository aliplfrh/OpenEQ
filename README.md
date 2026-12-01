# OpenEQ

OpenEQ is a Windows-first, 10-band parametric microphone equalizer. It sends your processed voice to a virtual audio cable so Discord, Zoom, OBS, and other apps can use it as a microphone. Change the EQ in OpenEQ while keeping the same microphone selected in the calling app.

## Build

With stable Rust and the Windows C++ Build Tools installed:

```powershell
cargo build --release --locked
```

Open `target\release\openeq.exe`.

## Route your microphone

1. Install [VB-CABLE](https://vb-audio.com/Cable/) separately. If OpenEQ is already open, select **Refresh devices**.
2. In OpenEQ, select your physical **Microphone** and choose **CABLE Input** under **Send audio to**.
3. Select **Start audio**. Enable individual EQ bands and adjust their frequency, gain, and Q. Use the output meter and preamp to avoid clipping.
4. In Discord, Zoom, or OBS, select **CABLE Output** as the microphone. Leave OpenEQ running while you use it.

OpenEQ does not change your default Windows devices. Choose the virtual cable instead of your speakers for the processed output.

## Import Sonar presets

Select **Import Sonar…** and choose either a JSON file containing a Sonar `parametricEQ` object or a Sonar SQLite database containing the `configs` table. The database importer reads the microphone presets in read-only mode. The default installed database is typically at `%ProgramData%\SteelSeries\GG\apps\sonar\db\database.db`.

OpenEQ imports the enable flags and filter parameters. Sonar noise reduction, noise gate, and other effects are outside the scope of this import. Imported presets and edits are kept for the current session.

## Initial build

Audio runs through WASAPI in shared mode, with mono EQ, a live response plot, and short crossfades on setting changes. The output device determines the DSP sample rate. The two streams are bridged using a buffer with linear interpolation and basic clock-drift correction.

The virtual microphone appears under the cable provider's name. OpenEQ does not ship its own virtual device yet. Windows is the current target.

```powershell
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```
