//! OLE drop target for files dragged onto the dock. The decisions live in
//! `app`; this only adapts the COM interface.

use windows::{
    Win32::{
        Foundation::{HWND, POINT, POINTL},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CoCreateInstance, DVASPECT_CONTENT, FORMATETC, IDataObject,
                TYMED_HGLOBAL,
            },
            Ole::{
                CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE,
                DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, ReleaseStgMedium,
            },
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::Shell::{CLSID_DragDropHelper, DragQueryFileW, HDROP, IDropTargetHelper},
    },
    core::{Ref, Result, implement},
};

use crate::app;

/// The picture of the dragged files that follows the pointer. Windows hides it
/// over a window whose drop target does not pass the drag on to its helper.
pub(crate) struct DragImage {
    hwnd: HWND,
    helper: Option<IDropTargetHelper>,
}

impl DragImage {
    pub fn new(hwnd: HWND) -> Self {
        // SAFETY: Plain COM creation on the UI thread, where OLE is initialized.
        let helper =
            unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }.ok();
        Self { hwnd, helper }
    }

    pub fn enter(&self, data: &Ref<IDataObject>, point: &POINTL, effect: *const DROPEFFECT) {
        if let (Some(helper), Ok(data)) = (&self.helper, data.ok()) {
            // SAFETY: The data object and the point live through the call.
            let _ = unsafe { helper.DragEnter(self.hwnd, data, &screen(point), read(effect)) };
        }
    }

    pub fn over(&self, point: &POINTL, effect: *const DROPEFFECT) {
        if let Some(helper) = &self.helper {
            // SAFETY: The point lives through the call.
            let _ = unsafe { helper.DragOver(&screen(point), read(effect)) };
        }
    }

    pub fn leave(&self) {
        if let Some(helper) = &self.helper {
            // SAFETY: Takes no arguments.
            let _ = unsafe { helper.DragLeave() };
        }
    }

    pub fn dropped(&self, data: &Ref<IDataObject>, point: &POINTL, effect: *const DROPEFFECT) {
        if let (Some(helper), Ok(data)) = (&self.helper, data.ok()) {
            // SAFETY: The data object and the point live through the call.
            let _ = unsafe { helper.Drop(data, &screen(point), read(effect)) };
        }
    }
}

fn screen(point: &POINTL) -> POINT {
    POINT {
        x: point.x,
        y: point.y,
    }
}

fn read(effect: *const DROPEFFECT) -> DROPEFFECT {
    // SAFETY: OLE passes null or a valid pointer.
    unsafe { effect.as_ref() }
        .copied()
        .unwrap_or(DROPEFFECT_NONE)
}

#[implement(IDropTarget)]
pub struct DropTarget {
    image: DragImage,
}

impl DropTarget {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            image: DragImage::new(hwnd),
        }
    }
}

/// Picks a drop effect allowed by the drag source. Some third-party file
/// managers omit `DROPEFFECT_LINK`, so pin drops fall back to copy or move.
fn resolve_drop_effect(allowed: DROPEFFECT, chosen: DROPEFFECT) -> DROPEFFECT {
    let direct = DROPEFFECT(allowed.0 & chosen.0);
    if direct != DROPEFFECT_NONE || chosen != DROPEFFECT_LINK {
        return direct;
    }
    if allowed.0 & DROPEFFECT_COPY.0 != 0 {
        DROPEFFECT_COPY
    } else if allowed.0 & DROPEFFECT_MOVE.0 != 0 {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_NONE
    }
}

/// Writes the chosen effect, limited to those the drag source allows.
fn answer(effect: *mut DROPEFFECT, chosen: DROPEFFECT) {
    if effect.is_null() {
        return;
    }
    // SAFETY: OLE passes a valid pointer holding the allowed effects.
    unsafe { *effect = resolve_drop_effect(*effect, chosen) };
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let files = data.ok().map(dropped_files).unwrap_or_default();
        answer(effect, app::drag_enter(files, point.x, point.y));
        self.image.enter(&data, point, effect);
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        answer(effect, app::drag_over(point.x, point.y));
        self.image.over(point, effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.image.leave();
        app::drag_leave();
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        answer(effect, app::drop_files(point.x, point.y));
        self.image.dropped(&data, point, effect);
        Ok(())
    }
}

pub(crate) fn dropped_files(data: &IDataObject) -> Vec<String> {
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    // SAFETY: The medium is released after reading; each buffer is sized from
    // the length DragQueryFileW reports.
    unsafe {
        let Ok(mut medium) = data.GetData(&format) else {
            return Vec::new();
        };
        let drop = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        let files = (0..count)
            .map(|index| {
                let len = DragQueryFileW(drop, index, None) as usize;
                let mut buffer = vec![0u16; len + 1];
                DragQueryFileW(drop, index, Some(&mut buffer));
                String::from_utf16_lossy(&buffer[..len])
            })
            .collect();
        ReleaseStgMedium(&mut medium);
        files
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_drop_prefers_link_and_falls_back_when_source_omits_it() {
        let all = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
        assert_eq!(resolve_drop_effect(all, DROPEFFECT_LINK), DROPEFFECT_LINK);

        let copy_move = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0);
        assert_eq!(
            resolve_drop_effect(copy_move, DROPEFFECT_LINK),
            DROPEFFECT_COPY
        );
        assert_eq!(
            resolve_drop_effect(DROPEFFECT_MOVE, DROPEFFECT_LINK),
            DROPEFFECT_MOVE
        );
        assert_eq!(
            resolve_drop_effect(DROPEFFECT_NONE, DROPEFFECT_LINK),
            DROPEFFECT_NONE
        );
        assert_eq!(
            resolve_drop_effect(DROPEFFECT_MOVE, DROPEFFECT_COPY),
            DROPEFFECT_NONE
        );
    }
}
