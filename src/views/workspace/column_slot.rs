//! Tracks a split column's current width in `rem` units so toolbar elements
//! inside [`super::request_editor::RequestEditor`] and
//! [`super::response_panel::ResponsePanel`] can compact cleanly in narrow windows
//! or at larger UI font sizes without hard-clipping text.

use crate::states::AppStore;
use gpui_kit::component::resizable::ResizableState;
use gpui_kit::{App, Entity, Window};

/// Identifies one side of the workspace or detached-window horizontal split.
#[derive(Clone, Default)]
pub(super) struct ColumnSlot {
    columns: Option<Entity<ResizableState>>,
    index: usize,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    apart: bool,
}

impl ColumnSlot {
    /// Binds to `columns[index]` inside the main workspace split.
    pub(super) fn workspace(columns: Entity<ResizableState>, index: usize) -> Self {
        Self {
            columns: Some(columns),
            index,
            apart: false,
        }
    }

    /// Binds to `columns[index]` inside a detached tab window (`F7`).
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn apart(columns: Entity<ResizableState>, index: usize) -> Self {
        Self {
            columns: Some(columns),
            index,
            apart: true,
        }
    }

    /// The underlying resizable state, used by columns to subscribe to drag resizes.
    pub(super) fn entity(&self) -> Option<&Entity<ResizableState>> {
        self.columns.as_ref()
    }

    /// Current column width in pixels, falling back to the initial split
    /// geometry on the first frame before `ResizableState` records measured sizes.
    pub(super) fn width_px(&self, window: &Window, cx: &App) -> f32 {
        let rem = f32::from(window.rem_size()).max(12.0);
        let Some(columns) = &self.columns else {
            return 36.0 * rem;
        };
        if let Some(size) = columns.read(cx).sizes().get(self.index) {
            let px_w = f32::from(*size);
            if px_w > 0.0 {
                return px_w;
            }
        }
        let prefs = AppStore::global(cx).state().read(cx).prefs().columns;
        let ratio = prefs.editor_ratio.clamp(0.2, 0.8);
        let viewport = f32::from(window.viewport_size().width);
        if self.apart {
            let ed = (viewport * ratio).max(280.0);
            let resp = (viewport - ed).max(240.0);
            if self.index == 0 { ed } else { resp }
        } else {
            let rest = (viewport - prefs.tree).max(400.0);
            let ed = rest * ratio;
            if self.index == 0 { ed } else { rest - ed }
        }
    }

    /// Current column width in `rem`, falling back to the initial split geometry
    /// on the first frame before `ResizableState` records measured pixel sizes.
    pub(super) fn width_rems(&self, window: &Window, cx: &App) -> f32 {
        let rem = f32::from(window.rem_size()).max(12.0);
        self.width_px(window, cx) / rem
    }
}
