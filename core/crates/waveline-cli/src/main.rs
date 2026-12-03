//! `waveline` — try the core from a terminal: play, render to WAV, scan, search, loudness.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use waveline_core::decode::{AudioFormat, Decoder};
use waveline_core::dsp::eq::EqSettings;
use waveline_core::dsp::gain::ReplayGainMode;
use waveline_core::dsp::{loudness, presets};
use waveline_core::engine::{
    Backend, EngineSettings, Player, PlayerConfig, PlayerEvent, QueueItem, Renderer, RepeatMode, SleepTimer,
};
use waveline_core::library::{self, AlbumSort, Library, ScanOptions, TagEdit, TagField};

#[derive(Parser)]
#[command(name = "waveline", version, about = "Waveline audio core command-line tool")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum Rg {
    Off,
    Track,
    Album,
    Smart,
}

#[derive(clap::Args, Clone)]
struct PlaybackArgs {
    /// Crossfade in seconds (0 = gapless).
    #[arg(long, default_value_t = 0.0)]
    crossfade: f32,
    /// Built-in EQ preset name (see `waveline eq-presets`).
    #[arg(long)]
    eq: Option<String>,
    /// Equalizer APO / AutoEQ ParametricEQ.txt file.
    #[arg(long)]
    eq_file: Option<PathBuf>,
    /// ReplayGain mode.
    #[arg(long, value_enum, default_value_t = Rg::Smart)]
    replaygain: Rg,
    #[arg(long)]
    shuffle: bool,
    #[arg(long)]
    repeat: bool,
    /// Volume 0–1.
    #[arg(long, default_value_t = 1.0)]
    volume: f32,
    /// Playback speed 0.5–2 (pitch kept).
    #[arg(long, default_value_t = 1.0)]
    speed: f32,
    /// Pitch shift in semitones, −12…12.
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    pitch: f32,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show stream info and tags for files.
    Info { files: Vec<PathBuf> },
    /// Play files on the default (or chosen) output device. Type n/p/space/q + Enter to control.
    Play {
        files: Vec<PathBuf>,
        #[command(flatten)]
        opts: PlaybackArgs,
        /// Output device name (see `waveline devices`).
        #[arg(long)]
        device: Option<String>,
        /// Stop after this many minutes (fades out over 10 s).
        #[arg(long)]
        sleep_minutes: Option<f64>,
        /// Don't register with system media controls (MPRIS / SMTC / Now Playing).
        #[arg(long)]
        no_media_controls: bool,
        /// Show the current synced-lyric line as the title in system media controls.
        #[arg(long)]
        lyrics_in_metadata: bool,
        /// Control playback from a browser on the LAN: prints the address and PIN. 0 = any port.
        #[arg(long, value_name = "PORT")]
        remote: Option<u16>,
    },
    /// Render files through the full engine to a WAV file (offline, faster than real time).
    Render {
        files: Vec<PathBuf>,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long, default_value_t = 44_100)]
        rate: u32,
        #[command(flatten)]
        opts: PlaybackArgs,
    },
    /// Scan folders into a library database.
    Scan {
        dirs: Vec<PathBuf>,
        #[arg(long, default_value = "waveline.db")]
        db: PathBuf,
        /// Folders to exclude.
        #[arg(long)]
        hide: Vec<PathBuf>,
        /// Ignore files shorter than this many seconds.
        #[arg(long, default_value_t = 30.0)]
        min_secs: f64,
    },
    /// Search the library.
    Search {
        query: String,
        #[arg(long, default_value = "waveline.db")]
        db: PathBuf,
    },
    /// List albums.
    Albums {
        #[arg(long, default_value = "waveline.db")]
        db: PathBuf,
    },
    /// List probable duplicates (best quality first in each group).
    Dupes {
        #[arg(long, default_value = "waveline.db")]
        db: PathBuf,
    },
    /// Measure loudness (EBU R128) and optionally write ReplayGain tags. Files are treated as
    /// one album.
    Loudness {
        files: Vec<PathBuf>,
        #[arg(long)]
        write: bool,
    },
    /// Analyse how files sound: tempo, key (with Camelot code), energy, brightness.
    Analyze { files: Vec<PathBuf> },
    /// Check files: spectrum (lossless files converted from MP3/AAC) and a full decode (damage).
    Check { files: Vec<PathBuf> },
    /// List output devices.
    Devices,
    /// List built-in EQ presets.
    EqPresets,
}

fn settings_from(o: &PlaybackArgs) -> Result<EngineSettings> {
    let mut s =
        EngineSettings { crossfade_secs: o.crossfade, volume: o.volume, shuffle: o.shuffle, ..Default::default() };
    s.repeat = if o.repeat { RepeatMode::All } else { RepeatMode::Off };
    s.speed = o.speed.clamp(0.5, 2.0);
    s.pitch_semitones = o.pitch.clamp(-12.0, 12.0);
    s.replay_gain.mode = match o.replaygain {
        Rg::Off => ReplayGainMode::Off,
        Rg::Track => ReplayGainMode::Track,
        Rg::Album => ReplayGainMode::Album,
        Rg::Smart => ReplayGainMode::Smart,
    };
    if let Some(name) = &o.eq {
        let p = presets::builtin()
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .with_context(|| format!("unknown preset {name}"))?;
        s.eq = EqSettings { enabled: true, ..p };
    }
    if let Some(path) = &o.eq_file {
        let text = std::fs::read_to_string(path)?;
        s.eq = presets::parse_apo(&path.display().to_string(), &text)?;
    }
    Ok(s)
}

/// Queue items with tags (album, track numbers, ReplayGain) so smart features work.
fn items_for(files: &[PathBuf]) -> Vec<QueueItem> {
    let split = library::SplitConfig::default();
    files
        .iter()
        .map(|p| {
            let mut q = QueueItem::from_path(p);
            if let Ok(t) = library::tags::read(p, &split) {
                q.title = t.title;
                q.artist = Some(t.artists.join(", "));
                q.album_key = t.album.clone().map(|a| format!("{a}\u{1f}{}", t.album_artists.join(", ")));
                q.album = t.album;
                q.track_number = t.track_number;
                q.disc_number = t.disc_number;
                q.replay_gain = t.replay_gain;
            }
            q
        })
        .collect()
}

fn label(q: &QueueItem) -> String {
    match (&q.artist, &q.title) {
        (Some(a), Some(t)) if !a.is_empty() => format!("{a} — {t}"),
        (_, Some(t)) => t.clone(),
        _ => q.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Info { files } => {
            for f in files {
                let dec = Decoder::open(&f)?;
                let tags = library::tags::read(&f, &Default::default()).ok();
                println!("{}", f.display());
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({ "stream": dec.info(), "tags": tags }))?
                );
            }
        }
        Cmd::Play { files, opts, device, sleep_minutes, no_media_controls, lyrics_in_metadata, remote } => {
            if files.is_empty() {
                bail!("no files given");
            }
            let items = items_for(&files);
            let backend = match device.as_deref() {
                // Handy for testing without a sound card.
                Some("null") => {
                    Backend::Null { format: AudioFormat { sample_rate: 48_000, channels: 2 }, realtime: true }
                }
                _ => Backend::System { device },
            };
            let player = std::sync::Arc::new(Player::new(PlayerConfig {
                backend,
                buffer_ms: 300,
                settings: settings_from(&opts)?,
            })?);
            let _controls = if no_media_controls {
                None
            } else {
                let cfg = waveline_core::media_controls::MediaControlsConfig {
                    dbus_name: format!("waveline.cli{}", std::process::id()),
                    display_name: "Waveline".into(),
                    cover_dir: std::env::temp_dir().join("waveline-cli-covers"),
                    lyrics_cache_dir: None,
                    hwnd: None,
                    lyrics_in_metadata,
                };
                match waveline_core::media_controls::start(player.clone(), None, cfg) {
                    Ok(h) => Some(h),
                    Err(e) => {
                        eprintln!("(media controls unavailable: {e})");
                        None
                    }
                }
            };
            // Files played from the command line aren't in a library: the remote can control
            // playback but its search finds nothing.
            let _remote = match remote {
                Some(port) => {
                    let lib = std::sync::Arc::new(parking_lot::Mutex::new(Library::open_in_memory()?));
                    let h = waveline_core::remote::start(player.clone(), lib, port, std::sync::Arc::new(|_, _| {}))?;
                    let info = h.info();
                    eprintln!("Remote: {}  PIN {}", info.urls.join("  or  "), info.pin);
                    Some(h)
                }
                None => None,
            };
            let s = player.status();
            if let Some(fmt) = s.output {
                eprintln!("Output: {} @ {} Hz, {} ch", s.device.unwrap_or_default(), fmt.sample_rate, fmt.channels);
            }
            if let Some(m) = sleep_minutes {
                player.set_sleep_timer(Some(SleepTimer::After {
                    secs: m * 60.0,
                    finish_track: false,
                    fade_secs: 10.0,
                }));
            }
            player.set_queue(items, 0, true);
            eprintln!("Controls: [Enter]=pause/play  n=next  p=previous  +/-=seek 10s  q=quit");
            let (tx, rx) = std::sync::mpsc::channel::<String>();
            std::thread::spawn(move || {
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });
            loop {
                while let Ok(cmd) = rx.try_recv() {
                    match cmd.trim() {
                        "" => player.toggle_pause(),
                        "n" => player.next(),
                        "p" => player.previous(),
                        "+" => player.seek(player.status().position_secs + 10.0),
                        "-" => player.seek((player.status().position_secs - 10.0).max(0.0)),
                        "q" => return Ok(()),
                        _ => {}
                    }
                }
                match player.wait_event(Duration::from_millis(200)) {
                    Some(PlayerEvent::TrackChanged { queue_index: Some(i), .. }) => {
                        let q = player.queue();
                        eprintln!("▶ [{}/{}] {}", i + 1, q.len(), label(&q[i]));
                    }
                    Some(PlayerEvent::TrackFailed { queue_index, error }) => {
                        eprintln!("✗ track {}: {error}", queue_index + 1)
                    }
                    Some(PlayerEvent::OutputLost { reason }) => eprintln!("Output lost ({reason}); paused"),
                    Some(PlayerEvent::SleepTimerFired) => {
                        eprintln!("Sleep timer: stopped");
                        return Ok(());
                    }
                    Some(PlayerEvent::QueueEnded) => return Ok(()),
                    _ => {}
                }
                let st = player.status();
                eprint!("\r  {:>6.1}s / {:>6.1}s   ", st.position_secs, st.duration_secs.unwrap_or(0.0));
                let _ = std::io::stderr().flush();
            }
        }
        Cmd::Render { files, out, rate, opts } => {
            let fmt = AudioFormat { sample_rate: rate, channels: 2 };
            let mut r = Renderer::new(fmt, settings_from(&opts)?);
            r.set_queue(items_for(&files), 0);
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut w = hound::WavWriter::create(&out, spec)?;
            let mut buf = vec![0f32; 8192];
            let mut frames = 0u64;
            loop {
                let n = r.render(&mut buf)?;
                for s in &buf[..n * 2] {
                    w.write_sample(*s)?;
                }
                frames += n as u64;
                for ev in r.take_events() {
                    if let waveline_core::engine::RenderEvent::TrackFailed { queue_index, error } = ev {
                        eprintln!("✗ track {}: {error}", queue_index + 1);
                    }
                }
                if n < 4096 {
                    break;
                }
            }
            w.finalize()?;
            eprintln!("Wrote {} ({:.2} s at {rate} Hz)", out.display(), frames as f64 / rate as f64);
        }
        Cmd::Scan { dirs, db, hide, min_secs } => {
            let mut lib = Library::open(&db)?;
            let mut o = ScanOptions::new(dirs);
            o.hidden = hide;
            o.min_duration_secs = min_secs;
            let report = library::scan(&mut lib, &o, |p| {
                eprint!("\r{} {}/{}   ", p.phase, p.done, p.total);
            })?;
            eprintln!();
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        Cmd::Search { query, db } => {
            let lib = Library::open(&db)?;
            let r = lib.search(&query, 25)?;
            for a in &r.artists {
                println!("artist  {} ({} tracks)", a.name, a.track_count);
            }
            for a in &r.albums {
                println!(
                    "album   {} — {} ({})",
                    a.album_artist,
                    a.title,
                    a.year.map(|y| y.to_string()).unwrap_or_default()
                );
            }
            for t in &r.tracks {
                println!("track   {} — {}   [{}]", t.artists.join(", "), t.title, t.path.display());
            }
        }
        Cmd::Albums { db } => {
            let lib = Library::open(&db)?;
            for a in lib.albums(AlbumSort::Artist)? {
                println!(
                    "{:<30} {:<40} {:>4} {:>3} tracks",
                    a.album_artist,
                    a.title,
                    a.year.map(|y| y.to_string()).unwrap_or_default(),
                    a.track_count
                );
            }
        }
        Cmd::Dupes { db } => {
            let lib = Library::open(&db)?;
            for group in lib.find_duplicates()? {
                println!("{} — {}", group[0].artists.join(", "), group[0].title);
                for (i, t) in group.iter().enumerate() {
                    println!(
                        "  {} {} ({}, {} Hz, {} kbps)",
                        if i == 0 { "keep" } else { "    " },
                        t.path.display(),
                        t.codec,
                        t.sample_rate.unwrap_or(0),
                        t.bitrate_kbps.unwrap_or(0)
                    );
                }
            }
        }
        Cmd::Loudness { files, write } => {
            let refs: Vec<&std::path::Path> = files.iter().map(|p| p.as_path()).collect();
            let infos = loudness::scan_album(&refs)?;
            for (f, i) in files.iter().zip(&infos) {
                println!(
                    "{:+6.2} dB  peak {:.3}  album {:+6.2} dB   {}",
                    i.track_gain_db.unwrap_or(0.0),
                    i.track_peak.unwrap_or(0.0),
                    i.album_gain_db.unwrap_or(0.0),
                    f.display()
                );
                if write {
                    let edit = TagEdit::default()
                        .set(TagField::ReplayGainTrackGain, format!("{:+.2} dB", i.track_gain_db.unwrap_or(0.0)))
                        .set(TagField::ReplayGainTrackPeak, format!("{:.6}", i.track_peak.unwrap_or(0.0)))
                        .set(TagField::ReplayGainAlbumGain, format!("{:+.2} dB", i.album_gain_db.unwrap_or(0.0)))
                        .set(TagField::ReplayGainAlbumPeak, format!("{:.6}", i.album_peak.unwrap_or(0.0)));
                    library::tags::write(f, &edit)?;
                }
            }
        }
        Cmd::Analyze { files } => {
            use waveline_core::sonic;
            for f in &files {
                match sonic::analyze(f) {
                    Ok(a) => println!(
                        "{}\n  {} · {} / {} (confidence {:.2}) · energy {:.0}% · \
                         brightness {:.0} Hz · dynamics {:.1} dB · {:.1} onsets/s",
                        f.display(),
                        if a.bpm > 0.0 {
                            format!("{:.1} BPM (confidence {:.1})", a.bpm, a.bpm_confidence)
                        } else {
                            "no steady beat".into()
                        },
                        sonic::key_name(a.key),
                        sonic::camelot(a.key),
                        a.key_confidence,
                        a.energy * 100.0,
                        a.brightness_hz,
                        a.dynamics_db,
                        a.onset_rate
                    ),
                    Err(e) => println!("{}\n  ERROR {e}", f.display()),
                }
            }
        }
        Cmd::Check { files } => {
            use waveline_core::analysis;
            for f in &files {
                let v = analysis::verify(f);
                let decode = match (&v.error, v.ok) {
                    (Some(e), _) => format!("ERROR {e}"),
                    (None, true) => "decodes cleanly".into(),
                    (None, false) => format!(
                        "DAMAGED: {} bad packets, {:.2} s of {:.2} s",
                        v.bad_packets,
                        v.decoded_secs,
                        v.expected_secs.unwrap_or(f64::NAN)
                    ),
                };
                let spectrum = match analysis::spectrum(f) {
                    Ok(r) if r.suspect_transcode => {
                        format!(
                            "LIKELY TRANSCODE: cut off at {:.1} kHz ({:.0} dB cliff)",
                            r.cutoff_hz / 1000.0,
                            r.cliff_db
                        )
                    }
                    Ok(r) => format!("{:?}, content to {:.1} kHz", r.bandwidth, r.cutoff_hz / 1000.0),
                    Err(e) => format!("spectrum failed: {e}"),
                };
                println!("{}\n  {decode}\n  {spectrum}", f.display());
            }
        }
        Cmd::Devices => {
            for d in waveline_core::engine::output::list_devices() {
                println!("{d}");
            }
        }
        Cmd::EqPresets => {
            for p in presets::builtin() {
                let gains: Vec<String> = p.bands.iter().map(|b| format!("{:+.1}", b.gain_db)).collect();
                println!("{:<15} {}", p.name, gains.join(" "));
            }
        }
    }
    Ok(())
}
