# Hyperbouffonnerie

*"Jestermaxxing", as the [OQLF](https://www.oqlf.gouv.qc.ca) might have translated it.*

<img src="assets/screenshot.png" width="560" alt="The Hyperbouffonnerie window">

A tiny soundboard for Windows 11. Press a trigger key, then a sound's key, and the sound plays in your headphones **and** through your microphone in games and voice chat.

- **Small:** one `.exe` of about 400 KB, using a few MB of memory and practically no CPU while idle
- **Native:** Rust and Windows' own controls, with Microsoft's [`windows`](https://crates.io/crates/windows) crate as the only dependency
- **Push-to-talk friendly:** a configurable delay gives you time to hold your talk key

## Download

Get `hyperbouffonnerie.exe` from the [latest release](https://github.com/dominiquejb/hyperbouffonnerie/releases/latest). There is no installer: put it in any folder, follow the [setup](#setup) once, and run it.

Made for 64-bit (x64) Windows 11. Windows 10 and ARM PCs are untested.

The app is not code-signed, so Windows may say it protected your PC. If you trust the download, choose **More info** > **Run anyway**.

## How it works

```mermaid
flowchart LR
    mic([Your mic]) -->|"Windows Listen"| input[CABLE Input]
    app[Hyperbouffonnerie] -->|sound| input
    app -->|sound| headphones([Your headphones])
    input --> output[CABLE Output]
    output --> game([Game / Discord])
```

1. Press the trigger (`F8` by default). You hear a soft tick.
2. Within 3 seconds, press a sound's key, such as `H`.
3. After 0.5 seconds, the sound plays. Use that time to hold push-to-talk.

Press the trigger again to stop a sound or cancel.

## Setup

Windows has no built-in way to add sound to a microphone, so this uses [VB-CABLE](https://vb-audio.com/Cable/), a free (donationware) virtual audio cable.

1. Install VB-CABLE as administrator and restart your PC.
2. In **Settings > System > Sound**, check that your headphones are still the default output. The installer may switch it to `CABLE Input`.
3. Send your voice to the cable: press `Win+R`, run `mmsys.cpl`, then **Recording** > your microphone > **Properties** > **Listen**. Tick **Listen to this device** and choose **CABLE Input**.
4. In your game or voice app, choose **CABLE Output** as the microphone.
5. Start Hyperbouffonnerie, add sounds, and give each one a key.

If a voice app cuts your sounds off, try turning off its noise suppression.

## Using the app

- **Add sounds** with the button or by dropping files onto the window. Mp3 and wav are tested; flac, m4a, wma and aac are also accepted.
- **Set a key** by clicking the Key or Trigger box and pressing a key.
- **Rename** a sound by selecting it and pressing `F2`.
- **Preview** plays only in your headphones.
- **Closing the window** keeps the app running in the tray. Right-click the tray icon to exit.

Settings are saved in `%APPDATA%\Hyperbouffonnerie\config.ini`, and the window links to the file. Exit the app before editing it by hand.

## Building

You need [Rust](https://rustup.rs) (the default MSVC toolchain) and Visual Studio's **Desktop development with C++** workload.

```powershell
cargo build --release
```

The program is then at `target\release\hyperbouffonnerie.exe`. Exit any running copy before rebuilding.

```powershell
cargo test
```

One extra test plays silently on real audio devices and needs VB-CABLE: `cargo test -- --ignored`.

## Good to know

- **Anti-cheat:** the app does not inject into games, read their memory, hook the keyboard or simulate key presses. That is a low-risk design, not a guarantee. Check the rules of the games you play.
- Binds are keyboard only, and `F12` cannot be used because Windows reserves it.

## Project layout

| Path | Contents |
|---|---|
| `src/` | The app |
| `PLAN.md` | Design decisions and to-do list |

## License

[MIT](LICENSE). VB-CABLE is a separate product with its own license.
