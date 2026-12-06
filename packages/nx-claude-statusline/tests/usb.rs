use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use nx_claude_statusline::led::{Device, Target, custom_devices, send_usb};
use serde_json::{Value, json};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nxsl-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fake_daemon(socket: &Path, write_ok: bool) -> mpsc::Receiver<Value> {
    let listener = UnixListener::bind(socket).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut body = Vec::new();
            stream.read_to_end(&mut body).unwrap();
            let command: Value = serde_json::from_slice(&body).unwrap();
            let reply = match command["type"].as_str() {
                Some("get_state") => json!({"ok": true, "snapshot": {}, "devices": [
                    {"device_id": "sidepulse:SPD-000002", "target": "/dev/sidepulse-usb/Dot-000-001"}
                ]}),
                Some("write_led") => json!({"ok": write_ok}),
                _ => json!({"ok": false, "error": "Unsupported message type"}),
            };
            let _ = tx.send(command);
            stream.write_all(reply.to_string().as_bytes()).unwrap();
        }
    });
    rx
}

#[test]
fn custom_devices_pick_a_mounted_file_before_usb_and_skip_other_displays() {
    let settings = json!({"devices": [
        {"id": "sidepulse:SPP-000001", "path": "/Volumes/SidePulse", "led_display": "custom", "brightness": 16},
        {"id": "/Volumes/SidePulse", "path": "/Volumes/SidePulse", "led_display": "custom", "brightness": 255},
        {"id": "sidepulse:SPD-000002", "path": "/dev/sidepulse-usb/Dot-000-001", "led_display": "custom", "brightness": 16},
        {"id": "sidepulse:SPD-000003", "path": "/dev/sidepulse-usb/Dot-000-002", "led_display": "agents"},
        {"id": "sidepulse:../x", "path": "/nowhere", "led_display": "custom"},
        {"id": "virtual:status-bar", "path": "virtual:status-bar", "led_display": "custom"}
    ]});
    let devices = custom_devices(&settings, |p| p == Path::new("/Volumes/SidePulse/LEDS.LED"));
    assert_eq!(
        devices,
        vec![
            Device {
                target: Target::File(PathBuf::from("/Volumes/SidePulse/LEDS.LED")),
                brightness: 16
            },
            Device {
                target: Target::Usb("SPD-000002".into()),
                brightness: 16
            },
        ]
    );
}

#[test]
fn usb_program_goes_to_the_serials_current_selector_once() {
    let dir = scratch("once");
    let socket = dir.join("s.sock");
    let commands = fake_daemon(&socket, true);
    let sent = dir.join("sent");
    assert_eq!(
        send_usb(&socket, &sent, "SPD-000002", "brightness 16\n#00FF00\n"),
        Some(())
    );
    assert_eq!(commands.recv().unwrap()["type"], "get_state");
    let write = commands.recv().unwrap();
    assert_eq!(write["type"], "write_led");
    assert_eq!(write["target"], "/dev/sidepulse-usb/Dot-000-001");
    assert_eq!(write["program"], "brightness 16\n#00FF00\n");
    assert_eq!(write["hold_seconds"], 0);
    assert_eq!(
        send_usb(&socket, &sent, "SPD-000002", "brightness 16\n#00FF00\n"),
        Some(())
    );
    assert!(
        commands
            .recv_timeout(std::time::Duration::from_millis(100))
            .is_err()
    );
}

#[test]
fn usb_program_is_not_cached_when_the_daemon_refuses_it() {
    let dir = scratch("refused");
    let socket = dir.join("s.sock");
    let _commands = fake_daemon(&socket, false);
    let sent = dir.join("sent");
    assert_eq!(send_usb(&socket, &sent, "SPD-000002", "#FF0000\n"), None);
    assert!(!sent.join("SPD-000002").exists());
}

#[test]
fn usb_program_is_a_silent_no_op_without_a_daemon_or_a_known_serial() {
    let dir = scratch("missing");
    assert_eq!(
        send_usb(
            &dir.join("none.sock"),
            &dir.join("sent"),
            "SPD-000002",
            "#FF0000\n"
        ),
        None
    );
    let socket = dir.join("s.sock");
    let _commands = fake_daemon(&socket, true);
    assert_eq!(
        send_usb(&socket, &dir.join("sent"), "SPD-999999", "#FF0000\n"),
        None
    );
}
