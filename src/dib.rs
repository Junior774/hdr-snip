use std::ptr::NonNull;

use windows::core::{Error, Result};
use windows::Win32::Foundation::{E_INVALIDARG, E_OUTOFMEMORY};
use windows::Win32::Graphics::Gdi::{
    CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
    HDC,
};

pub struct Dib {
    handle: HBITMAP,
    bits: NonNull<u8>,
    len: usize,
}

impl Dib {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let w = i32::try_from(width)
            .ok()
            .filter(|&v| v > 0)
            .ok_or(E_INVALIDARG)?;
        let h = i32::try_from(height)
            .ok()
            .filter(|&v| v > 0)
            .ok_or(E_INVALIDARG)?;
        let len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .filter(|&n| n <= isize::MAX as usize)
            .ok_or(E_INVALIDARG)?;

        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut raw_bits = std::ptr::null_mut();
        let handle = unsafe {
            CreateDIBSection(HDC::default(), &info, DIB_RGB_COLORS, &mut raw_bits, None, 0)?
        };
        let Some(bits) = NonNull::new(raw_bits.cast::<u8>()) else {
            unsafe {
                let _ = DeleteObject(handle);
            }
            return Err(Error::from_hresult(E_OUTOFMEMORY));
        };

        Ok(Self { handle, bits, len })
    }

    pub fn handle(&self) -> HBITMAP {
        self.handle
    }

    pub fn pixels(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.bits.as_ptr(), self.len) }
    }

    pub fn pixels_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits.as_ptr(), self.len) }
    }

    pub fn as_mut_ptr(&self) -> *mut u8 {
        self.bits.as_ptr()
    }

    pub fn byte_len(&self) -> usize {
        self.len
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.handle);
        }
    }
}
