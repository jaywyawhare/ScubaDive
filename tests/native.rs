use scubadive::{
    action::{Action, Point},
    desktop::{Desktop, NativeDesktop},
    screen::Detail,
};

#[test]
#[ignore = "moves the real pointer for a moment, then puts it back"]
fn pointer_lands_where_the_screenshot_says() {
    let mut desktop = NativeDesktop::new(None, Detail::Standard, false).unwrap();
    let before = desktop.pointer().unwrap().unwrap();
    let shot = desktop.look().unwrap();
    let (w, h) = shot.size();
    let to = shot.to_desktop(Point {
        x: f64::from(w) / 2.0,
        y: f64::from(h) / 2.0,
    });
    desktop.perform(&Action::MovePointer { to }).unwrap();
    let after = desktop.pointer().unwrap().unwrap();
    desktop
        .perform(&Action::MovePointer { to: before })
        .unwrap();
    assert!((after.x - to.x).abs() <= 1.0 && (after.y - to.y).abs() <= 1.0);
}

#[test]
#[ignore = "shows the overlay for three seconds"]
fn overlay_appears_without_taking_focus_or_showing_in_screenshots() {
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Command, Stdio},
        thread::sleep,
        time::Duration,
    };
    let mut desktop = NativeDesktop::new(None, Detail::Standard, false).unwrap();
    let area = scubadive::desktop::monitor_area(None).unwrap();
    let before = desktop.focus();
    let mut child = Command::new(env!("CARGO_BIN_EXE_scubadive"))
        .arg("overlay")
        .arg(format!(
            "[{},{},{},{}]",
            area.x, area.y, area.width, area.height
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let (x, y) = (area.x + area.width / 2.0 - 150.0, area.y + 200.0);
    writeln!(
        stdin,
        r#"{{"number":1,"status":"Testing the overlay","mark":[{x},{y},300,60],"away":false}}"#
    )
    .unwrap();
    assert_eq!(lines.next().unwrap().unwrap(), "1");
    sleep(Duration::from_millis(1500));
    let during = desktop.look().unwrap();
    if let Ok(file) = std::env::var("SCUBADIVE_TEST_SHOT") {
        std::fs::write(file, during.jpeg().unwrap()).unwrap();
    }
    assert_eq!(desktop.focus(), before, "the overlay took focus");
    let edge = during.from_desktop(Point {
        x: x + 150.0,
        y: y - 4.5,
    });
    let image = image::load_from_memory(&during.jpeg().unwrap()).unwrap();
    let [r, g, b] = image.to_rgb8().get_pixel(edge.x as u32, edge.y as u32).0;
    let visible = r > 200 && (90..160).contains(&g) && b < 90;
    let hidden = cfg!(any(target_os = "macos", target_os = "windows"));
    assert_eq!(visible, !hidden, "pixel is {r} {g} {b}");
    drop(stdin);
    sleep(Duration::from_millis(1000));
    assert!(
        child.try_wait().unwrap().is_some(),
        "it outlived its parent"
    );
}

#[test]
#[ignore = "shares a page on your tailnet for a moment"]
fn the_phone_page_is_reached_through_tailscale() {
    let view = std::sync::Arc::new(std::sync::Mutex::new(
        serde_json::json!({"status": "ready"}),
    ));
    let phone = scubadive::phone::Phone::start(view, |_| {}).unwrap();
    let (page, secret) = phone.url.split_once("/#").unwrap();
    let get = |path: &str, secret: &str| {
        let request =
            ureq::get(format!("{page}{path}")).header("authorization", format!("Bearer {secret}"));
        request
            .config()
            .http_status_as_error(false)
            .build()
            .call()
            .unwrap()
            .status()
            .as_u16()
    };
    assert_eq!(get("/state", secret), 200);
    assert_eq!(get("/state", "wrong"), 401);
    drop(phone);
    let status = std::process::Command::new("tailscale")
        .args(["serve", "status"])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&status.stdout).contains(":8443"));
}
