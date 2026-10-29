//! Safe wrapper over the LibRaw shim in `shim/mochi_libraw.cpp`.
//!
//! This is the only module in the workspace allowed to use `unsafe`
//! (implementation plan §2.2). Each unsafe block states the invariant it
//! relies on.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::path::Path;
use std::ptr::NonNull;

const NO_THUMBNAIL: c_int = -1000;
const LIBRAW_FILE_UNSUPPORTED: c_int = -2;
const LIBRAW_REQUEST_FOR_NONEXISTENT_IMAGE: c_int = -3;
const LIBRAW_NO_THUMBNAIL: c_int = -4;
const LIBRAW_UNSUPPORTED_THUMBNAIL: c_int = -5;
const LIBRAW_INPUT_CLOSED: c_int = -6;
const LIBRAW_NOT_IMPLEMENTED: c_int = -7;
const LIBRAW_REQUEST_FOR_NONEXISTENT_THUMBNAIL: c_int = -8;
const LIBRAW_UNSUFFICIENT_MEMORY: c_int = -100007;
const LIBRAW_DATA_ERROR: c_int = -100008;
const LIBRAW_IO_ERROR: c_int = -100009;
const LIBRAW_BAD_CROP: c_int = -100011;
const LIBRAW_TOO_BIG: c_int = -100012;
const LIBRAW_MEMPOOL_OVERFLOW: c_int = -100013;

#[repr(C)]
struct RawImage {
    owner: *mut c_void,
    data: *const u8,
    length: usize,
    width: c_int,
    height: c_int,
    colors: c_int,
    bits: c_int,
    is_jpeg: c_int,
    flip: c_int,
}

#[repr(C)]
struct RawMetadataC {
    make: [c_char; 64],
    model: [c_char; 64],
    lens: [c_char; 128],
    timestamp: i64,
    iso: f32,
    shutter: f32,
    aperture: f32,
    focal_length: f32,
    raw_width: c_int,
    raw_height: c_int,
}

unsafe extern "C" {
    fn mochi_raw_new(max_raw_memory_mb: c_uint) -> *mut c_void;
    fn mochi_raw_free(handle: *mut c_void);
    fn mochi_raw_strerror(code: c_int) -> *const c_char;
    #[cfg(windows)]
    fn mochi_raw_open_wide(handle: *mut c_void, path: *const u16) -> c_int;
    #[cfg(not(windows))]
    fn mochi_raw_open(handle: *mut c_void, path: *const c_char) -> c_int;
    fn mochi_raw_metadata(handle: *mut c_void, out: *mut RawMetadataC) -> c_int;
    fn mochi_raw_largest_thumbnail(handle: *mut c_void, out: *mut RawImage) -> c_int;
    fn mochi_raw_half_size_image(handle: *mut c_void, out: *mut RawImage) -> c_int;
    fn mochi_image_free(image: *mut RawImage);
}

/// How a LibRaw failure should be reported.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RawErrorClass {
    Unsupported,
    Corrupt,
    Io,
    TooLarge,
    NoThumbnail,
    Internal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawError {
    pub code: i32,
    pub class: RawErrorClass,
    /// LibRaw's static description; never contains a path.
    pub message: String,
}

impl RawError {
    fn from_code(code: c_int) -> Self {
        let class = match code {
            NO_THUMBNAIL
            | LIBRAW_NO_THUMBNAIL
            | LIBRAW_UNSUPPORTED_THUMBNAIL
            | LIBRAW_REQUEST_FOR_NONEXISTENT_THUMBNAIL => RawErrorClass::NoThumbnail,
            LIBRAW_FILE_UNSUPPORTED => RawErrorClass::Unsupported,
            // For example, a Windows build without wide-path support.
            LIBRAW_NOT_IMPLEMENTED => RawErrorClass::Internal,
            LIBRAW_DATA_ERROR | LIBRAW_BAD_CROP | LIBRAW_REQUEST_FOR_NONEXISTENT_IMAGE => {
                RawErrorClass::Corrupt
            }
            LIBRAW_IO_ERROR | LIBRAW_INPUT_CLOSED => RawErrorClass::Io,
            LIBRAW_UNSUFFICIENT_MEMORY | LIBRAW_TOO_BIG | LIBRAW_MEMPOOL_OVERFLOW => {
                RawErrorClass::TooLarge
            }
            // A positive code is a C errno from opening the file.
            code if code > 0 => RawErrorClass::Io,
            _ => RawErrorClass::Internal,
        };
        // SAFETY: the shim returns a pointer to a static NUL-terminated string
        // for every code, including unknown ones.
        let message = unsafe { CStr::from_ptr(mochi_raw_strerror(code)) }
            .to_string_lossy()
            .into_owned();
        Self {
            code,
            class,
            message,
        }
    }
}

fn check(code: c_int) -> Result<(), RawError> {
    if code == 0 {
        Ok(())
    } else {
        Err(RawError::from_code(code))
    }
}

/// Pixels or a JPEG stream produced by LibRaw, freed on drop.
pub struct DecodedBuffer {
    raw: RawImage,
}

pub enum BufferContents<'a> {
    Jpeg(&'a [u8]),
    /// Interleaved samples, `colors` per pixel, 8 or 16 bits each.
    Pixels {
        data: &'a [u8],
        width: u32,
        height: u32,
        colors: u8,
        bits: u8,
    },
}

impl DecodedBuffer {
    pub fn contents(&self) -> BufferContents<'_> {
        // SAFETY: the shim filled `data`/`length` from a LibRaw processed
        // image that stays alive until `mochi_image_free` runs in `drop`.
        let data = if self.raw.data.is_null() {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(self.raw.data, self.raw.length) }
        };
        if self.raw.is_jpeg != 0 {
            BufferContents::Jpeg(data)
        } else {
            BufferContents::Pixels {
                data,
                width: u32::try_from(self.raw.width).unwrap_or(0),
                height: u32::try_from(self.raw.height).unwrap_or(0),
                colors: u8::try_from(self.raw.colors).unwrap_or(0),
                bits: u8::try_from(self.raw.bits).unwrap_or(0),
            }
        }
    }

    /// LibRaw orientation code still to apply.
    pub fn flip(&self) -> i32 {
        self.raw.flip
    }
}

impl Drop for DecodedBuffer {
    fn drop(&mut self) {
        // SAFETY: `raw` was filled by the shim and is freed exactly once.
        unsafe { mochi_image_free(&raw mut self.raw) };
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    pub make: String,
    pub model: String,
    pub lens: String,
    pub timestamp: i64,
    pub iso: f32,
    pub shutter: f32,
    pub aperture: f32,
    pub focal_length: f32,
    pub raw_width: u32,
    pub raw_height: u32,
}

/// One opened RAW file. LibRaw handles are not thread-safe; the worker uses
/// one at a time.
pub struct RawFile {
    handle: NonNull<c_void>,
}

impl RawFile {
    /// Open `path` read-only. `max_raw_memory_mb` bounds LibRaw's raw buffer.
    pub fn open(path: &Path, max_raw_memory_mb: u32) -> Result<Self, RawError> {
        // SAFETY: plain constructor; null signals allocation failure.
        let handle = NonNull::new(unsafe { mochi_raw_new(max_raw_memory_mb) })
            .ok_or(RawError::from_code(LIBRAW_UNSUFFICIENT_MEMORY))?;
        let file = Self { handle };
        file.open_path(path)?;
        Ok(file)
    }

    #[cfg(windows)]
    fn open_path(&self, path: &Path) -> Result<(), RawError> {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        if wide[..wide.len() - 1].contains(&0) {
            return Err(RawError::from_code(LIBRAW_IO_ERROR));
        }
        // SAFETY: `handle` is live and `wide` is NUL-terminated for the call.
        check(unsafe { mochi_raw_open_wide(self.handle.as_ptr(), wide.as_ptr()) })
    }

    #[cfg(not(windows))]
    fn open_path(&self, path: &Path) -> Result<(), RawError> {
        use std::os::unix::ffi::OsStrExt;
        let native = std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|_| RawError::from_code(LIBRAW_IO_ERROR))?;
        // SAFETY: `handle` is live and `native` is NUL-terminated for the call.
        check(unsafe { mochi_raw_open(self.handle.as_ptr(), native.as_ptr()) })
    }

    pub fn metadata(&self) -> Result<Metadata, RawError> {
        let mut out = std::mem::MaybeUninit::<RawMetadataC>::zeroed();
        // SAFETY: `handle` is live; the shim fully writes `out` on success.
        check(unsafe { mochi_raw_metadata(self.handle.as_ptr(), out.as_mut_ptr()) })?;
        // SAFETY: zero-initialized and written by the shim; all fields are POD.
        let out = unsafe { out.assume_init() };
        Ok(Metadata {
            make: text(&out.make),
            model: text(&out.model),
            lens: text(&out.lens),
            timestamp: out.timestamp,
            iso: out.iso,
            shutter: out.shutter,
            aperture: out.aperture,
            focal_length: out.focal_length,
            raw_width: u32::try_from(out.raw_width).unwrap_or(0),
            raw_height: u32::try_from(out.raw_height).unwrap_or(0),
        })
    }

    pub fn largest_thumbnail(&mut self) -> Result<DecodedBuffer, RawError> {
        self.decode(mochi_raw_largest_thumbnail)
    }

    pub fn half_size_image(&mut self) -> Result<DecodedBuffer, RawError> {
        self.decode(mochi_raw_half_size_image)
    }

    fn decode(
        &mut self,
        function: unsafe extern "C" fn(*mut c_void, *mut RawImage) -> c_int,
    ) -> Result<DecodedBuffer, RawError> {
        let mut raw = RawImage {
            owner: std::ptr::null_mut(),
            data: std::ptr::null(),
            length: 0,
            width: 0,
            height: 0,
            colors: 0,
            bits: 0,
            is_jpeg: 0,
            flip: 0,
        };
        // SAFETY: `handle` is live and exclusively borrowed; the shim writes
        // `raw` only on success and leaves `owner` null otherwise.
        let code = unsafe { function(self.handle.as_ptr(), &raw mut raw) };
        let buffer = DecodedBuffer { raw };
        check(code)?;
        Ok(buffer)
    }
}

impl Drop for RawFile {
    fn drop(&mut self) {
        // SAFETY: the handle came from `mochi_raw_new` and is freed once.
        unsafe { mochi_raw_free(self.handle.as_ptr()) };
    }
}

fn text(field: &[c_char]) -> String {
    let bytes: Vec<u8> = field
        .iter()
        .take_while(|&&byte| byte != 0)
        .map(|&byte| byte as u8)
        .collect();
    String::from_utf8_lossy(&bytes).trim().to_owned()
}
