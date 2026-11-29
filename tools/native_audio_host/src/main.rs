use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use transit_dsp::{Plugin, Transport};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const BLOCK: usize = 512;
const MAX_SECONDS: usize = 1_800;
const SELECTED_BUNDLE: &str = "GAW_NATIVE_SELECTED_BUNDLE";

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List {
        bundle: PathBuf,
    },
    Inspect {
        bundle: PathBuf,
        id: String,
    },
    Render {
        bundle: PathBuf,
        id: String,
        audio: Render,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Render {
    input: PathBuf,
    output: PathBuf,
    sample_rate: usize,
    channels: usize,
    frames: usize,
    tail_samples: usize,
    tempo_bpm: f64,
    mix: f32,
    parameters: BTreeMap<String, f32>,
}

#[derive(Serialize)]
struct Descriptor {
    id: String,
    name: String,
    vendor: String,
    version: String,
    is_instrument: bool,
}

enum Format {
    Clap,
    Vst3,
}

impl Format {
    fn load(path: &Path) -> Result<(Self, Vec<Descriptor>)> {
        let ext = path
            .extension()
            .and_then(|part| part.to_str())
            .unwrap_or_default();
        if ext.eq_ignore_ascii_case("clap") {
            let plugins = transit_clap_host::load_bundle(path)?
                .into_iter()
                .map(|item| Descriptor {
                    id: item.id,
                    name: item.name,
                    vendor: item.vendor,
                    version: item.version,
                    is_instrument: item.is_instrument,
                })
                .collect();
            Ok((Self::Clap, plugins))
        } else if ext.eq_ignore_ascii_case("vst3") {
            transit_vst3_host::adopt_main_thread();
            let plugins = transit_vst3_host::load_bundle(path)?
                .into_iter()
                .map(|item| Descriptor {
                    id: item.id,
                    name: item.name,
                    vendor: item.vendor,
                    version: item.version,
                    is_instrument: item.is_instrument,
                })
                .collect();
            Ok((Self::Vst3, plugins))
        } else {
            Err("Choose a CLAP or VST3 effect bundle".into())
        }
    }

    fn instantiate(&self, id: &str) -> Result<Box<dyn Plugin>> {
        match self {
            Self::Clap => Ok(transit_clap_host::instantiate(id)?),
            Self::Vst3 => Ok(transit_vst3_host::instantiate(id)?),
        }
    }

    fn use_scanner(&self, bundle: &Path) -> Result<()> {
        let program = std::env::current_exe()?;
        match self {
            Self::Clap => {
                transit_clap_host::set_extra_dirs(vec![bundle.to_path_buf()]);
                transit_clap_host::set_scanner(Some(program));
            }
            Self::Vst3 => {
                transit_vst3_host::set_extra_dirs(vec![bundle.to_path_buf()]);
                transit_vst3_host::set_scanner(Some(program));
            }
        }
        Ok(())
    }

    fn service(&self) {
        match self {
            Self::Clap => {
                transit_clap_host::service_requests();
            }
            Self::Vst3 => {
                transit_vst3_host::service_requests();
            }
        }
    }
}

fn open(path: &Path, id: &str) -> Result<(Format, Box<dyn Plugin>)> {
    let (format, plugins) = Format::load(path)?;
    let descriptor = plugins
        .iter()
        .find(|item| item.id == id)
        .ok_or("Effect ID not found in this bundle")?;
    if descriptor.is_instrument {
        return Err("Choose an audio effect for processing recorded stems".into());
    }
    format.use_scanner(path)?;
    let plugin = format.instantiate(id)?;
    Ok((format, plugin))
}

fn transport(position: usize, rate: usize, tempo: f64) -> Transport {
    let seconds = position as f64 / rate as f64;
    let quarters = seconds * tempo / 60.0;
    let bar = (quarters / 4.0).floor() as i64;
    Transport {
        playing: true,
        recording: false,
        tempo,
        numerator: 4,
        denominator: 4,
        samples: position as i64,
        seconds,
        quarters,
        bar_start: bar as f64 * 4.0,
        bar,
    }
}

fn render(format: &Format, plugin: &mut dyn Plugin, spec: &Render) -> Result<Value> {
    let Render {
        channels,
        frames,
        sample_rate,
        tail_samples,
        tempo_bpm,
        mix,
        ..
    } = *spec;
    if !(channels == 1 || channels == 2)
        || ![44_100, 48_000, 96_000].contains(&sample_rate)
        || frames == 0
        || frames.saturating_add(tail_samples) > sample_rate * MAX_SECONDS
        || !(20.0..=300.0).contains(&tempo_bpm)
        || !(0.0..=1.0).contains(&mix)
    {
        return Err("Choose valid mono or stereo PCM, mix, tempo, and duration".into());
    }
    let stride = channels * size_of::<f32>();
    if fs::metadata(&spec.input)?.len() != (stride * frames) as u64 {
        return Err("The input PCM length differs from the requested sample count".into());
    }

    plugin.prepare(sample_rate as f32, BLOCK, channels);
    for (id, &setting) in &spec.parameters {
        let param = plugin
            .info()
            .param(id)
            .ok_or_else(|| format!("Unknown effect parameter {id}"))?;
        if !(param.min..=param.max).contains(&setting) || !plugin.set_param(id, setting) {
            return Err(format!("Value is out of range for {}", param.name).into());
        }
    }
    let mut planar = vec![vec![0.0; BLOCK]; channels];
    plugin.set_transport(&transport(0, sample_rate, tempo_bpm));
    plugin.set_input_silent(true);
    plugin.process(&mut planar, BLOCK);
    format.service();
    if plugin.process_errors() != 0 || plugin.params_pending() {
        return Err("The effect could not apply its initial settings".into());
    }
    plugin.reset();
    let latency = plugin.latency();
    if latency > sample_rate * 10 {
        return Err("The effect requests more than ten seconds of latency compensation".into());
    }

    let mut input = BufReader::new(File::open(&spec.input)?);
    let mut dry = BufReader::new(File::open(&spec.input)?);
    let mut output = BufWriter::new(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&spec.output)?,
    );
    let mut raw = vec![0_u8; BLOCK * stride];
    let mut dry_sample = [0_u8; size_of::<f32>()];
    let output_frames = frames + tail_samples;
    let total = latency + output_frames;
    for start in (0..total).step_by(BLOCK) {
        let block_frames = BLOCK.min(total - start);
        let source_frames = block_frames.min(frames.saturating_sub(start));
        input.read_exact(&mut raw[..source_frames * stride])?;
        raw[source_frames * stride..block_frames * stride].fill(0);
        let mut silent = true;
        for (frame, samples) in raw[..block_frames * stride]
            .chunks_exact(stride)
            .enumerate()
        {
            for (channel, sample) in samples.chunks_exact(size_of::<f32>()).enumerate() {
                let value = f32::from_le_bytes(sample.try_into()?);
                if !value.is_finite() {
                    return Err("The input contains a non-finite sample".into());
                }
                silent &= value == 0.0;
                planar[channel][frame] = value;
            }
        }
        plugin.set_transport(&transport(start, sample_rate, tempo_bpm));
        plugin.set_input_silent(silent);
        plugin.process(&mut planar, block_frames);
        format.service();
        if plugin.process_errors() != 0 || plugin.latency() != latency {
            return Err("The effect failed or changed latency during processing".into());
        }
        for frame in latency.saturating_sub(start).min(block_frames)..block_frames {
            for channel in &planar {
                let original = if start + frame - latency < frames {
                    dry.read_exact(&mut dry_sample)?;
                    f32::from_le_bytes(dry_sample)
                } else {
                    0.0
                };
                let wet = channel[frame];
                if !wet.is_finite() {
                    return Err("The effect produced a non-finite sample".into());
                }
                let value = if mix == 0.0 {
                    original
                } else {
                    original.mul_add(1.0 - mix, wet * mix)
                };
                if !value.is_finite() {
                    return Err("The wet and dry mix exceeded the PCM range".into());
                }
                output.write_all(&value.to_le_bytes())?;
            }
        }
    }
    output.flush()?;
    Ok(json!({
        "id": plugin.info().id, "channels": channels, "sample_rate": sample_rate,
        "sample_frames": output_frames, "latency_samples": latency,
        "reported_tail_samples": plugin.tail_samples(),
    }))
}

fn execute(request: Request) -> Result<Value> {
    match request {
        Request::List { bundle } => Ok(json!({ "plugins": Format::load(&bundle)?.1 })),
        Request::Inspect { bundle, id } => {
            let (_, plugin) = open(&bundle, &id)?;
            let values: BTreeMap<_, _> = plugin
                .info()
                .params
                .iter()
                .filter_map(|param| {
                    plugin
                        .param(param.id)
                        .filter(|value| value.is_finite())
                        .map(|value| (param.id, value))
                })
                .collect();
            Ok(
                json!({ "effect": plugin.info(), "values": values, "sidechain": plugin.has_key_input() }),
            )
        }
        Request::Render { bundle, id, audio } => {
            let _offline = transit_vst3_host::offline_scope();
            let (format, mut plugin) = open(&bundle, &id)?;
            render(&format, plugin.as_mut(), &audio)
        }
    }
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [request, report] = args.as_slice() else {
        return Err("Use gaw-native-audio-host REQUEST.json REPORT.json".into());
    };
    if request == transit_clap_host::SCAN_FLAG || request == transit_vst3_host::SCAN_FLAG {
        let selected = std::env::var_os(SELECTED_BUNDLE).map(PathBuf::from);
        let candidate = fs::canonicalize(report).ok();
        let response = match candidate.filter(|path| selected.as_ref() == Some(path)) {
            Some(_) if request == transit_clap_host::SCAN_FLAG => {
                transit_clap_host::scan_reply(Path::new(report))
            }
            Some(_) => transit_vst3_host::scan_reply(Path::new(report)),
            None => {
                transit_host_common::scan_cache::enter_child();
                transit_host_common::scan_cache::reply(Ok::<Vec<Descriptor>, &str>(Vec::new()))
            }
        };
        println!("{response}");
        return Ok(());
    }
    let request: Request = serde_json::from_reader(BufReader::new(File::open(request)?))?;
    if let Request::Inspect { bundle, .. } | Request::Render { bundle, .. } = &request {
        let selected = fs::canonicalize(bundle)?;
        // SAFETY: This runs on the sole thread before initializing a host or loading a plug-in.
        unsafe { std::env::set_var(SELECTED_BUNDLE, selected) };
    }
    let output = execute(request)?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(report)?;
    serde_json::to_writer_pretty(file, &output)?;
    Ok(())
}

fn main() -> std::process::ExitCode {
    if let Err(error) = run() {
        eprintln!("{error}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
