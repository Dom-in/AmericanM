//! Proximity voice chat: the microphone and speakers, and the glue between
//! them, the connection and scripts. The sound work itself (codec, jitter
//! buffers, mixing) is `am-voice`.
//!
//! Sending: the microphone runs while the session does, but its samples
//! are dropped unless the player transmits: push-to-talk (`push_to_talk`,
//! N by default) held, or open mic switched on in `voice.txt` and the
//! voice gate hearing speech. A frame that is not sent is gone; nothing is
//! ever written to disk. While the player transmits, a microphone shows on
//! screen (the `americanm-voice` page).
//!
//! Hearing: the server relays the frames of players near enough, in the
//! same routing bucket; each is played at a volume from the distance
//! between the two players (and the talker's range), unless a script set
//! that player's volume.
//!
//! Settings: `voice.txt` in `AMERICANM_HOME` (`key = value`): `enabled`,
//! `open_mic`, `open_mic_level`, `volume`, `mic_volume`. The server turns
//! voice off for everyone with `setr voice_enabled false`.
//! `AMERICANM_VOICE_LOOPBACK=1` plays the player's own voice back through
//! the codec (a microphone check on one PC; it is still sent as usual).

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use am_client_script::{VoiceRequest, VoiceView};
use am_protocol::{PlayerId, VoiceFrame, VoiceTarget};
use am_voice::{Capture, FRAME, Mixer, RATE, Transmit, proximity_gain};

use crate::Log;

/// The talker id the loopback plays under.
const LOOPBACK: PlayerId = PlayerId::MAX;
/// How far a player is heard until a script says otherwise, in metres.
pub const DEFAULT_PROXIMITY: f32 = 15.0;
/// Sound queued for the speakers, in seconds: enough to ride out a late
/// wake-up of the voice thread, little enough not to be heard as delay.
const PLAYBACK_AHEAD: f32 = 0.06;
/// Most microphone sound kept waiting (the voice thread stalled).
const CAPTURE_MAX_SECONDS: usize = 1;

/// The ranges the voice range key (`voice_range`, F5) steps through, by
/// name; Normal is [`DEFAULT_PROXIMITY`].
pub const MODES: [(&str, f32); 3] = [
    ("Whisper", 5.0),
    ("Normal", DEFAULT_PROXIMITY),
    ("Shouting", 30.0),
];

/// The name the indicator shows for a range: a mode's, or metres for a
/// range a script set.
pub fn mode_name(proximity: f32) -> String {
    match MODES.iter().find(|(_, r)| (r - proximity).abs() < 0.01) {
        Some((name, _)) => (*name).to_owned(),
        None => format!("{proximity:.0} m"),
    }
}

/// The range after `proximity` when the key is pressed: the next mode up,
/// back to the first after the last.
pub fn next_mode(proximity: f32) -> f32 {
    MODES
        .iter()
        .map(|(_, r)| *r)
        .find(|r| *r > proximity + 0.01)
        .unwrap_or(MODES[0].1)
}

pub const RESOURCE: &str = "americanm-voice";
pub const PAGE: &str = "voice/index.html";

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub open_mic: bool,
    /// Level (RMS, 0-1) that opens the open-mic gate.
    pub open_mic_level: f32,
    /// Everyone else's volume, 0-2.
    pub volume: f32,
    /// The microphone's level, 0-4.
    pub mic_volume: f32,
    /// The microphone and the speakers (or headphones) by name; empty: the
    /// Windows default.
    pub input_device: String,
    pub output_device: String,
    pub loopback: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            open_mic: false,
            open_mic_level: 0.01,
            volume: 1.0,
            mic_volume: 1.0,
            input_device: String::new(),
            output_device: String::new(),
            loopback: false,
        }
    }
}

impl Settings {
    /// `voice.txt`: the defaults with the file's lines on top. Returns the
    /// settings and a line per problem.
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut s = Self::default();
        let mut problems = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                problems.push(format!("line {}: no '='", n + 1));
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            let flag = || match v.to_ascii_lowercase().as_str() {
                "true" | "1" | "on" | "yes" => Some(true),
                "false" | "0" | "off" | "no" => Some(false),
                _ => None,
            };
            let num = |max: f32| v.parse::<f32>().ok().filter(|x| (0.0..=max).contains(x));
            let ok = match k {
                "enabled" => flag().map(|b| s.enabled = b),
                "open_mic" => flag().map(|b| s.open_mic = b),
                "open_mic_level" => num(1.0).map(|x| s.open_mic_level = x),
                "volume" => num(2.0).map(|x| s.volume = x),
                "mic_volume" => num(4.0).map(|x| s.mic_volume = x),
                "input_device" => {
                    s.input_device = v.to_owned();
                    Some(())
                }
                "output_device" => {
                    s.output_device = v.to_owned();
                    Some(())
                }
                _ => {
                    problems.push(format!("line {}: no setting {k:?}", n + 1));
                    continue;
                }
            };
            if ok.is_none() {
                problems.push(format!("line {}: bad value for {k}: {v:?}", n + 1));
            }
        }
        (s, problems)
    }

    /// `voice.txt` for these settings (what the settings screen saves).
    pub fn to_text(&self) -> String {
        let mut t = format!(
            "# AmericanM voice chat (saved by the settings screen)\n\
             enabled = {}\nopen_mic = {}\nopen_mic_level = {}\nvolume = {}\nmic_volume = {}\n",
            self.enabled, self.open_mic, self.open_mic_level, self.volume, self.mic_volume
        );
        for (k, v) in [
            ("input_device", &self.input_device),
            ("output_device", &self.output_device),
        ] {
            // A '#' would start a comment when read back.
            if !v.is_empty() && !v.contains(['#', '\n']) {
                t.push_str(&format!("{k} = {v}\n"));
            }
        }
        t
    }
}

/// What to send now, from the settings and whether push-to-talk is held.
pub fn transmit(allowed: bool, ptt: bool, open_mic: bool) -> Transmit {
    match (allowed, ptt, open_mic) {
        (false, _, _) => Transmit::Off,
        (true, true, _) => Transmit::On,
        (true, false, true) => Transmit::Gated,
        (true, false, false) => Transmit::Off,
    }
}

/// The range to send with: 0 means "no limit" as in the game's own
/// talker proximity (the server still caps it).
pub fn send_range(proximity: f32) -> f32 {
    if proximity <= 0.0 {
        am_protocol::limits::VOICE_RANGE_MAX
    } else {
        proximity
    }
}

struct State {
    settings: Settings,
    proximity: f32,
    /// `NetworkSetVoiceActive`.
    script_active: bool,
    /// The server's replicated `voice_enabled`.
    server_enabled: bool,
    overrides: HashMap<PlayerId, f32>,
    listener: Option<[f32; 3]>,
    positions: HashMap<PlayerId, [f32; 3]>,
    /// Each talker's range, from its last frame.
    ranges: HashMap<PlayerId, f32>,
    mixer: Mixer,
    me: PlayerId,
    transmitting: bool,
    /// The microphone's loudness (RMS after its volume, 0-1), whether or
    /// not it is sent: for the settings' level bar.
    mic_level: f32,
    /// A menu is up: the indicator hides, as it would sit on the menu.
    paused: bool,
    /// The session runs voice and a device opened.
    connected: bool,
    started: Instant,
}

impl State {
    fn new() -> Self {
        Self {
            settings: Settings::default(),
            proximity: DEFAULT_PROXIMITY,
            script_active: true,
            server_enabled: true,
            overrides: HashMap::new(),
            listener: None,
            positions: HashMap::new(),
            ranges: HashMap::new(),
            mixer: Mixer::new(),
            me: 0,
            transmitting: false,
            mic_level: 0.0,
            paused: false,
            connected: false,
            started: Instant::now(),
        }
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn allowed(&self) -> bool {
        self.settings.enabled && self.server_enabled && self.script_active
    }

    /// A talker's volume.
    fn gain(&self, id: PlayerId) -> f32 {
        let base = if id == LOOPBACK {
            1.0
        } else if let Some(v) = self.overrides.get(&id) {
            *v
        } else {
            let range = self.ranges.get(&id).copied().unwrap_or(DEFAULT_PROXIMITY);
            match (self.listener, self.positions.get(&id)) {
                (Some(l), Some(p)) => proximity_gain(am_voice::distance(l, *p), range),
                // The server found them near enough; we do not know where.
                _ => 1.0,
            }
        };
        base * self.settings.volume
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::new))
}

/// Where `voice.txt` is (set when voice starts).
static HOME: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// The settings in use.
pub fn settings() -> Settings {
    with(|s| s.settings.clone())
}

/// The microphone's level now (0-1), sent or not: the settings' meter.
pub fn mic_level() -> f32 {
    with(|s| s.mic_level)
}

/// Changes the settings now (devices are opened again by the voice
/// thread) and saves them to `voice.txt`.
pub fn change(f: impl FnOnce(&mut Settings)) -> std::io::Result<()> {
    let text = with(|s| {
        f(&mut s.settings);
        s.settings.to_text()
    });
    match HOME.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some(home) => std::fs::write(home.join("voice.txt"), text),
        None => Ok(()),
    }
}

/// The microphones and the speakers Windows has, by name.
pub fn device_names() -> (Vec<String>, Vec<String>) {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    let names = |it: Result<_, _>| -> Vec<String> {
        let it: Box<dyn Iterator<Item = cpal::Device>> = match it {
            Ok(i) => i,
            Err(_) => return Vec::new(),
        };
        let mut v: Vec<String> = it
            .filter_map(|d| d.description().ok().map(|n| n.name().to_owned()))
            .collect();
        v.dedup();
        v
    };
    (
        names(
            host.input_devices()
                .map(|i| Box::new(i) as Box<dyn Iterator<Item = _>>),
        ),
        names(
            host.output_devices()
                .map(|i| Box::new(i) as Box<dyn Iterator<Item = _>>),
        ),
    )
}

/// Starts voice for a session: reads `voice.txt`, opens the devices and
/// runs until the connection closes.
pub fn start(sender: am_client_core::StateSender, me: PlayerId, home: &Path, mut log: Log) {
    *HOME.lock().unwrap_or_else(|e| e.into_inner()) = Some(home.to_path_buf());
    let text = std::fs::read_to_string(home.join("voice.txt")).unwrap_or_default();
    let (mut settings, problems) = Settings::parse(&text);
    for p in problems {
        log.line(&format!("voice.txt: {p}"));
    }
    settings.loopback = std::env::var_os("AMERICANM_VOICE_LOOPBACK").is_some_and(|v| v == "1");
    if !settings.enabled {
        log.line("voice chat is off (voice.txt)");
    }
    with(|s| {
        *s = State {
            settings,
            me,
            ..State::new()
        }
    });
    let _ = std::thread::Builder::new()
        .name("americanm-voice".into())
        .spawn(move || run(&sender, &mut log));
}

/// A frame from another player, relayed by the server.
pub fn received(from: PlayerId, target: VoiceTarget, frame: VoiceFrame) {
    with(|s| {
        if !s.allowed() || from == s.me {
            return;
        }
        let VoiceTarget::Proximity { range } = target;
        s.ranges.insert(from, range);
        let now = s.now_ms();
        s.mixer.received(from, frame, now);
    });
}

/// Where other players are, as the server last said.
pub fn positions(list: impl IntoIterator<Item = (PlayerId, [f32; 3])>) {
    with(|s| {
        for (id, p) in list {
            s.positions.insert(id, p);
        }
    });
}

/// Where this player is (`None`: not in the world).
/// Whether a menu (pause menu, map, settings) is up.
pub fn set_paused(paused: bool) {
    with(|s| s.paused = paused);
}

pub fn set_listener(pos: Option<[f32; 3]>) {
    with(|s| s.listener = pos);
}

pub fn player_left(id: PlayerId) {
    with(|s| {
        s.positions.remove(&id);
        s.ranges.remove(&id);
        s.overrides.remove(&id);
        s.mixer.forget(id);
    });
}

/// The server's replicated ConVars: `voice_enabled`.
pub fn convars(list: &[(String, String)]) {
    if let Some((_, v)) = list.iter().find(|(k, _)| k == "voice_enabled") {
        let on = !matches!(v.trim(), "false" | "0" | "off");
        with(|s| s.server_enabled = on);
    }
}

pub fn apply(req: VoiceRequest) {
    with(|s| match req {
        VoiceRequest::Proximity(d) => s.proximity = d,
        VoiceRequest::Active(on) => s.script_active = on,
        VoiceRequest::Volume { player, volume } => match volume {
            Some(v) => {
                s.overrides.insert(player, v);
            }
            None => {
                s.overrides.remove(&player);
            }
        },
    });
}

/// Voice as scripts see it.
pub fn view() -> VoiceView {
    with(|s| {
        let now = s.now_ms();
        let mut talking = s.mixer.talkers(now);
        talking.retain(|id| *id != LOOPBACK);
        if s.transmitting {
            talking.insert(0, s.me);
        }
        VoiceView {
            connected: s.connected && s.allowed(),
            proximity: s.proximity,
            talking,
        }
    })
}

/// The on-screen indicator's message: whether this player transmits, and
/// who else is talking.
pub fn indicator_json() -> String {
    let (on, me, open_mic, talkers, proximity) = with(|s| {
        let now = s.now_ms();
        let talkers: Vec<PlayerId> = s
            .mixer
            .talkers(now)
            .into_iter()
            .filter(|id| *id != LOOPBACK)
            .collect();
        (
            s.connected && s.allowed() && !s.paused,
            s.transmitting,
            s.settings.open_mic,
            talkers,
            s.proximity,
        )
    });
    let names: Vec<String> = talkers
        .into_iter()
        .map(|id| {
            crate::loading::json_str(&crate::players::name(id).unwrap_or_else(|| id.to_string()))
        })
        .collect();
    format!(
        "{{\"type\":\"americanm:voice\",\"on\":{on},\"me\":{me},\"openMic\":{open_mic},\"mode\":{},\"talkers\":[{}]}}",
        crate::loading::json_str(&mode_name(proximity)),
        names.join(",")
    )
}

/// Keeps the indicator page up to date; called by the overlay's loop.
pub fn ui_step(page_open: &mut bool, last: &mut String) {
    use am_nui::Command as C;
    let msg = indicator_json();
    if msg == *last {
        return;
    }
    if !*page_open {
        if !with(|s| s.connected) {
            return;
        }
        crate::ui::send(C::Open {
            resource: RESOURCE.into(),
            path: PAGE.into(),
        });
        *page_open = true;
    }
    crate::ui::send(C::Message {
        resource: RESOURCE.into(),
        json: msg.clone(),
    });
    *last = msg;
}

// --- Devices -----------------------------------------------------------------

type Captured = Arc<Mutex<Vec<f32>>>;
type Playback = Arc<Mutex<VecDeque<f32>>>;

struct Device {
    _stream: cpal::Stream,
    rate: u32,
    channels: usize,
}

/// The device called `name` among `devices` (none for an empty name).
fn pick(devices: Option<impl Iterator<Item = cpal::Device>>, name: &str) -> Option<cpal::Device> {
    use cpal::traits::DeviceTrait;
    if name.is_empty() {
        return None;
    }
    devices?.find(|d| d.description().is_ok_and(|n| n.name() == name))
}

fn open_input(host: &cpal::Host, name: &str, into: Captured) -> Result<Device, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let dev = pick(host.input_devices().ok(), name)
        .or_else(|| host.default_input_device())
        .ok_or("no microphone")?;
    let cfg = dev.default_input_config().map_err(|e| e.to_string())?;
    let (rate, channels) = (cfg.sample_rate(), usize::from(cfg.channels()));
    let max = rate as usize * channels * CAPTURE_MAX_SECONDS;
    let push = move |samples: &mut dyn Iterator<Item = f32>| {
        if let Ok(mut q) = into.lock() {
            q.extend(samples);
            if q.len() > max {
                let drop = q.len() - max;
                q.drain(..drop);
            }
        }
    };
    let err = |e: cpal::Error| {
        let _ = e;
    };
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => dev.build_input_stream::<f32, _, _>(
            cfg.config(),
            move |d: &[f32], _: &cpal::InputCallbackInfo| push(&mut d.iter().copied()),
            err,
            None,
        ),
        cpal::SampleFormat::I16 => dev.build_input_stream::<i16, _, _>(
            cfg.config(),
            move |d: &[i16], _: &cpal::InputCallbackInfo| {
                push(&mut d.iter().map(|v| f32::from(*v) / 32_768.0))
            },
            err,
            None,
        ),
        f => return Err(format!("microphone sample format {f} not supported")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(Device {
        _stream: stream,
        rate,
        channels,
    })
}

fn open_output(host: &cpal::Host, name: &str, from: Playback) -> Result<Device, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let dev = pick(host.output_devices().ok(), name)
        .or_else(|| host.default_output_device())
        .ok_or("no speakers")?;
    let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
    let (rate, channels) = (cfg.sample_rate(), usize::from(cfg.channels()));
    let err = |e: cpal::Error| {
        let _ = e;
    };
    // Short of sound (nobody talking, a stall): silence.
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => dev.build_output_stream::<f32, _, _>(
            cfg.config(),
            move |d: &mut [f32], _: &cpal::OutputCallbackInfo| {
                let mut q = from.lock().unwrap_or_else(|e| e.into_inner());
                for s in d.iter_mut() {
                    *s = q.pop_front().unwrap_or(0.0);
                }
            },
            err,
            None,
        ),
        cpal::SampleFormat::I16 => dev.build_output_stream::<i16, _, _>(
            cfg.config(),
            move |d: &mut [i16], _: &cpal::OutputCallbackInfo| {
                let mut q = from.lock().unwrap_or_else(|e| e.into_inner());
                for s in d.iter_mut() {
                    *s = (q.pop_front().unwrap_or(0.0).clamp(-1.0, 1.0) * 32_767.0) as i16;
                }
            },
            err,
            None,
        ),
        f => return Err(format!("speaker sample format {f} not supported")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(Device {
        _stream: stream,
        rate,
        channels,
    })
}

/// The voice thread: microphone to the server, the server to the speakers,
/// every 5 ms, until the connection closes.
fn run(sender: &am_client_core::StateSender, log: &mut Log) {
    let host = cpal::default_host();
    let captured: Captured = Arc::default();
    let playback: Playback = Arc::default();
    // The devices wanted (voice on, microphone, speakers) and those open.
    let wanted = || {
        with(|s| {
            (
                s.settings.enabled,
                s.settings.input_device.clone(),
                s.settings.output_device.clone(),
            )
        })
    };
    let mut have: Option<(bool, String, String)> = None;
    let mut input: Result<Device, String> = Err("off".into());
    let mut output: Result<Device, String> = Err("off".into());
    let mut capture: Option<Capture> = None;
    let mut speaker: Option<(am_voice::resample::Resampler, usize, usize)> = None;
    let mut checked = Instant::now();
    let mut was_sending = false;
    let mut range_held = false;
    let (mut mono, mut out) = (Vec::with_capacity(FRAME * 2), Vec::with_capacity(FRAME * 4));
    while !sender.closed() {
        let tick = Instant::now();
        if have.is_none() || checked.elapsed() > Duration::from_millis(500) {
            checked = Instant::now();
            let want = wanted();
            if have.as_ref() != Some(&want) {
                let (on, mic, spk) = &want;
                let first = have.is_none();
                let mic_changed = have.as_ref().is_none_or(|h| h.0 != *on || h.1 != *mic);
                let spk_changed = have.as_ref().is_none_or(|h| h.0 != *on || h.2 != *spk);
                if mic_changed {
                    // The old stream stops before the new one opens.
                    drop(std::mem::replace(&mut input, Err("off".into())));
                    input = if *on {
                        open_input(&host, mic, captured.clone())
                    } else {
                        Err("off".into())
                    };
                    match &input {
                        Ok(d) => log.line(&format!(
                            "voice: microphone {} Hz, {} channel(s); push-to-talk sends",
                            d.rate, d.channels
                        )),
                        Err(e) if *on || !first => {
                            log.line(&format!("voice: no microphone ({e}); listening only"))
                        }
                        Err(_) => {}
                    }
                    capture = input
                        .as_ref()
                        .ok()
                        .map(|d| Capture::new(d.rate, d.channels));
                }
                if spk_changed {
                    drop(std::mem::replace(&mut output, Err("off".into())));
                    output = if *on {
                        open_output(&host, spk, playback.clone())
                    } else {
                        Err("off".into())
                    };
                    match &output {
                        Ok(d) => log.line(&format!(
                            "voice: speakers {} Hz, {} channel(s)",
                            d.rate, d.channels
                        )),
                        Err(e) if *on || !first => {
                            log.line(&format!("voice: no speakers ({e}); nobody can be heard"))
                        }
                        Err(_) => {}
                    }
                    speaker = output.as_ref().ok().map(|d| {
                        (
                            am_voice::resample::Resampler::new(RATE, d.rate),
                            d.channels,
                            (d.rate as f32 * d.channels as f32 * PLAYBACK_AHEAD) as usize,
                        )
                    });
                }
                let connected = input.is_ok() || output.is_ok();
                with(|s| s.connected = connected);
                have = Some(want);
            }
        }
        let pressed = crate::input::pressed();
        let ptt = pressed.contains(&"push_to_talk");
        let range_key = pressed.contains(&"voice_range");
        if range_key && !range_held {
            let now = with(|s| {
                s.proximity = next_mode(s.proximity);
                s.proximity
            });
            log.line(&format!("voice: range {} ({now} m)", mode_name(now)));
        }
        range_held = range_key;
        if let Some(c) = &mut capture {
            let samples = std::mem::take(&mut *captured.lock().unwrap_or_else(|e| e.into_inner()));
            if !samples.is_empty() {
                let level = am_voice::rms(&samples) * with(|s| s.settings.mic_volume);
                // Rises at once, falls slowly: a bar that is readable.
                with(|s| s.mic_level = level.min(1.0).max(s.mic_level * 0.85));
            }
            let (mode, range, gain, level, loopback) = with(|s| {
                (
                    transmit(s.allowed(), ptt, s.settings.open_mic),
                    send_range(s.proximity),
                    s.settings.mic_volume,
                    s.settings.open_mic_level,
                    s.settings.loopback,
                )
            });
            c.gain = gain;
            c.gate.threshold = level;
            let frames = c.push(&samples, mode);
            for f in &frames {
                sender.send_voice(VoiceTarget::Proximity { range }, f.clone());
            }
            let sending = c.sending();
            with(|s| {
                s.transmitting = sending;
                if loopback {
                    let now = s.now_ms();
                    for f in frames {
                        s.mixer.received(LOOPBACK, f, now);
                    }
                }
            });
            if sending != was_sending {
                was_sending = sending;
                log.line(if sending {
                    "voice: transmitting"
                } else {
                    "voice: stopped transmitting"
                });
            }
        }
        if let Some((resampler, channels, ahead)) = &mut speaker {
            // Mixing is paced by the speakers: a frame whenever the queue
            // runs short, so every talker's buffer drains at their rate.
            while playback.lock().map(|q| q.len()).unwrap_or(usize::MAX) < *ahead {
                let frame = with(|s| {
                    let now = s.now_ms();
                    let gains: HashMap<PlayerId, f32> = s
                        .mixer
                        .ids()
                        .into_iter()
                        .map(|id| (id, s.gain(id)))
                        .collect();
                    s.mixer
                        .mix(now, |id| gains.get(&id).copied().unwrap_or(0.0))
                });
                mono.clear();
                resampler.process(&frame.unwrap_or([0.0; FRAME]), &mut mono);
                out.clear();
                am_voice::resample::upmix(&mono, *channels, &mut out);
                if let Ok(mut q) = playback.lock() {
                    q.extend(out.iter().copied());
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5).saturating_sub(tick.elapsed()));
    }
    with(|s| {
        s.connected = false;
        s.transmitting = false;
        s.mixer = Mixer::new();
    });
    log.line("voice: session ended");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_file_overrides_and_reports_problems() {
        let (s, p) = Settings::parse(
            "# mine\nopen_mic = yes\nvolume = 0.5 # quieter\nmic_volume = 9\nloud = 1\nenabled\n",
        );
        assert!(s.open_mic && s.enabled);
        assert_eq!(s.volume, 0.5);
        assert_eq!(s.mic_volume, 1.0, "out of range: default kept");
        assert_eq!(p.len(), 3, "{p:?}");
        assert_eq!(Settings::parse("").0, Settings::default());
    }

    #[test]
    fn the_range_key_steps_through_the_modes() {
        assert_eq!(mode_name(DEFAULT_PROXIMITY), "Normal");
        assert_eq!(next_mode(DEFAULT_PROXIMITY), 30.0);
        assert_eq!(mode_name(next_mode(30.0)), "Whisper");
        assert_eq!(mode_name(next_mode(5.0)), "Normal");
        // A script's own range: its metres, then the next mode up.
        assert_eq!(mode_name(12.0), "12 m");
        assert_eq!(next_mode(12.0), DEFAULT_PROXIMITY);
        assert_eq!(next_mode(100.0), 5.0);
    }

    #[test]
    fn only_push_to_talk_or_open_mic_send() {
        assert_eq!(transmit(true, false, false), Transmit::Off);
        assert_eq!(transmit(true, true, false), Transmit::On);
        assert_eq!(transmit(true, false, true), Transmit::Gated);
        assert_eq!(transmit(false, true, true), Transmit::Off, "voice off");
        assert_eq!(send_range(0.0), am_protocol::limits::VOICE_RANGE_MAX);
        assert_eq!(send_range(8.0), 8.0);
    }

    #[test]
    fn volume_follows_distance_overrides_and_the_setting() {
        let mut s = State::new();
        s.listener = Some([0.0, 0.0, 0.0]);
        s.positions.insert(2, [5.0, 0.0, 0.0]);
        s.positions.insert(3, [14.0, 0.0, 0.0]);
        s.ranges.insert(2, 15.0);
        s.ranges.insert(3, 15.0);
        assert!(s.gain(2) > s.gain(3));
        assert!(s.gain(3) < 0.05);
        assert_eq!(s.gain(9), 1.0, "position unknown: the server's word");
        s.overrides.insert(3, 0.8);
        assert_eq!(s.gain(3), 0.8);
        s.settings.volume = 0.5;
        assert_eq!(s.gain(3), 0.4);
        assert_eq!(s.gain(LOOPBACK), 0.5);
    }
}
