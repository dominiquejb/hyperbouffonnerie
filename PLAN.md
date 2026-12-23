# Design notes

Why Hyperbouffonnerie works the way it does, and what is left to do. For setup and usage, see the [README](README.md).

## Goals

- Play sounds into voice chat from a global key, including while a game is in front
- Stay as small and light as possible
- Do nothing that could put a game account at risk. This outranks features

Windows only. Voice changing, noise suppression and playing several sounds at once are not planned.

## Getting sound into the microphone

Windows has no ordinary way to add audio to an existing microphone, so games listen to a virtual one.

| Option | Verdict |
|---|---|
| **VB-CABLE** | Chosen. Free, widely used, and signed through Microsoft, so Secure Boot stays on |
| Our own virtual audio driver | Parked. Windows refuses unsigned kernel drivers, even for personal use [1]. The free workaround, test-signing mode, stops BattlEye games from starting [2]. Proper signing needs an EV certificate [3], plus hardware lab tests from the second half of 2027 [4] |
| Audio effect on the real microphone | Rejected. Runs inside the Windows audio service, with no documented way to add a second source |
| Injecting into the game | Rejected. Exactly what anti-cheat looks for |

**Windows carries the voice.** Its "Listen to this device" setting sends the microphone to the cable, and the app only adds sounds. So the microphone keeps working when the app is closed, and the app needs no microphone capture or clock drift correction. The cost is a voice delay we cannot tune.

**Games stay on `CABLE Output`.** Switching the default microphone only during a sound would avoid that delay, but some games read the setting only at launch.

**Never** turn on Listen for `CABLE Output` with playback through `CABLE Input`. That is a feedback loop.

## Trigger flow

```mermaid
flowchart LR
    idle([Idle]) -->|F8| waiting[Waiting]
    waiting -->|sound key| delay["Delay<br/>(hold push-to-talk)"]
    delay -->|500 ms| playing[Playing]
    playing -->|sound ends| idle
    waiting -->|"3000 ms, no key"| idle
```

- Pressing the trigger again cancels while waiting. During the delay or a sound, it stops the sound and waits for a new key.
- Other keys pressed while waiting are ignored, so you can keep moving.

**Keys are reserved with `RegisterHotKey`** [5]: the trigger always, and the sound keys only while waiting. The app never sees any other key, and does no work while idle. Raw Input and keyboard hooks were rejected because they see every key press.

- Each key is also reserved with Ctrl, Alt and Shift, so it works while those are held in a game.
- The default is `F8` because a combination would also send Ctrl or Alt to the game. `F12` is reserved by Windows.
- Mouse buttons cannot be reserved this way.
- The app never simulates key presses, so you hold push-to-talk yourself.

## Code

| File | Job |
|---|---|
| `main.rs` | Starts the app. A second launch shows the existing window |
| `ui.rs` | Window, tray icon and trigger flow, on one thread that sleeps when idle |
| `keys.rs` | Key names, and reserving keys with Windows |
| `player.rs` | Decodes a sound and plays it to both devices, on a thread that exists only while it plays |
| `config.rs` | Settings file |

- **Audio:** WASAPI in shared mode, because the Listen feed also plays into the cable. Devices are looked up for every sound.
- **Decoding:** Windows' own Media Foundation. Sounds are read from disk as they play, so memory does not grow with their number or length. The delay hides the loading time.
- **Interface:** native Win32 controls, so there is no UI toolkit to ship.

## Measured

| | |
|---|---|
| Program size | 300 KB |
| Private memory, in the tray | 3 to 4 MB |
| CPU while idle | Too low to measure |
| Playback start | Within about 1 ms of the delay ending |

## To do

**Test**
- In games: fullscreen, games running as administrator, and whether the game also reacts to the sound key
- Voice delay, and how sounds come across to others
- Dropping files on the window, screen scaling above 100%, unplugging devices, sleep and wake

**Maybe later**
- Loudness matching, trimming and fades
- Profiles or pages of sounds
- Muting the microphone while a sound plays

## Sources

1. [Microsoft: kernel-mode signing requirements](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/kernel-mode-code-signing-requirements--windows-vista-and-later-)
2. [BattlEye FAQ](https://www.battleye.com/support/faq/)
3. [Microsoft: attestation signing](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/code-signing-attestation)
4. [Microsoft: driver certification changes for 2027](https://techcommunity.microsoft.com/blog/hardware-dev-center/driver-certification-requirements-are-changing-attestation-signing-for-testing-w/4583417)
5. [Microsoft: RegisterHotKey](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerhotkey)
