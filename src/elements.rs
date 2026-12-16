use crate::{
    action::{Coordinates, Point},
    approval::clean,
    screen::{Area, Shot},
};
use std::{collections::HashSet, time::Duration};
use xa11y::{App, AppExt, CaptureOptions, Role};

const READ_TIME: Duration = Duration::from_millis(1500);
const MAX_READ: usize = 3000;
const MAX_LISTED: usize = 150;

#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub role: String,
    pub name: String,
    pub value: String,
    pub area: Area,
    pub focused: bool,
    pub password: bool,
}

impl Element {
    /// Describes the control; its name is untrusted.
    pub fn label(&self) -> String {
        let role = self.role.replace('_', " ");
        match self.name.trim() {
            "" => format!("unnamed {role}"),
            name => format!("{role} \"{}\"", clean(name, 80)),
        }
    }

    pub fn center(&self) -> Point {
        Point {
            x: self.area.x + self.area.width / 2.0,
            y: self.area.y + self.area.height / 2.0,
        }
    }

    /// Compares role, name and place, not value.
    pub fn same_target(&self, other: &Element) -> bool {
        let close = |a: f64, b: f64| (a - b).abs() <= 3.0;
        self.role == other.role
            && self.name == other.name
            && close(self.area.x, other.area.x)
            && close(self.area.y, other.area.y)
            && close(self.area.width, other.area.width)
            && close(self.area.height, other.area.height)
    }
}

/// Returns the smallest control at a point.
pub fn at<'a>(elements: impl IntoIterator<Item = &'a Element>, p: Point) -> Option<&'a Element> {
    elements
        .into_iter()
        .filter(|e| e.area.contains(p))
        .min_by(|a, b| a.area.size().total_cmp(&b.area.size()))
}

/// Writes the numbered list for the model.
pub fn list(elements: &[Element], shot: &Shot, coordinates: Coordinates) -> String {
    if elements.is_empty() {
        return "No controls were reported for the focused app. Use positions.".into();
    }
    let mut out = String::from("Controls in the focused app, for click_element:");
    for (id, e) in elements.iter().enumerate() {
        let p = shot.to_model(shot.from_desktop(e.center()), coordinates);
        out.push_str(&format!(
            "\n{id}: {} at ({:.0}, {:.0})",
            e.label(),
            p.x,
            p.y
        ));
        if e.password {
            out.push_str(", password field");
        } else if !e.value.is_empty() {
            out.push_str(&format!(", value \"{}\"", clean(&e.value, 80)));
        }
        if e.focused {
            out.push_str(", focused");
        }
    }
    out
}

#[derive(Default)]
pub struct Reader {
    web_enabled: HashSet<u32>,
    pub password_focused: bool,
    /// The last result, with handles that can be pressed directly.
    pub last: Vec<(Element, xa11y::Element)>,
}

#[derive(Debug, Clone, Copy)]
pub struct Placement {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
}

impl Reader {
    /// Reads the controls of app `pid`; lists none without a placement.
    pub fn read(
        &mut self,
        pid: Option<u32>,
        visible: Area,
        placement: Option<Placement>,
    ) -> Vec<Element> {
        self.password_focused = false;
        self.last.clear();
        let app = match pid {
            Some(pid) => App::by_pid(pid, Duration::ZERO),
            None => App::foreground(Duration::ZERO),
        };
        let Ok(app) = app else {
            return vec![];
        };
        if cfg!(target_os = "macos")
            && let Some(pid) = app.pid
            && self.web_enabled.insert(pid)
        {
            let _ = app.enable_web_accessibility(Duration::from_secs(2));
        }
        let options = CaptureOptions::new().max_nodes(MAX_READ).timeout(READ_TIME);
        let Ok(capture) = app.capture(&options) else {
            return vec![];
        };
        let mut states = capture.nodes.iter().map(|n| &n.element.states);
        self.password_focused = states.any(|s| s.focused && s.password);
        let Some(to) = placement else {
            return vec![];
        };
        self.last = capture
            .nodes
            .iter()
            .filter_map(|node| {
                let e = &node.element;
                let useful = interactive(e.role) || e.actions.iter().any(|a| a == "press");
                let bounds = e
                    .bounds
                    .filter(|_| useful && e.states.visible && e.states.enabled)?;
                let area = Area {
                    x: to.x + f64::from(bounds.x) * to.scale,
                    y: to.y + f64::from(bounds.y) * to.scale,
                    width: f64::from(bounds.width) * to.scale,
                    height: f64::from(bounds.height) * to.scale,
                };
                let name = [&e.name, &e.description, &e.placeholder];
                let name = name.into_iter().flatten().find(|n| !n.trim().is_empty());
                if name.is_none() && !interactive(e.role) {
                    return None;
                }
                let element = Element {
                    role: e.role.to_snake_case().into(),
                    name: name.cloned().unwrap_or_default(),
                    value: match &e.value {
                        Some(v) if !e.states.password && Some(v) != name => v.clone(),
                        _ => String::new(),
                    },
                    area,
                    focused: e.states.focused,
                    password: e.states.password,
                };
                let shown = area.width >= 3.0 && area.height >= 3.0;
                (shown && visible.contains(element.center()))
                    .then_some((element, node.element.clone()))
            })
            .take(MAX_LISTED)
            .collect();
        self.last.iter().map(|(e, _)| e.clone()).collect()
    }
}

/// Names the focused app through the accessibility API.
pub fn focused_app() -> Option<String> {
    let app = App::foreground(Duration::ZERO).ok()?;
    Some(format!("{} ({})", app.name, app.pid.unwrap_or_default()))
}

fn interactive(role: Role) -> bool {
    matches!(
        role,
        Role::Button
            | Role::CheckBox
            | Role::ComboBox
            | Role::Link
            | Role::ListItem
            | Role::MenuItem
            | Role::RadioButton
            | Role::Slider
            | Role::SpinButton
            | Role::Switch
            | Role::Tab
            | Role::TextArea
            | Role::TextField
            | Role::TreeItem
    )
}
