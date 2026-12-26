//! The Windows Imaging Component, which reads what the Photos app does: also
//! HEIC, WebP and raw photos, where their extension is installed.
use super::{Photo, aim, turned};
use crate::ocr::{self, Object, This, memory};
use std::{mem::zeroed, ptr::null};
use windows_sys::{
    Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    },
    core::{GUID, HRESULT},
};

// From Microsoft's metadata, as the windows crate 0.61 has it.
const FACTORY: GUID = GUID::from_u128(0xcacaf262_9370_4615_a13b_9f5539da4c0a);
const IMAGING_FACTORY: GUID = GUID::from_u128(0xec5ec8a9_c395_4314_9c77_54d7a935ff70);
const BGR: GUID = GUID::from_u128(0x6fddc324_4e03_4bfe_b185_3d77768dc90c);
const BGRA: GUID = GUID::from_u128(0x6fddc324_4e03_4bfe_b185_3d77768dc90f);
// The same with colors multiplied by how opaque they are, so that what cannot
// be seen gives no color to what is beside it when made smaller.
const PBGRA: GUID = GUID::from_u128(0x6fddc324_4e03_4bfe_b185_3d77768dc910);

// Where each function is in the table of its interface. Three of IUnknown
// come first.
mod at {
    // IWICImagingFactory
    pub const DECODER_FROM_STREAM: usize = 4;
    pub const FORMAT_CONVERTER: usize = 10;
    pub const BITMAP_SCALER: usize = 11;
    // IWICBitmapDecoder
    pub const FRAMES: usize = 12;
    pub const FRAME: usize = 13;
    // IWICBitmapSource
    pub const SIZE: usize = 3;
    pub const PIXEL_FORMAT: usize = 4;
    pub const COPY_PIXELS: usize = 7;
    // IWICBitmapFrameDecode
    pub const METADATA: usize = 8;
    // IWICFormatConverter and IWICBitmapScaler
    pub const INITIALIZE: usize = 8;
    // IWICMetadataQueryReader
    pub const BY_NAME: usize = 5;
}

fn ok(result: HRESULT) -> Option<()> {
    (result >= 0).then_some(())
}

pub fn read(bytes: Vec<u8>, room: [u32; 2]) -> Option<Photo> {
    type FromStream = unsafe extern "system" fn(This, This, *const GUID, i32, *mut This) -> HRESULT;
    type Frames = unsafe extern "system" fn(This, *mut u32) -> HRESULT;
    type Frame = unsafe extern "system" fn(This, u32, *mut This) -> HRESULT;
    type Size = unsafe extern "system" fn(This, *mut u32, *mut u32) -> HRESULT;
    type Copy = unsafe extern "system" fn(This, This, u32, u32, *mut u8) -> HRESULT;
    // SAFETY: the places are those of the interfaces named above, and what
    // is pointed to lives through each call. This process ends right after,
    // so what is begun for the thread is never undone.
    unsafe {
        ok(CoInitializeEx(null(), COINIT_MULTITHREADED as u32))?;
        let factory = Object::made(|out| {
            CoCreateInstance(
                &FACTORY,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IMAGING_FACTORY,
                out,
            )
        })
        .ok()?;
        // Copied into the stream.
        let stream = memory(&bytes).ok()?;
        let noted = ocr::way(&bytes);
        let icon = bytes.starts_with(&[0, 0, 1, 0]);
        drop(bytes);
        let decoder = Object::made(|out| {
            factory.slot::<FromStream>(at::DECODER_FROM_STREAM)(
                factory.raw(),
                stream.raw(),
                null(),
                0,
                out,
            )
        })
        .ok()?;
        let nth = |n: u32| {
            let frame = Object::made(|out| decoder.slot::<Frame>(at::FRAME)(decoder.raw(), n, out));
            let (frame, mut of) = (frame.ok()?, [0_u32; 2]);
            let [width, height] = &mut of;
            ok(frame.slot::<Size>(at::SIZE)(frame.raw(), width, height))?;
            Some((frame, of))
        };
        // An icon holds the same picture in many sizes, often the smallest
        // first. In all else the first is the one to show.
        let mut count = 1;
        if icon {
            ok(decoder.slot::<Frames>(at::FRAMES)(
                decoder.raw(),
                &mut count,
            ))?;
        }
        let all = (0..count).filter_map(nth);
        let (frame, of) = all.max_by_key(|(_, of)| u64::from(of[0]) * u64::from(of[1]))?;
        let way = noted.map_or_else(|| way(&frame), |way| way.try_into().ok());
        let way = way.unwrap_or(1);
        let size = aim(of, way, room)?;
        // A photo is made smaller first, as its reader then unpacks less of
        // it. Others may have a palette, which cannot be mixed.
        let small = if is(&frame, &BGR) {
            converted(&factory, &scaled(&factory, &frame, of, size)?, &BGRA)?
        } else if size == of {
            converted(&factory, &frame, &BGRA)?
        } else {
            let whole = converted(&factory, &frame, &PBGRA)?;
            converted(&factory, &scaled(&factory, &whole, of, size)?, &BGRA)?
        };
        let mut now = [0; 2];
        let [width, height] = &mut now;
        ok(small.slot::<Size>(at::SIZE)(small.raw(), width, height))?;
        if now != size || !is(&small, &BGRA) {
            return None;
        }
        let row = size[0] * 4;
        let mut pixels = vec![0; (row * size[1]) as usize];
        ok(small.slot::<Copy>(at::COPY_PIXELS)(
            small.raw(),
            std::ptr::null_mut(),
            row,
            pixels.len() as u32,
            pixels.as_mut_ptr(),
        ))?;
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Some(turned(pixels, size, of, way))
    }
}

/// Whether the pixels are in this form.
///
/// # Safety
/// `source` has to be an IWICBitmapSource.
unsafe fn is(source: &Object, format: &GUID) -> bool {
    type Format = unsafe extern "system" fn(This, *mut GUID) -> HRESULT;
    unsafe {
        let mut found: GUID = zeroed();
        let asked = source.slot::<Format>(at::PIXEL_FORMAT)(source.raw(), &mut found);
        let plain = |g: &GUID| (g.data1, g.data2, g.data3, g.data4);
        ok(asked).is_some() && plain(&found) == plain(format)
    }
}

/// `source` with its pixels in another form.
///
/// # Safety
/// They have to be an IWICImagingFactory and an IWICBitmapSource.
unsafe fn converted(factory: &Object, source: &Object, format: &GUID) -> Option<Object> {
    // The source, the form, how to mix colors, a palette, how opaque a color
    // of it has to be, and which one.
    type Initialize =
        unsafe extern "system" fn(This, This, *const GUID, i32, This, f64, i32) -> HRESULT;
    unsafe {
        let made = factory.object(at::FORMAT_CONVERTER).ok()?;
        ok(made.slot::<Initialize>(at::INITIALIZE)(
            made.raw(),
            source.raw(),
            format,
            0,
            std::ptr::null_mut(),
            0.,
            0,
        ))?;
        Some(made)
    }
}

/// `source` made smaller.
///
/// # Safety
/// They have to be an IWICImagingFactory and an IWICBitmapSource.
unsafe fn scaled(
    factory: &Object,
    source: &Object,
    of: [u32; 2],
    size: [u32; 2],
) -> Option<Object> {
    type Initialize = unsafe extern "system" fn(This, This, u32, u32, i32) -> HRESULT;
    // Weighs every pixel, so thin lines stay.
    const FANT: i32 = 3;
    const NEAREST: i32 = 0;
    let how = if size == of { NEAREST } else { FANT };
    unsafe {
        let made = factory.object(at::BITMAP_SCALER).ok()?;
        ok(made.slot::<Initialize>(at::INITIALIZE)(
            made.raw(),
            source.raw(),
            size[0],
            size[1],
            how,
        ))?;
        Some(made)
    }
}

/// Which way the camera was held, if it noted that in what is no JPEG.
///
/// # Safety
/// `frame` has to be an IWICBitmapFrameDecode.
unsafe fn way(frame: &Object) -> Option<u16> {
    // A PROPVARIANT: its kind, and at the eighth byte a number that owns
    // nothing if it is of the kind asked for. It is 24 bytes at most.
    type ByName = unsafe extern "system" fn(This, *const u16, *mut [u64; 3]) -> HRESULT;
    const NUMBER: u64 = 18;
    unsafe {
        let notes = frame.object(at::METADATA).ok()?;
        // The name every kind of picture has it under.
        let name = "System.Photo.Orientation";
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let mut found = [0_u64; 3];
        ok(notes.slot::<ByName>(at::BY_NAME)(
            notes.raw(),
            name.as_ptr(),
            &mut found,
        ))?;
        (found[0] & 0xffff == NUMBER).then_some(found[1] as u16)
    }
}
