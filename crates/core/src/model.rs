use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Layout, SplitTree};

pub type WindowId = u64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn inset(self, amount: i32) -> Self {
        let amount = amount
            .max(0)
            .min((self.width.min(self.height) - 1).max(0) / 2);
        Self {
            x: self.x + amount,
            y: self.y + amount,
            width: (self.width - amount * 2).max(1),
            height: (self.height - amount * 2).max(1),
        }
    }

    pub fn center(self) -> (i32, i32) {
        (self.x + self.width / 2, self.y + self.height / 2)
    }

    pub fn lerp(self, target: Self, t: f32) -> Self {
        let blend = |a: i32, b: i32| (a as f32 + (b as f32 - a as f32) * t).round() as i32;
        Self {
            x: blend(self.x, target.x),
            y: blend(self.y, target.y),
            width: blend(self.width, target.width).max(1),
            height: blend(self.height, target.height).max(1),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Monitor {
    pub name: String,
    pub bounds: Rect,
    pub work: Rect,
    pub dpi: u32,
    pub primary: bool,
    pub active_workspace: u8,
}

impl Monitor {
    pub fn scale(&self, logical: i32) -> i32 {
        (i64::from(logical) * i64::from(self.dpi) / 96) as i32
    }
}

#[derive(Clone, Debug)]
pub struct ManagedWindow {
    pub id: WindowId,
    pub monitor: String,
    pub workspace: u8,
    pub title: String,
    pub class: String,
    pub process: String,
    pub floating: bool,
    pub fullscreen: bool,
    pub minimized: bool,
    pub float_rect: Rect,
}

#[derive(Clone, Debug)]
pub struct Workspace {
    pub order: Vec<WindowId>,
    pub tree: SplitTree,
    pub layout: Layout,
    pub master_ratio: f32,
    pub last_focus: Option<WindowId>,
}

impl Workspace {
    pub fn new(layout: Layout) -> Self {
        Self {
            order: Vec::new(),
            tree: SplitTree::Empty,
            layout,
            master_ratio: 0.6,
            last_focus: None,
        }
    }
}

#[derive(Default)]
pub struct Desktop {
    pub monitors: Vec<Monitor>,
    pub windows: BTreeMap<WindowId, ManagedWindow>,
    pub workspaces: BTreeMap<(String, u8), Workspace>,
    pub focused: Option<WindowId>,
    pub active_monitor: String,
    pub special_monitor: Option<String>,
}

impl Desktop {
    pub fn workspace_mut(&mut self, monitor: &str, index: u8, layout: Layout) -> &mut Workspace {
        self.workspaces
            .entry((monitor.into(), index))
            .or_insert_with(|| Workspace::new(layout))
    }

    pub fn insert(&mut self, window: ManagedWindow, layout: Layout) {
        self.insert_at(window, layout, None, false);
    }
    pub fn insert_at(
        &mut self,
        window: ManagedWindow,
        layout: Layout,
        pointer: Option<(i32, i32)>,
        smart: bool,
    ) {
        let area = self
            .monitors
            .iter()
            .find(|m| m.name == window.monitor)
            .map(|m| m.work)
            .unwrap_or_default();
        let focused = self.focused;
        let ws = self.workspace_mut(&window.monitor, window.workspace, layout);
        ws.order.push(window.id);
        ws.tree.insert_at(focused, window.id, area, pointer, smart);
        self.windows.insert(window.id, window);
    }

    pub fn remove(&mut self, id: WindowId) {
        if let Some(window) = self.windows.remove(&id) {
            if let Some(ws) = self.workspaces.get_mut(&(window.monitor, window.workspace)) {
                ws.order.retain(|other| *other != id);
                ws.tree.remove(id);
                if ws.last_focus == Some(id) {
                    ws.last_focus = None;
                }
            }
        }
        if self.focused == Some(id) {
            self.focused = None;
        }
    }

    pub fn visible(&self, window: &ManagedWindow) -> bool {
        if window.workspace == 0 {
            return self.special_monitor.as_ref() == Some(&window.monitor);
        }
        self.monitors
            .iter()
            .any(|m| m.name == window.monitor && m.active_workspace == window.workspace)
    }

    pub fn visible_ids(&self, monitor: &str) -> Vec<WindowId> {
        self.windows
            .values()
            .filter(|w| w.monitor == monitor && self.visible(w) && !w.minimized)
            .map(|w| w.id)
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

pub fn neighbor(
    id: WindowId,
    direction: Direction,
    rects: &BTreeMap<WindowId, Rect>,
) -> Option<WindowId> {
    let origin = rects.get(&id)?.center();
    rects
        .iter()
        .filter(|(other, _)| **other != id)
        .filter_map(|(other, rect)| {
            let center = rect.center();
            let dx = i64::from(center.0) - i64::from(origin.0);
            let dy = i64::from(center.1) - i64::from(origin.1);
            let (forward, lateral) = match direction {
                Direction::Left => (-dx, dy),
                Direction::Right => (dx, dy),
                Direction::Up => (-dy, dx),
                Direction::Down => (dy, dx),
            };
            (forward > 0).then_some((
                *other,
                forward
                    .saturating_mul(forward)
                    .saturating_add(lateral.saturating_mul(lateral).saturating_mul(4)),
            ))
        })
        .min_by_key(|(_, score)| *score)
        .map(|(other, _)| other)
}
