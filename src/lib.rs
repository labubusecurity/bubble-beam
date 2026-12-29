//! Bubble Beam: forwards a real evdev controller to a virtual uinput device
//! that never carries the real device's identity.

use evdev::{
    uinput::VirtualDevice, AbsInfo, AbsoluteAxisCode, AttributeSet, BusType, Device, EventType,
    InputEvent, InputId, KeyCode, MiscCode, PropType, RelativeAxisCode, SwitchCode, UinputAbsSetup,
};
use serde::Deserialize;
use std::{io, path::PathBuf};

/// Exact name of the virtual device.
pub const VIRTUAL_NAME: &str = "Bubble Beam Virtual Controller";
/// Usage text printed for `--help` and on argument errors.
pub const USAGE: &str = "Usage: bubblebeam [--config PATH] [--no-grab]\n       bubblebeam --list [--config PATH]\n       bubblebeam --help | --version\n\nDefault: grab the matched controller and forward its events to a\nvirtual device named \"Bubble Beam Virtual Controller\" (vendor/product 0).\n--no-grab  forward without grabbing the real device\n--list     print candidate controllers (name, vid:pid, path; no serials)";

/// What the program should do.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Run the forwarding proxy.
    Run,
    /// List candidate controllers.
    List,
    /// Print usage.
    Help,
    /// Print the version.
    Version,
}

/// Parsed command-line arguments.
#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    /// Selected action.
    pub action: Action,
    /// Optional config file path.
    pub config: Option<PathBuf>,
    /// Whether to grab the real device (default true).
    pub grab: bool,
}

/// Parses arguments (without the program name). Unknown flags are an error.
pub fn parse_args<I: IntoIterator<Item = String>>(argv: I) -> Result<Args, String> {
    let mut a = Args {
        action: Action::Run,
        config: None,
        grab: true,
    };
    let mut it = argv.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--help" => a.action = Action::Help,
            "--version" => a.action = Action::Version,
            "--list" => a.action = Action::List,
            "--no-grab" => a.grab = false,
            "--config" => a.config = Some(PathBuf::from(it.next().ok_or("--config needs a path")?)),
            _ if arg.starts_with("--config=") => {
                a.config = Some(PathBuf::from(arg.trim_start_matches("--config=")))
            }
            _ => return Err(format!("unknown argument: {arg}")),
        }
    }
    Ok(a)
}

/// One device to match: VID/PID plus an optional serial (device uniq).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceEntry {
    /// USB vendor id.
    pub vid: u16,
    /// USB product id.
    pub pid: u16,
    /// Optional serial that must equal the device uniq.
    pub serial: Option<String>,
}

#[derive(Deserialize)]
struct RawConfig {
    device: Vec<RawEntry>,
}
#[derive(Deserialize)]
struct RawEntry {
    vid: String,
    pid: String,
    serial: Option<String>,
}

/// Parses a hex string such as `"054c"` or `"0x054c"` into a `u16`.
pub fn parse_hex(s: &str) -> Result<u16, String> {
    u16::from_str_radix(s.strip_prefix("0x").unwrap_or(s), 16)
        .map_err(|e| format!("bad hex value {s:?}: {e}"))
}

/// Parses config TOML text. `vid`/`pid` are hex strings; `serial` is optional.
pub fn parse_config_str(text: &str) -> Result<Vec<DeviceEntry>, String> {
    let raw: RawConfig = toml::from_str(text).map_err(|e| format!("invalid config: {e}"))?;
    raw.device
        .into_iter()
        .map(|d| {
            Ok(DeviceEntry {
                vid: parse_hex(&d.vid)?,
                pid: parse_hex(&d.pid)?,
                serial: d.serial,
            })
        })
        .collect()
}

/// Loads and parses a config file from disk.
pub fn load_config(path: &std::path::Path) -> Result<Vec<DeviceEntry>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read config {}: {e}", path.display()))?;
    parse_config_str(&text)
}

/// Built-in defaults used without a config: DualShock 4 v1 and v2, no serial.
pub fn default_entries() -> Vec<DeviceEntry> {
    vec![
        DeviceEntry {
            vid: 0x054c,
            pid: 0x05c4,
            serial: None,
        },
        DeviceEntry {
            vid: 0x054c,
            pid: 0x09cc,
            serial: None,
        },
    ]
}

/// Resolves the entries for a run: config file when given, else defaults.
pub fn entries_for(args: &Args) -> Result<Vec<DeviceEntry>, String> {
    match &args.config {
        Some(p) => load_config(p),
        None => Ok(default_entries()),
    }
}

/// Pure description of one enumerated device, used for matching/selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateInfo {
    /// Device name.
    pub name: String,
    /// USB vendor id.
    pub vid: u16,
    /// USB product id.
    pub pid: u16,
    /// Device uniq, if any. Never printed by `--list`.
    pub uniq: Option<String>,
    /// Event node path.
    pub path: PathBuf,
    /// True when supported keys include gamepad buttons and absolute axes exist.
    pub is_main: bool,
}

/// Returns true when a device looks like a main gamepad node: it has a
/// gamepad button (BTN_SOUTH) and at least one absolute axis.
pub fn compute_is_main(has_btn_south: bool, has_abs: bool) -> bool {
    has_btn_south && has_abs
}

/// Returns true when the candidate matches the entry on VID/PID and, when a
/// serial is set, on uniq.
pub fn matches_entry(c: &CandidateInfo, e: &DeviceEntry) -> bool {
    c.vid == e.vid && c.pid == e.pid && e.serial.as_ref().is_none_or(|s| c.uniq.as_ref() == Some(s))
}

/// Selects exactly one candidate index. Main gamepad nodes are preferred so
/// extra touchpad/motion nodes of the same pad do not count as ambiguous.
/// Fails closed: zero matches or more than one remaining candidate is an error.
pub fn select_index(cands: &[CandidateInfo], entries: &[DeviceEntry]) -> Result<usize, String> {
    let matched: Vec<usize> = (0..cands.len())
        .filter(|&i| entries.iter().any(|e| matches_entry(&cands[i], e)))
        .collect();
    let mains: Vec<usize> = matched
        .iter()
        .copied()
        .filter(|&i| cands[i].is_main)
        .collect();
    let pool = if mains.is_empty() { &matched } else { &mains };
    match pool.len() {
        1 => Ok(pool[0]),
        0 => Err("no matching controller found".into()),
        n => Err(format!(
            "ambiguous: {n} matching controllers; refusing to guess"
        )),
    }
}

/// Formats a candidate for `--list`. Serials are never included.
pub fn format_candidate(c: &CandidateInfo) -> String {
    format!(
        "{} {:04x}:{:04x} {}",
        c.name,
        c.vid,
        c.pid,
        c.path.display()
    )
}

/// Drops force-feedback events (not forwarded in v1) and synchronization
/// events (the virtual device appends SYN_REPORT itself on emit).
pub fn filter_events(events: &[InputEvent]) -> Vec<InputEvent> {
    events
        .iter()
        .copied()
        .filter(|e| {
            e.event_type() != EventType::FORCEFEEDBACK
                && e.event_type() != EventType::SYNCHRONIZATION
        })
        .collect()
}

/// A source of input event batches.
pub trait Source {
    /// Returns the next batch of events. An error or an empty batch ends the pump.
    fn next_batch(&mut self) -> io::Result<Vec<InputEvent>>;
}

/// A sink for input event batches.
pub trait Sink {
    /// Emits one batch of events.
    fn emit(&mut self, events: &[InputEvent]) -> io::Result<()>;
}

/// Forwards filtered batches from source to sink. Any source read error (for
/// example a disconnect) ends the pump with `Ok` and is logged; sink errors
/// are propagated.
pub fn pump(src: &mut dyn Source, sink: &mut dyn Sink) -> io::Result<()> {
    loop {
        match src.next_batch() {
            Ok(batch) if batch.is_empty() => return Ok(()),
            Ok(batch) => {
                let kept = filter_events(&batch);
                if !kept.is_empty() {
                    sink.emit(&kept)?;
                }
            }
            Err(e) => {
                eprintln!("source ended: {e}");
                return Ok(());
            }
        }
    }
}

/// Capability descriptor cloned from a source device (identity excluded).
#[derive(Debug, Default)]
pub struct CapsDesc {
    /// Supported key codes.
    pub keys: Vec<KeyCode>,
    /// Absolute axes with their abs info.
    pub abs: Vec<(AbsoluteAxisCode, AbsInfo)>,
    /// Supported relative axes.
    pub rel: Vec<RelativeAxisCode>,
    /// Supported switches.
    pub sw: Vec<SwitchCode>,
    /// Supported misc codes.
    pub msc: Vec<MiscCode>,
    /// Device properties.
    pub props: Vec<PropType>,
}

/// Converts one absolute-axis descriptor into a uinput setup value.
pub fn abs_setup_of(axis: &(AbsoluteAxisCode, AbsInfo)) -> UinputAbsSetup {
    UinputAbsSetup::new(axis.0, axis.1)
}

/// The virtual device identity: vendor/product/version 0 on the virtual bus.
pub fn virtual_id() -> InputId {
    InputId::new(BusType::BUS_VIRTUAL, 0, 0, 0)
}

/// Builds the pure candidate description for an enumerated device.
pub fn candidate_info(path: PathBuf, dev: &Device) -> CandidateInfo {
    let id = dev.input_id();
    let has_btn = dev
        .supported_keys()
        .is_some_and(|k| k.contains(KeyCode::BTN_SOUTH));
    let has_abs = dev
        .supported_absolute_axes()
        .is_some_and(|a| a.iter().next().is_some());
    CandidateInfo {
        name: dev.name().unwrap_or("").to_string(),
        vid: id.vendor(),
        pid: id.product(),
        uniq: dev.unique_name().map(str::to_string),
        path,
        is_main: compute_is_main(has_btn, has_abs),
    }
}

/// Clones the capabilities of a device into a descriptor.
pub fn caps_from_device(dev: &Device) -> io::Result<CapsDesc> {
    Ok(CapsDesc {
        keys: dev
            .supported_keys()
            .map(|s| s.iter().collect())
            .unwrap_or_default(),
        abs: dev.get_absinfo()?.collect(),
        rel: dev
            .supported_relative_axes()
            .map(|s| s.iter().collect())
            .unwrap_or_default(),
        sw: dev
            .supported_switches()
            .map(|s| s.iter().collect())
            .unwrap_or_default(),
        msc: dev
            .misc_properties()
            .map(|s| s.iter().collect())
            .unwrap_or_default(),
        props: dev.properties().iter().collect(),
    })
}

/// Creates the virtual device from a capability descriptor.
pub fn build_virtual(caps: &CapsDesc) -> io::Result<VirtualDevice> {
    let mut b = VirtualDevice::builder()?
        .name(VIRTUAL_NAME)
        .input_id(virtual_id());
    if !caps.keys.is_empty() {
        b = b.with_keys(&caps.keys.iter().copied().collect::<AttributeSet<KeyCode>>())?;
    }
    for axis in &caps.abs {
        b = b.with_absolute_axis(&abs_setup_of(axis))?;
    }
    if !caps.rel.is_empty() {
        b = b.with_relative_axes(
            &caps
                .rel
                .iter()
                .copied()
                .collect::<AttributeSet<RelativeAxisCode>>(),
        )?;
    }
    if !caps.sw.is_empty() {
        b = b.with_switches(
            &caps
                .sw
                .iter()
                .copied()
                .collect::<AttributeSet<SwitchCode>>(),
        )?;
    }
    if !caps.msc.is_empty() {
        b = b.with_msc(&caps.msc.iter().copied().collect::<AttributeSet<MiscCode>>())?;
    }
    if !caps.props.is_empty() {
        b = b.with_properties(
            &caps
                .props
                .iter()
                .copied()
                .collect::<AttributeSet<PropType>>(),
        )?;
    }
    b.build()
}

/// `Source` backed by a real evdev device.
pub struct EvdevSource {
    dev: Device,
}
impl Source for EvdevSource {
    /// Fetches the next event batch from the real device.
    fn next_batch(&mut self) -> io::Result<Vec<InputEvent>> {
        Ok(self.dev.fetch_events()?.collect())
    }
}

/// `Sink` backed by the virtual uinput device.
pub struct UinputSink {
    dev: VirtualDevice,
}
impl Sink for UinputSink {
    /// Emits a batch to the virtual device (it appends SYN_REPORT itself).
    fn emit(&mut self, events: &[InputEvent]) -> io::Result<()> {
        self.dev.emit(events)
    }
}

/// Enumerates all evdev devices as (path, device) pairs.
pub fn discover() -> Vec<(PathBuf, Device)> {
    evdev::enumerate().collect()
}

/// Implements `--list`: prints every matching candidate, never serials.
pub fn list_candidates(args: &Args) -> i32 {
    let entries = match entries_for(args) {
        Ok(e) => e,
        Err(e) => return fail(&e),
    };
    for (path, dev) in discover() {
        let info = candidate_info(path, &dev);
        if entries.iter().any(|e| matches_entry(&info, e)) {
            println!("{}", format_candidate(&info));
        }
    }
    0
}

/// Implements the proxy: select one device, build the virtual device, grab
/// unless disabled, then pump until the source ends.
pub fn proxy(args: &Args) -> i32 {
    let entries = match entries_for(args) {
        Ok(e) => e,
        Err(e) => return fail(&e),
    };
    let mut devices = discover();
    let infos: Vec<CandidateInfo> = devices
        .iter()
        .map(|(p, d)| candidate_info(p.clone(), d))
        .collect();
    let idx = match select_index(&infos, &entries) {
        Ok(i) => i,
        Err(e) => return fail(&e),
    };
    let (_, mut dev) = devices.swap_remove(idx);
    let caps = match caps_from_device(&dev) {
        Ok(c) => c,
        Err(e) => return fail(&e.to_string()),
    };
    let virt = match build_virtual(&caps) {
        Ok(v) => v,
        Err(e) => return fail(&e.to_string()),
    };
    if args.grab {
        if let Err(e) = dev.grab() {
            return fail(&e.to_string());
        }
    }
    println!("forwarding {} -> {VIRTUAL_NAME}", infos[idx].path.display());
    match pump(&mut EvdevSource { dev }, &mut UinputSink { dev: virt }) {
        Ok(()) => 0,
        Err(e) => fail(&e.to_string()),
    }
}

/// Prints an error to stderr and returns exit code 1.
pub fn fail(msg: &str) -> i32 {
    eprintln!("error: {msg}");
    1
}

/// Program entry: parses arguments and dispatches. Returns the exit code:
/// 0 on success or clean disconnect, 1 on runtime errors, 2 on bad arguments.
pub fn run_cli(argv: Vec<String>) -> i32 {
    let args = match parse_args(argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}\n{USAGE}");
            return 2;
        }
    };
    match args.action {
        Action::Help => println!("{USAGE}"),
        Action::Version => println!("bubblebeam {}", env!("CARGO_PKG_VERSION")),
        Action::List => return list_candidates(&args),
        Action::Run => return proxy(&args),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use evdev::{FFEffectCode, FFEvent, KeyEvent, SynchronizationCode, SynchronizationEvent};
    use std::collections::VecDeque;

    fn cand(name: &str, uniq: Option<&str>, is_main: bool) -> CandidateInfo {
        CandidateInfo {
            name: name.into(),
            vid: 0x054c,
            pid: 0x09cc,
            uniq: uniq.map(str::to_string),
            path: PathBuf::from("/dev/input/event0"),
            is_main,
        }
    }

    #[test]
    fn config_and_selection() {
        let e = parse_config_str(
            "[[device]]\nvid=\"054c\"\npid=\"09cc\"\n[[device]]\nvid=\"0x054c\"\npid=\"05c4\"\nserial=\"00:00:00:00:00:00\"\n",
        )
        .unwrap();
        assert_eq!(
            e[0],
            DeviceEntry {
                vid: 0x054c,
                pid: 0x09cc,
                serial: None
            }
        );
        assert_eq!(e[1].serial.as_deref(), Some("00:00:00:00:00:00"));
        assert!(parse_config_str("not = [toml").is_err());
        assert!(parse_config_str("[[device]]\nvid=\"zz\"\npid=\"09cc\"\n").is_err());
        assert_eq!(default_entries().len(), 2);
        assert!(load_config(std::path::Path::new("/nonexistent/bb.toml")).is_err());
        let tmp = std::env::temp_dir().join("bubblebeam-test-config.toml");
        std::fs::write(&tmp, "[[device]]\nvid=\"054c\"\npid=\"09cc\"\n").unwrap();
        assert_eq!(load_config(&tmp).unwrap().len(), 1);
        std::fs::remove_file(&tmp).unwrap();
        let plain = Args {
            action: Action::Run,
            config: None,
            grab: true,
        };
        assert_eq!(entries_for(&plain).unwrap(), default_entries());
        let bad = Args {
            config: Some(PathBuf::from("/nonexistent/bb.toml")),
            ..Args {
                action: Action::Run,
                config: None,
                grab: true,
            }
        };
        assert!(entries_for(&bad).is_err());
        assert!(
            compute_is_main(true, true)
                && !compute_is_main(true, false)
                && !compute_is_main(false, true)
        );
        let serial_entry = DeviceEntry {
            vid: 0x054c,
            pid: 0x09cc,
            serial: Some("s1".into()),
        };
        assert!(matches_entry(&cand("a", Some("s1"), true), &serial_entry));
        assert!(!matches_entry(&cand("a", Some("s2"), true), &serial_entry));
        assert!(!matches_entry(&cand("a", None, true), &serial_entry));
        let nodes = vec![
            cand("touchpad", Some("s1"), false),
            cand("main", Some("s1"), true),
            cand("motion", Some("s1"), false),
        ];
        assert_eq!(
            select_index(&nodes, std::slice::from_ref(&serial_entry)).unwrap(),
            1
        );
        assert_eq!(
            select_index(&[cand("only", None, false)], &default_entries()).unwrap(),
            0
        );
        assert!(select_index(
            &[cand("a", None, true), cand("b", None, true)],
            &default_entries()
        )
        .is_err());
        assert!(select_index(&[], &default_entries()).is_err());
        assert!(select_index(&[cand("a", Some("x"), true)], &[serial_entry]).is_err());
    }

    struct FakeSource(VecDeque<io::Result<Vec<InputEvent>>>);
    impl Source for FakeSource {
        fn next_batch(&mut self) -> io::Result<Vec<InputEvent>> {
            self.0.pop_front().unwrap_or_else(|| Ok(vec![]))
        }
    }
    #[derive(Default)]
    struct FakeSink {
        got: Vec<InputEvent>,
        fail: bool,
    }
    impl Sink for FakeSink {
        fn emit(&mut self, events: &[InputEvent]) -> io::Result<()> {
            if self.fail {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "sink gone"));
            }
            self.got.extend_from_slice(events);
            Ok(())
        }
    }

    #[test]
    fn filter_and_pump() {
        let key = *KeyEvent::new(KeyCode::BTN_SOUTH, 1);
        let syn = *SynchronizationEvent::new(SynchronizationCode::SYN_REPORT, 0);
        let ff = *FFEvent::new(FFEffectCode::FF_RUMBLE, 1);
        assert_eq!(filter_events(&[key, syn, ff]), vec![key]);
        let mut src = FakeSource(VecDeque::from(vec![
            Ok(vec![key, syn, ff]),
            Ok(vec![syn]),
            Err(io::Error::new(io::ErrorKind::NotFound, "removed")),
        ]));
        let mut sink = FakeSink::default();
        assert!(pump(&mut src, &mut sink).is_ok());
        assert_eq!(sink.got, vec![key]);
        let mut empty = FakeSource(VecDeque::from(vec![Ok(vec![])]));
        assert!(pump(&mut empty, &mut FakeSink::default()).is_ok());
        let mut src2 = FakeSource(VecDeque::from(vec![Ok(vec![key])]));
        assert!(pump(
            &mut src2,
            &mut FakeSink {
                fail: true,
                ..Default::default()
            }
        )
        .is_err());
    }

    #[test]
    fn caps_and_format() {
        let info = AbsInfo::new(7, -10, 10, 1, 2, 3);
        let setup = abs_setup_of(&(AbsoluteAxisCode::ABS_X, info));
        assert_eq!(setup.code(), AbsoluteAxisCode::ABS_X.0);
        assert_eq!(
            (
                setup.absinfo().value(),
                setup.absinfo().minimum(),
                setup.absinfo().maximum(),
                setup.absinfo().fuzz(),
                setup.absinfo().flat(),
                setup.absinfo().resolution()
            ),
            (7, -10, 10, 1, 2, 3)
        );
        assert_eq!((virtual_id().vendor(), virtual_id().product()), (0, 0));
        assert_eq!(VIRTUAL_NAME, "Bubble Beam Virtual Controller");
        let text = format_candidate(&cand("Wireless Controller", Some("secret-serial"), true));
        assert!(text.contains("054c:09cc") && !text.contains("secret-serial"));
        assert_eq!(CapsDesc::default().abs.len(), 0);
    }

    #[test]
    fn args_and_cli() {
        let p = |v: &[&str]| parse_args(v.iter().map(|s| s.to_string()));
        assert_eq!(
            p(&[]).unwrap(),
            Args {
                action: Action::Run,
                config: None,
                grab: true
            }
        );
        assert_eq!(p(&["--help"]).unwrap().action, Action::Help);
        assert_eq!(p(&["--version"]).unwrap().action, Action::Version);
        assert_eq!(p(&["--list"]).unwrap().action, Action::List);
        assert!(!p(&["--no-grab"]).unwrap().grab);
        assert_eq!(
            p(&["--config", "x.toml"]).unwrap().config,
            Some(PathBuf::from("x.toml"))
        );
        assert_eq!(
            p(&["--config=y.toml"]).unwrap().config,
            Some(PathBuf::from("y.toml"))
        );
        assert!(p(&["--nope"]).is_err() && p(&["--config"]).is_err());
        let c = |v: &[&str]| run_cli(v.iter().map(|s| s.to_string()).collect());
        assert_eq!(
            (c(&["--help"]), c(&["--version"]), c(&["--nope"])),
            (0, 0, 2)
        );
        assert_eq!(c(&["--list", "--config", "/nonexistent/bb.toml"]), 1);
        assert_eq!(c(&["--config", "/nonexistent/bb.toml"]), 1);
        assert_eq!(c(&["--list"]), 0);
        assert_eq!(fail("x"), 1);
    }
}
