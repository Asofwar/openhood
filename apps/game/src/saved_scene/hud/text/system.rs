//! Load a requested, installed TrueType face into epaint for this session only.

use std::ptr::null_mut;

use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateFontW, DeleteDC, DeleteObject, GetFontData, GetTextFaceW,
    SelectObject, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DEFAULT_QUALITY, FW_BOLD,
    FW_NORMAL, GDI_ERROR, OUT_TT_ONLY_PRECIS,
};

pub(super) fn face(name: &str, bold: bool, italic: bool) -> Option<Vec<u8>> {
    let family: Vec<_> = name.encode_utf16().chain([0]).collect();
    if name.is_empty() || name.contains('\0') || family.len() > 32 {
        return None;
    }
    // SAFETY: this is a private memory DC. The terminated face name, optional
    // output buffers and selected font remain live until each synchronous call
    // returns. We restore the selected object before releasing either handle.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let font = CreateFontW(
            0,
            0,
            0,
            0,
            if bold { FW_BOLD } else { FW_NORMAL } as i32,
            u32::from(italic),
            0,
            0,
            DEFAULT_CHARSET.into(),
            OUT_TT_ONLY_PRECIS.into(),
            CLIP_DEFAULT_PRECIS.into(),
            DEFAULT_QUALITY.into(),
            DEFAULT_PITCH.into(),
            family.as_ptr(),
        );
        if font.is_null() {
            DeleteDC(dc);
            return None;
        }
        let original = SelectObject(dc, font);
        let data = (|| {
            if original.is_null() {
                return None;
            }
            // GDI can silently substitute a different family. Verify the face.
            let mut actual = [0u16; 32];
            if GetTextFaceW(dc, actual.len() as i32, actual.as_mut_ptr()) == 0 {
                return None;
            }
            let len = actual.iter().position(|ch| *ch == 0)?;
            if !String::from_utf16(&actual[..len])
                .ok()?
                .eq_ignore_ascii_case(name)
            {
                return None;
            }
            let size = GetFontData(dc, 0, 0, null_mut(), 0);
            if size == 0 || size == GDI_ERROR as u32 {
                return None;
            }
            let mut bytes = vec![0u8; size as usize];
            (GetFontData(dc, 0, 0, bytes.as_mut_ptr().cast(), size) == size).then_some(bytes)
        })();
        if !original.is_null() {
            SelectObject(dc, original);
        }
        DeleteObject(font);
        DeleteDC(dc);
        data
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn does_not_accept_gdi_substitution_for_an_unknown_family() {
        assert!(super::face("OpenHoodMissingTestFamily", false, false).is_none());
    }
}
