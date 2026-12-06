use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::budget::{private_dir, write_new_private_file};

const DAEMON_TIMEOUT: Duration = Duration::from_millis(200);

#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    File(PathBuf),
    Usb(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Device {
    pub target: Target,
    pub brightness: u8,
}

pub fn band(pct: f64) -> &'static str {
    match pct {
        p if p >= 85.0 => "#FF0000",
        p if p >= 70.0 => "#FF6A00",
        p if p >= 50.0 => "#FFD000",
        _ => "#00FF66",
    }
}

pub fn program(state: &str, meters: &[&str], brightness: u8) -> String {
    let (on, off) = match state {
        "Working" => ("#00E5FF", "#000000"),
        "Ask" => ("#FF3A00", "#000000"),
        "Done" => ("#00FF66", "#00FF66"),
        _ => ("#002020", "#000000"),
    };
    let mut lines = vec![format!("brightness {brightness}")];
    let mut led0 = [on, off].into_iter().cycle();
    let mut push = |color: &str, ms: u32| {
        lines.push(format!(
            "0:{} 1:{color} {ms}ms ease",
            led0.next().unwrap_or(on)
        ));
    };
    for color in meters {
        for _ in 0..4 {
            push(color, 400);
        }
        push("#000000", 200);
    }
    push("#000000", 400);
    push("#000000", 400);
    lines.push("repeat".into());
    lines.join("\n") + "\n"
}

pub fn agent_state(log_tail: &str) -> Option<&'static str> {
    log_tail
        .lines()
        .rev()
        .find_map(|line| match line.rsplit_once(" state=") {
            Some((_, "Idle")) => Some("Idle"),
            Some((_, "Working")) => Some("Working"),
            Some((_, "Ask")) => Some("Ask"),
            Some((_, "Done")) => Some("Done"),
            _ => None,
        })
}

fn last_agent_state(log: &Path) -> &'static str {
    let len = std::fs::metadata(log).map(|m| m.len()).unwrap_or(0);
    let mut n = 64 * 1024;
    loop {
        if let Some(state) = agent_state(&tail_bytes(log, n)) {
            return state;
        }
        if n >= len {
            return "Idle";
        }
        n *= 4;
    }
}

pub fn sync(payload: &Value, home: &str) -> Option<()> {
    let home = Path::new(home);
    let settings = home.join(".config/sidepulse/agent-monitor/settings.json");
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(settings).ok()?).ok()?;
    let devices = custom_devices(&settings, Path::exists);
    if devices.is_empty() {
        return None;
    }
    let meters: Vec<&str> = ["/rate_limits/five_hour", "/rate_limits/seven_day"]
        .iter()
        .map(|p| {
            payload
                .pointer(&format!("{p}/used_percentage"))
                .and_then(Value::as_f64)
                .map_or("#000000", band)
        })
        .collect();
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".local/state"));
    let agent_monitor = state_home.join("sidepulse/agent-monitor");
    let state = last_agent_state(&agent_monitor.join("status-bar.out.log"));
    let socket = agent_monitor.join("program-status.sock");
    let sent = state_home.join("nx/sidepulse-led");
    for device in devices {
        let text = program(state, &meters, device.brightness);
        match device.target {
            Target::File(target) => {
                if std::fs::read_to_string(&target).ok().as_deref() != Some(&text) {
                    let _ = std::fs::write(&target, text);
                }
            }
            Target::Usb(serial) => {
                let _ = send_usb(&socket, &sent, &serial, &text);
            }
        }
    }
    Some(())
}

pub fn custom_devices(settings: &Value, exists: impl Fn(&Path) -> bool) -> Vec<Device> {
    let mut devices: Vec<Device> = Vec::new();
    let entries = settings.get("devices").and_then(Value::as_array);
    for d in entries.into_iter().flatten() {
        if d.get("led_display").and_then(Value::as_str) != Some("custom") {
            continue;
        }
        let brightness = d
            .get("brightness")
            .and_then(Value::as_u64)
            .unwrap_or(255)
            .min(255) as u8;
        let file = d
            .get("path")
            .and_then(Value::as_str)
            .map(|p| Path::new(p).join("LEDS.LED"))
            .filter(|p| exists(p));
        let serial = d
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| id.strip_prefix("sidepulse:"))
            .filter(|s| valid_serial(s));
        let target = match (file, serial) {
            (Some(file), _) => Target::File(file),
            (None, Some(serial)) => Target::Usb(serial.to_owned()),
            (None, None) => continue,
        };
        if devices.iter().all(|seen| seen.target != target) {
            devices.push(Device { target, brightness });
        }
    }
    devices
}

fn valid_serial(serial: &str) -> bool {
    !serial.is_empty()
        && serial.len() <= 32
        && serial
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub fn send_usb(socket: &Path, sent_dir: &Path, serial: &str, program: &str) -> Option<()> {
    let sent = sent_dir.join(serial);
    if std::fs::read_to_string(&sent).ok().as_deref() == Some(program) {
        return Some(());
    }
    let info = daemon(socket, &json!({"v": 1, "type": "get_state"}))?;
    let id = format!("sidepulse:{serial}");
    let target = info
        .get("devices")?
        .as_array()?
        .iter()
        .find(|d| d.get("device_id").and_then(Value::as_str) == Some(&id))?
        .get("target")?
        .as_str()?
        .to_owned();
    daemon(
        socket,
        &json!({"v": 1, "type": "write_led", "program": program, "target": target, "hold_seconds": 0}),
    )?;
    private_dir(sent_dir)?;
    let tmp = sent_dir.join(format!(".{serial}.{}", std::process::id()));
    let written = write_new_private_file(&tmp, program).and_then(|()| std::fs::rename(&tmp, &sent));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    Some(())
}

fn daemon(socket: &Path, command: &Value) -> Option<Value> {
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(DAEMON_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(DAEMON_TIMEOUT)).ok()?;
    stream.write_all(command.to_string().as_bytes()).ok()?;
    stream.shutdown(std::net::Shutdown::Write).ok()?;
    let mut reply = Vec::new();
    stream.take(1024 * 1024).read_to_end(&mut reply).ok()?;
    let reply: Value = serde_json::from_slice(&reply).ok()?;
    (reply.get("ok") == Some(&Value::Bool(true))).then_some(reply)
}

fn tail_bytes(path: &Path, n: u64) -> String {
    use std::io::{Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(len.saturating_sub(n)));
    let mut buf = Vec::new();
    let _ = file.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}
