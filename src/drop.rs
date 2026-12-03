//! Cible de glisser-déposer OLE : accepte des fichiers de l'Explorateur.

use std::cell::Cell;
use windows::{
    core::implement,
    Win32::{
        Foundation::POINTL,
        System::{
            Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL},
            Ole::*,
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::Shell::{DragQueryFileW, HDROP},
    },
};

#[implement(IDropTarget)]
#[derive(Default)]
pub struct Target {
    accept: Cell<bool>,
}

fn hdrop_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn has_files(data: &IDataObject) -> bool {
    unsafe { data.QueryGetData(&hdrop_format()).is_ok() }
}

fn read_files(data: &IDataObject) -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let Ok(mut medium) = data.GetData(&hdrop_format()) else { return out };
        let hdrop = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            DragQueryFileW(hdrop, i, Some(&mut buf));
            out.push(String::from_utf16_lossy(&buf[..len]));
        }
        ReleaseStgMedium(&mut medium);
    }
    out
}

fn effect(ok: bool) -> DROPEFFECT {
    if ok { DROPEFFECT_COPY } else { DROPEFFECT_NONE }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Option<&IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let ok = data.map(has_files).unwrap_or(false);
        self.accept.set(ok);
        unsafe { *pdweffect = effect(ok) };
        if ok {
            crate::on_drag(true);
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        unsafe { *pdweffect = effect(self.accept.get()) };
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        if self.accept.replace(false) {
            crate::on_drag(false);
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Option<&IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let files = data.map(read_files).unwrap_or_default();
        self.accept.set(false);
        unsafe { *pdweffect = effect(!files.is_empty()) };
        crate::on_drag(false);
        if !files.is_empty() {
            crate::on_drop(files);
        }
        Ok(())
    }
}
