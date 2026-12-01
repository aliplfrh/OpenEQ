# OpenEQ

OpenEQ is a Windows-first, 10-band parametric microphone equalizer. It sends your processed voice to a virtual audio cable so Discord, Zoom, OBS, and other apps can use it as a microphone. Change the EQ in OpenEQ while keeping the same microphone selected in the calling app.

## Build

With stable Rust and the Windows C++ Build Tools installed:

```powershell
cargo build --release --locked
```

Open `target\release\openeq.exe`.

## Windows installer

To build the installer, run the release build above, then compile `installer\OpenEQ.iss` with [Inno Setup 6.7.4 or later](https://jrsoftware.org/inno-setup/downloads):

```powershell
ISCC.exe installer\OpenEQ.iss
```

The installer is written to `target\installer\OpenEQ-Setup-x64.exe`. It supports Windows 10/11 x64. During interactive installation, the selected-by-default virtual microphone option downloads the original **VB-CABLE Basic** package directly from VB-Audio, verifies its SHA-256, and runs the vendor's setup. Windows can still ask for driver approval and a restart. An existing VB-CABLE installation is reused; uninstalling OpenEQ leaves the shared driver installed.

VB-CABLE is [donationware by VB-Audio](https://vb-audio.com/Cable/). All contributions are welcome; you can [donate or buy a license](https://shop.vb-audio.com/en/win-apps/11-vb-cable.html). See the vendor's [distribution and professional-use terms](https://vb-audio.com/Services/licensing.htm).

## Route your microphone

1. Install VB-CABLE through OpenEQ Setup, or install it [from VB-Audio](https://vb-audio.com/Cable/) if you use the standalone build. If OpenEQ is already open, select **Refresh devices**.
2. In OpenEQ, pick your physical **Source microphone**. OpenEQ routes the processed voice to its own virtual microphone automatically.
3. Choose a voice preset, then select **Start OpenEQ**. The **Advanced EQ** panel stays available for manual band editing, the response curve, and volume trim.
4. In Discord, Zoom, or OBS, select **OpenEQ** (Windows may display **Microphone (OpenEQ)**). Closing the OpenEQ window keeps it running in the notification area; use the tray icon to reopen it, start or stop audio, or quit.

OpenEQ does not change your default Windows devices. If Windows switches defaults after the driver is installed, restore your usual devices in Windows Sound settings. Choose the virtual cable instead of your speakers for the processed output.

Setup and OpenEQ apply the display name when the stock VB-CABLE Basic recording endpoint is active. This leaves the signed VB-Audio driver intact, and the playback endpoint OpenEQ renders into is renamed too so it can be found reliably. A custom recording name is preserved. Reopen your calling app if its device list still shows the old name; the tray menu's **Fix microphone name** re-applies the labels. If Windows does not allow the rename, use **CABLE Output**.

## Microphone presets

The **Your voice** section includes OpenEQ's built-in **Flat**, **Balanced**, **Broadcast**, **Clarity**, **Deep Voice**, **Less Nasal**, and **Walkie Talkie** voice EQ profiles. They work without SteelSeries GG installed. Editing any band in **Advanced EQ** switches the selection to **Custom**.

If SteelSeries Sonar is installed, OpenEQ reads its factory microphone EQ presets from the local database and lists them in the **SteelSeries Sonar presets** menu. These are the original Sonar EQ parameters from that installation. Sonar's other effects are not applied.

Use **Import Sonar…** to open a JSON file containing a Sonar `parametricEQ` object or a different Sonar SQLite database containing the `configs` table. Both database paths are read-only. The standard installed database is `%ProgramData%\SteelSeries\GG\apps\sonar\db\database.db`.

OpenEQ imports the enable flags and filter parameters. Sonar noise reduction, noise gate, and other effects are outside the scope of this import. Imported presets are kept for the current session.

## Initial build

Audio runs through WASAPI in shared mode, with mono EQ, a live response plot, and short crossfades on setting changes. The output device determines the DSP sample rate. The two streams are bridged using a buffer with linear interpolation and basic clock-drift correction.

The recording endpoint is provided by VB-Audio. Windows is the current target.

```powershell
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```
