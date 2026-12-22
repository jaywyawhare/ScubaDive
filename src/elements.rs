use crate::{
    action::{Coordinates, Point},
    approval::clean,
    screen::{Area, Shot},
};
use std::{collections::HashSet, time::Duration};
use xa11y::{App, AppExt, CaptureOptions, CapturedNode, Role};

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
    pub dialog: String,
}

impl Element {
    /// Describes the control; its name is untrusted.
    /// @return `String` - role and name
    pub fn label(&self) -> String {
        let role = self.role.replace('_', " ");
        match self.name.trim() {
            "" => format!("unnamed {role}"),
            name => format!("{role} \"{}\"", clean(name, 80)),
        }
    }

    /// Adds the dialog's text to a button that could carry it out.
    /// @return `String` - the label, with the dialog if it matters
    pub fn in_context(&self) -> String {
        const WAYS_OUT: [&str; 6] = ["cancel", "no", "close", "back", "don't", "keep"];
        let name = self.name.to_lowercase().replace('’', "'");
        let first = name.split_whitespace().next().unwrap_or_default();
        if self.dialog.is_empty() || self.role != "button" || WAYS_OUT.contains(&first) {
            return self.label();
        }
        format!("{} in the dialog \"{}\"", self.label(), self.dialog)
    }

    /// Returns the middle of the control.
    /// @return `Point` - OS coordinates
    pub fn center(&self) -> Point {
        Point {
            x: self.area.x + self.area.width / 2.0,
            y: self.area.y + self.area.height / 2.0,
        }
    }

    /// Compares role, name and place, not value.
    /// @param other `&Element` - control to compare
    /// @return `bool` - true if they match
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
/// @param elements `impl IntoIterator<Item = &'a Element>` - controls to search
/// @param p `Point` - OS coordinates
/// @return `Option<&'a Element>` - the control
pub fn at<'a>(elements: impl IntoIterator<Item = &'a Element>, p: Point) -> Option<&'a Element> {
    elements
        .into_iter()
        .filter(|e| e.area.contains(p))
        .min_by(|a, b| a.area.size().total_cmp(&b.area.size()))
}

/// Writes the numbered list for the model.
/// @param elements `&[Element]` - the controls
/// @param shot `&Shot` - screenshot the positions refer to
/// @param coordinates `Coordinates` - how the model gives positions
/// @return `String` - the list
pub fn list(elements: &[Element], shot: &Shot, coordinates: Coordinates) -> String {
    if elements.is_empty() {
        return "No controls were reported for the focused app. Use positions.".into();
    }
    let mut out = String::new();
    if let Some(e) = elements.iter().find(|e| !e.dialog.is_empty()) {
        out.push_str(&format!("A dialog is open: \"{}\"\n\n", e.dialog));
    }
    out.push_str("Controls in the focused app, for click_element:");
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
    pub last: Vec<(Element, xa11y::Element)>,
}

#[derive(Debug, Clone, Copy)]
pub struct Placement {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
}

impl Reader {
    /// Reads the controls of an app.
    /// @param pid `Option<u32>` - its process, or none for the focused app
    /// @param visible `Area` - area to stay within
    /// @param placement `Option<Placement>` - where its window is
    /// @return `Vec<Element>` - the controls, none without a placement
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
                    dialog: dialog(&capture.nodes, node.parent),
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

/// Joins the texts of the closest dialog around a node.
/// @param nodes `&[CapturedNode]` - everything in the app
/// @param at `Option<usize>` - place of the node's parent
/// @return `String` - the texts, empty outside a dialog
fn dialog(nodes: &[CapturedNode], mut at: Option<usize>) -> String {
    let around = loop {
        match at.and_then(|i| nodes.get(i)) {
            Some(n) if matches!(n.element.role, Role::Dialog | Role::Alert) => break n,
            Some(n) => at = n.parent,
            None => return String::new(),
        }
    };
    let inside = nodes[around.index + 1..]
        .iter()
        .take_while(|n| n.depth > around.depth)
        .filter(|n| matches!(n.element.role, Role::StaticText | Role::Heading));
    let texts = std::iter::once(around)
        .chain(inside)
        .filter_map(|n| n.element.name.as_ref().or(n.element.value.as_ref()));
    let texts: Vec<_> = texts.map(|t| t.trim()).filter(|t| !t.is_empty()).collect();
    clean(&texts.join(" "), 300)
}

/// Names the focused app through the accessibility API.
/// @return `Option<String>` - its name and process
pub fn focused_app() -> Option<String> {
    let app = App::foreground(Duration::ZERO).ok()?;
    Some(format!("{} ({})", app.name, app.pid.unwrap_or_default()))
}

/// Tells whether a role is worth listing without a name.
/// @param role `Role` - the role
/// @return `bool` - true if it is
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
