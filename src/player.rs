//! Decodes a sound with Media Foundation and plays it to several devices at once.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::config::DeviceRef;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects};
use windows::core::{HSTRING, PCWSTR};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const BUFFER_MS: i64 = 40;
const FADE_MS: usize = 5;

pub struct Device {
    pub device: IMMDevice,
    pub id: String,
    pub name: String,
}

fn describe(device: IMMDevice) -> Result<Device> {
    unsafe {
        let raw = device.GetId()?;
        let id = raw.to_string();
        CoTaskMemFree(Some(raw.0 as *const _));
        let name = device
            .OpenPropertyStore(STGM_READ)?
            .GetValue(&PKEY_Device_FriendlyName)?
            .to_string();
        Ok(Device { device, id: id?, name })
    }
}

/// Active output devices. COM must already be initialised on this thread.
pub fn list_devices() -> Result<Vec<Device>> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let list = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        (0..list.GetCount()?).map(|i| describe(list.Item(i)?)).collect()
    }
}

#[derive(Clone)]
pub enum Target {
    /// The chosen device, or the Windows default if none was chosen.
    Headphones(DeviceRef),
    /// The chosen device, or VB-CABLE if none was chosen.
    Cable(DeviceRef),
}

const CABLE: &str = "CABLE Input";

impl Target {
    /// Looks the device up afresh each time, so unplugging and replugging just works.
    pub fn find(&self) -> Result<Device> {
        let (Target::Headphones(wanted) | Target::Cable(wanted)) = self;
        if wanted.id.is_empty() {
            if let Target::Headphones(_) = self {
                return unsafe {
                    let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                    describe(devices.GetDefaultAudioEndpoint(eRender, eConsole)?)
                };
            }
            return list_devices()?
                .into_iter()
                .find(|d| d.name.starts_with(CABLE))
                .ok_or_else(|| "VB-CABLE was not found. Install it from vb-audio.com/Cable".into());
        }
        let mut all = list_devices()?;
        // The id can change, for example after a driver update; the name rarely does.
        let i = all
            .iter()
            .position(|d| d.id == wanted.id)
            .or_else(|| all.iter().position(|d| d.name == wanted.name))
            .ok_or_else(|| format!("{} is not connected", wanted.name))?;
        Ok(all.swap_remove(i))
    }
}

pub enum Sound {
    File(String),
    /// Short, quiet confirmation tone.
    Tick,
}

/// Interleaved float samples, produced a piece at a time.
struct Source {
    reader: Option<IMFSourceReader>,
    channels: usize,
    rate: u32,
    first: Vec<f32>,
}

impl Source {
    fn open(sound: &Sound) -> Result<Self> {
        match sound {
            Sound::Tick => {
                let rate = 48_000u32;
                let n = rate as usize * 60 / 1000;
                let first = (0..n)
                    .map(|i| {
                        let t = i as f32 / rate as f32;
                        let attack = (t * 500.0).min(1.0);
                        (t * 1200.0 * std::f32::consts::TAU).sin() * (-t * 70.0).exp() * attack * 0.4
                    })
                    .collect();
                Ok(Self { reader: None, channels: 1, rate, first })
            }
            Sound::File(path) => unsafe {
                let stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
                if !std::path::Path::new(path).is_file() {
                    return Err(format!("the file is missing: {path}").into());
                }
                let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_str()), None)?;
                let want = MFCreateMediaType()?;
                want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                want.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
                reader.SetCurrentMediaType(stream, None, &want)?;
                let got = reader.GetCurrentMediaType(stream)?;
                Ok(Self {
                    channels: got.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as usize,
                    rate: got.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?,
                    reader: Some(reader),
                    first: Vec::new(),
                })
            },
        }
    }

    /// Appends more samples to `out`. Returns false once the sound has ended.
    fn read(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        let Some(reader) = &self.reader else {
            out.append(&mut self.first);
            return Ok(false);
        };
        unsafe {
            let (mut flags, mut sample) = (0u32, None);
            reader.ReadSample(
                MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32,
                0,
                None,
                Some(&mut flags),
                None,
                Some(&mut sample),
            )?;
            if let Some(sample) = sample {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
                buffer.Lock(&mut data, None, Some(&mut len))?;
                let bytes = std::slice::from_raw_parts(data, len as usize);
                out.extend(bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
                buffer.Unlock()?;
            }
            Ok(flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 == 0)
        }
    }
}

struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    event: HANDLE,
    size: u32,
    gain: f32,
    /// Next frame to send, counted from the start of the sound.
    pos: usize,
}

impl Output {
    fn open(device: &IMMDevice, gain: f32, channels: usize, rate: u32) -> Result<Self> {
        let align = channels as u16 * 4;
        let format = WAVEFORMATEX {
            wFormatTag: 3, // IEEE float
            nChannels: channels as u16,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * align as u32,
            nBlockAlign: align,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            // Windows converts the file's format to whatever the device uses.
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER_MS * 10_000,
                0,
                &format,
                None,
            )?;
            let size = client.GetBufferSize()?;
            let render = client.GetService()?;
            let event = CreateEventW(None, false, false, PCWSTR::null())?;
            let output = Self { client, render, event, size, gain, pos: 0 };
            output.client.SetEventHandle(event)?;
            Ok(output)
        }
    }

    /// Copies as much of `queue` as the device has room for.
    fn fill(&mut self, queue: &[f32], queue_start: usize, channels: usize) -> Result<()> {
        unsafe {
            let room = (self.size - self.client.GetCurrentPadding()?) as usize;
            let from = self.pos - queue_start;
            let frames = room.min(queue.len() / channels - from);
            if frames > 0 {
                let target = self.render.GetBuffer(frames as u32)? as *mut f32;
                let samples = &queue[from * channels..(from + frames) * channels];
                for (i, s) in samples.iter().enumerate() {
                    target.add(i).write(s * self.gain);
                }
                self.render.ReleaseBuffer(frames as u32, 0)?;
                self.pos += frames;
            }
        }
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = CloseHandle(self.event);
        }
    }
}

/// Plays `sound` on every target, starting at `start_at`, until it ends or `cancel` is set.
/// Blocks, so call it from its own thread.
pub fn play(sound: &Sound, targets: &[(Target, f32)], start_at: Instant, cancel: &AtomicBool) -> Result<()> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
    let result = play_inner(sound, targets, start_at, cancel);
    unsafe {
        let _ = MFShutdown();
        CoUninitialize();
    }
    result
}

fn play_inner(sound: &Sound, targets: &[(Target, f32)], start_at: Instant, cancel: &AtomicBool) -> Result<()> {
    let mut source = Source::open(sound)?;
    let ch = source.channels;
    let mut outputs = Vec::new();
    let mut ids = Vec::new();
    for (target, gain) in targets {
        let d = target.find()?;
        if ids.contains(&d.id) {
            return Err(format!("you and they are both set to {}", d.name).into());
        }
        ids.push(d.id);
        outputs.push(Output::open(&d.device, *gain, ch, source.rate)?);
    }
    let events: Vec<HANDLE> = outputs.iter().map(|o| o.event).collect();
    let ahead = outputs.iter().map(|o| o.size as usize).max().unwrap_or(0);

    // Both outputs read from one queue, each at its own position.
    let mut queue: Vec<f32> = Vec::new();
    let mut queue_start = 0usize;
    let mut more = true;
    let mut started = false;
    let mut fading = false;

    loop {
        if cancel.load(Ordering::Relaxed) {
            if !started {
                return Ok(());
            }
            if !fading {
                fade_out(&mut queue, queue_start, &outputs, ch, source.rate);
                more = false;
                fading = true;
            }
        }
        let furthest = outputs.iter().map(|o| o.pos).max().unwrap_or(0);
        while more && queue_start + queue.len() / ch < furthest + ahead {
            more = source.read(&mut queue)?;
        }
        for o in &mut outputs {
            o.fill(&queue, queue_start, ch)?;
        }

        let end = queue_start + queue.len() / ch;
        let slowest = outputs.iter().map(|o| o.pos).min().unwrap_or(end);
        queue.drain(..(slowest - queue_start) * ch);
        queue_start = slowest;

        if !started {
            // Everything is loaded; wait out the rest of the delay.
            while let Some(left) = start_at.checked_duration_since(Instant::now()) {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                std::thread::sleep(left.min(Duration::from_millis(10)));
            }
            for o in &outputs {
                unsafe { o.client.Start()? };
            }
            started = true;
        }

        if !more && slowest == end {
            let mut drained = true;
            for o in &outputs {
                drained &= unsafe { o.client.GetCurrentPadding()? } == 0;
            }
            if drained {
                return Ok(());
            }
        }
        unsafe { WaitForMultipleObjects(&events, false, 100) };
    }
}

/// Cuts the queue short with a brief fade so stopping does not click.
fn fade_out(queue: &mut Vec<f32>, queue_start: usize, outputs: &[Output], ch: usize, rate: u32) {
    let furthest = outputs.iter().map(|o| o.pos).max().unwrap_or(queue_start) - queue_start;
    let fade = FADE_MS * rate as usize / 1000;
    queue.truncate((furthest + fade) * ch);
    let frames = queue.len() / ch - furthest;
    for f in 0..frames {
        let gain = 1.0 - (f + 1) as f32 / frames as f32;
        for s in &mut queue[(furthest + f) * ch..(furthest + f + 1) * ch] {
            *s *= gain;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays silently on the real devices, so it needs an output device and VB-CABLE.
    #[test]
    #[ignore = "needs audio devices"]
    fn plays_exactly_once() {
        let file = std::env::var("TEST_SOUND").unwrap_or_else(|_| r"C:\Windows\Media\tada.wav".into());
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap();
        }
        let sound = Sound::File(file);
        let mut source = Source::open(&sound).unwrap();
        let mut samples = Vec::new();
        while source.read(&mut samples).unwrap() {}
        let length = Duration::from_secs_f64((samples.len() / source.channels) as f64 / source.rate as f64);

        let targets = [(Target::Headphones(DeviceRef::default()), 0.0), (Target::Cable(DeviceRef::default()), 0.0)];
        let begin = Instant::now();
        play(&sound, &targets, begin + Duration::from_millis(300), &AtomicBool::new(false)).unwrap();
        let took = begin.elapsed() - Duration::from_millis(300);
        println!("decoded {length:?}, playback took {took:?}");
        assert!(took >= length - Duration::from_millis(100) && took < length + Duration::from_millis(300));
    }
}
