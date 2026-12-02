use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::ptr::copy_nonoverlapping;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, RECT, SYSTEMTIME};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_EXPLORER, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};

use crate::capture::CapturedScreen;

const CF_DIB: u32 = 8;

struct GlobalBuf(HGLOBAL);

impl GlobalBuf {
    fn alloc(size: usize) -> Result<Self, String> {
        let mem = unsafe { GlobalAlloc(GMEM_MOVEABLE, size) }
            .map_err(|_| "Falha ao alocar memória para o clipboard".to_string())?;
        Ok(Self(mem))
    }

    fn from_bytes(data: &[u8]) -> Result<Self, String> {
        let buf = Self::alloc(data.len())?;
        unsafe {
            let ptr = GlobalLock(buf.0).cast::<u8>();
            if ptr.is_null() {
                return Err("Falha ao travar memória do clipboard".into());
            }
            copy_nonoverlapping(data.as_ptr(), ptr, data.len());
            let _ = GlobalUnlock(buf.0);
        }
        Ok(buf)
    }

    fn from_crop_dib(screen: &CapturedScreen, rect: RECT) -> Result<Self, String> {
        let (x0, y0, cw, ch) = screen.clamp_crop(rect);
        let row_bytes = (cw as usize) * 4;
        let image_len = row_bytes * (ch as usize);
        let hdr = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: cw as i32,
            biHeight: ch as i32,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: image_len as u32,
            ..Default::default()
        };
        let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
        let buf = Self::alloc(hdr_size + image_len)?;

        let pixels = screen.bgra.pixels();
        let stride = (screen.width as usize) * 4;
        let left_off = (x0 as usize) * 4;

        unsafe {
            let ptr = GlobalLock(buf.0).cast::<u8>();
            if ptr.is_null() {
                return Err("Falha ao travar memória do clipboard".into());
            }
            std::ptr::write_unaligned(ptr.cast::<BITMAPINFOHEADER>(), hdr);
            let px_dst = ptr.add(hdr_size);
            for (dst_row, src_y) in (y0 as usize..(y0 + ch) as usize).rev().enumerate() {
                let src_off = src_y * stride + left_off;
                copy_nonoverlapping(
                    pixels.as_ptr().add(src_off),
                    px_dst.add(dst_row * row_bytes),
                    row_bytes,
                );
            }
            let _ = GlobalUnlock(buf.0);
        }
        Ok(buf)
    }

    fn publish(mut self, format: u32) -> Result<(), String> {
        let res = unsafe { SetClipboardData(format, HANDLE(self.0 .0)) };
        if res.is_ok() {
            self.0 = HGLOBAL::default();
            Ok(())
        } else {
            Err("Falha ao gravar imagem no clipboard".into())
        }
    }
}

impl Drop for GlobalBuf {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = GlobalFree(self.0);
            }
        }
    }
}

pub fn write_bgra_png(
    bgra: &[u8],
    frame_width: u32,
    crop: (u32, u32, u32, u32),
    out: &mut dyn Write,
    compression: png::Compression,
) -> Result<(), String> {
    let (x0, y0, cw, ch) = crop;
    let mut encoder = png::Encoder::new(out, cw, ch);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(compression);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    let mut stream = writer.stream_writer().map_err(|e| e.to_string())?;

    let stride = (frame_width as usize) * 4;
    let left_off = (x0 as usize) * 4;
    let row_bgra_len = (cw as usize) * 4;
    let mut row_rgb = vec![0u8; (cw as usize) * 3];

    for y in y0 as usize..(y0 + ch) as usize {
        let src = &bgra[y * stride + left_off..y * stride + left_off + row_bgra_len];
        for (px, dst) in src.as_chunks::<4>().0.iter().zip(row_rgb.as_chunks_mut::<3>().0) {
            dst[0] = px[2];
            dst[1] = px[1];
            dst[2] = px[0];
        }
        stream.write_all(&row_rgb).map_err(|e| e.to_string())?;
    }
    stream.finish().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn save_crop_png(screen: &CapturedScreen, rect: RECT, path: &PathBuf) -> Result<(), String> {
    let crop = screen.clamp_crop(rect);
    let file = File::create(path).map_err(|e| e.to_string())?;
    let mut buf = BufWriter::new(file);
    write_bgra_png(
        screen.bgra.pixels(),
        screen.width,
        crop,
        &mut buf,
        png::Compression::Default,
    )
}

pub fn copy_crop_to_clipboard(screen: &CapturedScreen, rect: RECT) -> Result<(), String> {
    let dib_buf = GlobalBuf::from_crop_dib(screen, rect)?;

    let crop = screen.clamp_crop(rect);
    let (_, _, cw, ch) = crop;
    let mut png_bytes = Vec::with_capacity(((cw as usize) * (ch as usize)).min(4 * 1024 * 1024));
    write_bgra_png(
        screen.bgra.pixels(),
        screen.width,
        crop,
        &mut png_bytes,
        png::Compression::Fast,
    )?;
    let png_buf = GlobalBuf::from_bytes(&png_bytes)?;
    drop(png_bytes);

    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return Err("Falha ao abrir o clipboard do Windows".into());
        }
        let _ = EmptyClipboard();
        let dib_res = dib_buf.publish(CF_DIB);

        let fmt_name: Vec<u16> = "PNG\0".encode_utf16().collect();
        let cf_png = RegisterClipboardFormatW(PCWSTR(fmt_name.as_ptr()));
        if cf_png != 0 {
            let _ = png_buf.publish(cf_png);
        }

        let _ = CloseClipboard();
        dib_res
    }
}

pub fn prompt_save_png_dialog(owner: HWND) -> Option<PathBuf> {
    let default_name = unsafe {
        let st: SYSTEMTIME = GetLocalTime();
        format!(
            "Print_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}.png",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    };

    let mut file_buf = vec![0u16; 1024];
    for (dst, src) in file_buf.iter_mut().zip(default_name.encode_utf16()) {
        *dst = src;
    }

    let filter: Vec<u16> = "Imagem PNG (*.png)\0*.png\0Todos os arquivos (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let def_ext: Vec<u16> = "png\0".encode_utf16().collect();

    let init_dir: Option<Vec<u16>> = std::env::var_os("USERPROFILE").map(|p| {
        let mut pb = PathBuf::from(p);
        pb.push("Pictures");
        let screenshots = pb.join("Screenshots");
        if screenshots.is_dir() {
            pb = screenshots;
        }
        let s = pb.to_string_lossy();
        let mut v: Vec<u16> = s.encode_utf16().collect();
        v.push(0);
        v
    });

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: init_dir
            .as_ref()
            .map(|v| PCWSTR(v.as_ptr()))
            .unwrap_or(PCWSTR::null()),
        lpstrDefExt: PCWSTR(def_ext.as_ptr()),
        Flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT,
        ..Default::default()
    };

    unsafe {
        if GetSaveFileNameW(&mut ofn).as_bool() {
            let len = file_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(file_buf.len());
            return Some(PathBuf::from(String::from_utf16_lossy(&file_buf[..len])));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{CapturedScreen, DisplayHdrInfo};
    use crate::dib::Dib;

    #[test]
    fn dib_and_streaming_png_crop_preserve_exact_rgb() {
        assert!(Dib::new(0, 10).is_err());
        let mut dib = Dib::new(4, 4).expect("dib");
        assert_eq!(dib.pixels().len(), 4 * 4 * 4);
        // Paint pixel (2, 1) as R=255, G=128, B=64 (stored BGRA: 64, 128, 255, 255)
        let off = (1 * 4 + 2) * 4;
        dib.pixels_mut()[off..off + 4].copy_from_slice(&[64, 128, 255, 255]);

        let mut png_bytes = Vec::new();
        write_bgra_png(
            dib.pixels(),
            4,
            (2, 1, 1, 1),
            &mut png_bytes,
            png::Compression::Fast,
        )
        .expect("png");

        let decoder = png::Decoder::new(png_bytes.as_slice());
        let mut reader = decoder.read_info().expect("read png");
        let mut decoded = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut decoded).expect("frame");
        assert_eq!((info.width, info.height), (1, 1));
        assert_eq!(&decoded[..3], &[255, 128, 64]);

        // Also validate zero-copy CF_DIB packing + GlobalFree Drop guard
        let screen = CapturedScreen {
            width: 4,
            height: 4,
            monitor_rect: RECT {
                left: 0,
                top: 0,
                right: 4,
                bottom: 4,
            },
            bgra: dib,
            hdr_info: DisplayHdrInfo::default(),
            capture_ms: 0.0,
        };
        let crop_rect = RECT {
            left: 1,
            top: 1,
            right: 3,
            bottom: 3,
        };
        let _dib_buf = GlobalBuf::from_crop_dib(&screen, crop_rect).expect("cf_dib");
    }
}
