use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{Rect, WindowId};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Layout {
    #[default]
    Dwindle,
    MasterStack,
}

#[derive(Clone, Debug, Default)]
pub enum SplitTree {
    #[default]
    Empty,
    Leaf(WindowId),
    Split {
        vertical: bool,
        ratio: f32,
        first: Box<Self>,
        second: Box<Self>,
    },
}

impl SplitTree {
    fn contains(&self, id: WindowId) -> bool {
        match self {
            Self::Empty => false,
            Self::Leaf(other) => id == *other,
            Self::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    pub fn insert(&mut self, focused: Option<WindowId>, id: WindowId, area: Rect) {
        self.insert_at(focused, id, area, None, false);
    }

    pub fn insert_at(
        &mut self,
        focused: Option<WindowId>,
        id: WindowId,
        area: Rect,
        pointer: Option<(i32, i32)>,
        smart: bool,
    ) {
        match self {
            Self::Empty => *self = Self::Leaf(id),
            Self::Leaf(old) => {
                let mut vertical = area.width >= area.height;
                let mut before = false;
                if smart {
                    if let Some((x, y)) = pointer {
                        let nx = (x - area.x) as f32 / area.width.max(1) as f32 - 0.5;
                        let ny = (y - area.y) as f32 / area.height.max(1) as f32 - 0.5;
                        vertical = nx.abs() >= ny.abs();
                        before = if vertical { nx < 0.0 } else { ny < 0.0 };
                    }
                }
                *self = Self::Split {
                    vertical,
                    ratio: 0.5,
                    first: Box::new(Self::Leaf(if before { id } else { *old })),
                    second: Box::new(Self::Leaf(if before { *old } else { id })),
                }
            }
            Self::Split {
                vertical,
                ratio,
                first,
                second,
            } => {
                let (a, b) = split(area, *vertical, *ratio, 0);
                if focused.is_some_and(|f| first.contains(f)) {
                    first.insert_at(focused, id, a, pointer, smart);
                } else {
                    second.insert_at(focused, id, b, pointer, smart);
                }
            }
        }
    }

    pub fn update_axes(&mut self, area: Rect, gap: i32, preserve: bool) {
        if let Self::Split {
            vertical,
            ratio,
            first,
            second,
        } = self
        {
            if !preserve {
                *vertical = area.width >= area.height;
            }
            let (a, b) = split(area, *vertical, *ratio, gap);
            first.update_axes(a, gap, preserve);
            second.update_axes(b, gap, preserve);
        }
    }

    pub fn remove(&mut self, id: WindowId) {
        match self {
            Self::Leaf(other) if *other == id => *self = Self::Empty,
            Self::Split { first, second, .. } => {
                first.remove(id);
                second.remove(id);
                if matches!(**first, Self::Empty) {
                    *self = std::mem::take(second);
                } else if matches!(**second, Self::Empty) {
                    *self = std::mem::take(first);
                }
            }
            _ => {}
        }
    }

    pub fn swap(&mut self, a: WindowId, b: WindowId) {
        match self {
            Self::Leaf(id) => {
                if *id == a {
                    *id = b;
                } else if *id == b {
                    *id = a;
                }
            }
            Self::Split { first, second, .. } => {
                first.swap(a, b);
                second.swap(a, b);
            }
            _ => {}
        }
    }

    pub fn resize(&mut self, id: WindowId, vertical: bool, delta: f32) -> bool {
        if let Self::Split {
            vertical: axis,
            ratio,
            first,
            second,
        } = self
        {
            let in_first = first.contains(id);
            let child = if in_first {
                &mut **first
            } else {
                &mut **second
            };
            if child.resize(id, vertical, delta) {
                return true;
            }
            if *axis == vertical && (in_first || second.contains(id)) {
                *ratio = (*ratio + if in_first { delta } else { -delta }).clamp(0.1, 0.9);
                return true;
            }
        }
        false
    }

    fn has_visible(&self, visible: &BTreeSet<WindowId>) -> bool {
        match self {
            Self::Empty => false,
            Self::Leaf(id) => visible.contains(id),
            Self::Split { first, second, .. } => {
                first.has_visible(visible) || second.has_visible(visible)
            }
        }
    }

    pub fn arrange(
        &self,
        area: Rect,
        gap: i32,
        visible: &BTreeSet<WindowId>,
        out: &mut BTreeMap<WindowId, Rect>,
    ) {
        match self {
            Self::Leaf(id) if visible.contains(id) => {
                out.insert(*id, area);
            }
            Self::Split {
                vertical,
                ratio,
                first,
                second,
            } => match (first.has_visible(visible), second.has_visible(visible)) {
                (true, true) => {
                    let (a, b) = split(area, *vertical, *ratio, gap);
                    first.arrange(a, gap, visible, out);
                    second.arrange(b, gap, visible, out);
                }
                (true, false) => first.arrange(area, gap, visible, out),
                (false, true) => second.arrange(area, gap, visible, out),
                _ => {}
            },
            _ => {}
        }
    }
}

pub fn split(area: Rect, vertical: bool, ratio: f32, gap: i32) -> (Rect, Rect) {
    let total = if vertical { area.width } else { area.height };
    let gap = gap.max(0).min((total - 2).max(0));
    let first = (((total - gap) as f32 * ratio).round() as i32).max(1);
    let second = (total - gap - first).max(1);
    if vertical {
        (
            Rect {
                width: first,
                ..area
            },
            Rect {
                x: area.x + first + gap,
                width: second,
                ..area
            },
        )
    } else {
        (
            Rect {
                height: first,
                ..area
            },
            Rect {
                y: area.y + first + gap,
                height: second,
                ..area
            },
        )
    }
}

pub fn master_stack(
    order: &[WindowId],
    area: Rect,
    gap: i32,
    ratio: f32,
) -> BTreeMap<WindowId, Rect> {
    let mut out = BTreeMap::new();
    let Some(master) = order.first() else {
        return out;
    };
    if order.len() == 1 {
        out.insert(*master, area);
        return out;
    }
    let (main, stack) = split(area, true, ratio, gap);
    out.insert(*master, main);
    let count = (order.len() - 1) as i32;
    let gap = gap
        .max(0)
        .min(((stack.height - count) / count.max(1)).max(0));
    let available = (stack.height - gap * (count - 1)).max(count);
    for (i, id) in order[1..].iter().enumerate() {
        let i = i as i32;
        let start = available * i / count;
        let end = available * (i + 1) / count;
        out.insert(
            *id,
            Rect {
                x: stack.x,
                y: stack.y + start + gap * i,
                width: stack.width,
                height: (end - start).max(1),
            },
        );
    }
    out
}
