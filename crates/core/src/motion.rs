use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct MotionProfile {
    pub panel_ms: u32,
    pub focus_ms: u32,
    pub workspace_ms: u32,
    pub window_ms: u32,
    pub reduced_motion: bool,
    pub curve: [f32; 4],
}
impl Default for MotionProfile {
    fn default() -> Self {
        Self {
            panel_ms: 160,
            focus_ms: 100,
            workspace_ms: 220,
            window_ms: 180,
            reduced_motion: false,
            curve: [0.16, 1.0, 0.3, 1.0],
        }
    }
}
impl MotionProfile {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            [
                self.panel_ms,
                self.focus_ms,
                self.workspace_ms,
                self.window_ms
            ]
            .into_iter()
            .all(|n| n <= 2000),
            "motion durations must be 0..=2000 ms"
        );
        ensure!(
            self.curve.iter().all(|n| n.is_finite())
                && (0.0..=1.0).contains(&self.curve[0])
                && (0.0..=1.0).contains(&self.curve[2])
                && self.curve[1].abs() <= 3.0
                && self.curve[3].abs() <= 3.0,
            "invalid cubic bezier curve"
        );
        Ok(())
    }
    pub fn ease(&self, time: f32) -> f32 {
        let time = time.clamp(0.0, 1.0);
        if time == 0.0 || time == 1.0 {
            return time;
        }
        let sample = |t: f32, a: f32, b: f32| {
            3.0 * (1.0 - t) * (1.0 - t) * t * a + 3.0 * (1.0 - t) * t * t * b + t * t * t
        };
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..16 {
            let mid = (low + high) * 0.5;
            if sample(mid, self.curve[0], self.curve[2]) < time {
                low = mid;
            } else {
                high = mid;
            }
        }
        sample((low + high) * 0.5, self.curve[1], self.curve[3])
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct InputSettings {
    pub mouse_bindings: bool,
    pub follow_mouse: bool,
    pub focus_delay_ms: u32,
}
impl Default for InputSettings {
    fn default() -> Self {
        Self {
            mouse_bindings: true,
            follow_mouse: false,
            focus_delay_ms: 80,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct DwindleSettings {
    pub preserve_split: bool,
    pub smart_split: bool,
}
