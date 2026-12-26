/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Media Foundation reads the first audio stream on the calling thread.

#![expect(unsafe_code, reason = "Media Foundation and COM use the Windows ABI.")]

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{marker::PhantomData, mem::ManuallyDrop, path::Path, rc::Rc, time::Duration};

// Third Party Imports
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{StructuredStorage::PROPVARIANT, *},
    },
    core::{GUID, HRESULT, HSTRING, Interface, PCWSTR, w},
};

// Local Imports
use crate::{Container, Decoder, Error, Format, MAX_BYTES, Result};

/* === Constants === */

const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

struct Apartment {
    shutdown: unsafe extern "system" fn() -> HRESULT,
    _thread: PhantomData<Rc<()>>,
}

struct Reader {
    source: IMFSourceReader,
    _apartment: Apartment,
    rate: u32,
    channels: usize,
    end: Option<i64>,
    position: i64,
    pending: Option<Vec<f32>>,
}

struct Locked(IMFMediaBuffer);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: The reader drops first and this token cannot cross threads.
        unsafe {
            let _ = (self.shutdown)();
            CoUninitialize();
        }
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // SAFETY: Constructed only after one successful lock.
        unsafe {
            let _ = self.0.Unlock();
        }
    }
}

impl Decoder for Reader {
    fn read(&mut self) -> Result<Option<Vec<f32>>> {
        if self.pending.is_some() {
            return Ok(self.pending.take());
        }
        // SAFETY: Synchronous reads use stack outputs. The locked byte slice
        // stays inside the buffer lifetime and needs no float alignment.
        unsafe {
            for _ in 0..64 {
                let mut flags = 0;
                let mut sample = None;
                let mut ticks = 0;
                self.source.ReadSample(AUDIO, 0, None, Some(&mut flags), Some(&mut ticks), Some(&mut sample)).map_err(damaged)?;
                if flags & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0) as u32 != 0 {
                    return Err(Error::Damaged);
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(None);
                }
                let Some(sample) = sample else { continue };
                if sample.GetTotalLength().map_err(damaged)? as usize > MAX_BYTES {
                    return Err(Error::Damaged);
                }
                let buffer = sample.ConvertToContiguousBuffer().map_err(damaged)?;
                let mut data = std::ptr::null_mut();
                let mut len = 0;
                buffer.Lock(&mut data, None, Some(&mut len)).map_err(damaged)?;
                let _locked = Locked(buffer);
                if data.is_null() || len == 0 || len as usize > MAX_BYTES || len % 4 != 0 {
                    return Err(Error::Damaged);
                }
                let bytes = std::slice::from_raw_parts(data, len as usize);
                let start = (ticks as f64 * self.rate as f64 / 1e7).round() as i64;
                self.position = start.max(0);
                let frames = (len as usize / 4 / self.channels) as i64;
                let skip = start.saturating_neg().clamp(0, frames);
                let limit = self.end.map_or(frames, |end| end.saturating_sub(start).clamp(0, frames));
                if limit == 0 {
                    return Ok(None);
                }
                if skip >= limit {
                    continue;
                }
                let bytes = &bytes[skip as usize * self.channels * 4..limit as usize * self.channels * 4];
                return Ok(Some(bytes.as_chunks::<4>().0.iter().copied().map(f32::from_ne_bytes).collect()));
            }
            Err(Error::Damaged)
        }
    }

    fn seek(&mut self, frame: u64) -> Result<u64> {
        let lead = frame.saturating_sub(u64::from(self.rate) / 4);
        let ticks = (lead as f64 * 1e7 / self.rate as f64) as i64;
        // SAFETY: The default time format takes a signed 100 ns position.
        unsafe { self.source.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(ticks)).map_err(damaged)? }
        self.pending = None;
        self.pending = self.read()?;
        Ok(if self.pending.is_some() { self.position as u64 } else { frame })
    }
}

/* === Public Functions === */

pub(super) fn open(path: &Path, kind: Container) -> Result<(Format, Box<dyn Decoder>)> {
    let mime = match kind {
        Container::Adts => w!("audio/aac"),
        Container::M4a => w!("audio/mp4"),
        Container::Mp4 => w!("video/mp4"),
    };
    let path = HSTRING::from(path.canonicalize()?.as_os_str());
    // SAFETY: The thread owns both startup calls. All COM objects live inside
    // the apartment and the byte stream owns its copy of the MIME attribute.
    unsafe {
        // Both DLLs Stay Loaded, Because Media Foundation's Own Threads May Outlive Its Shutdown
        let platform =
            ManuallyDrop::new(Library::load_with_flags("mfplat.dll", LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|_| kind.unavailable())?);
        let reader =
            ManuallyDrop::new(Library::load_with_flags("mfreadwrite.dll", LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|_| kind.unavailable())?);
        // SAFETY: Signatures Match The Windows SDK. Nullable COM Interface Pointers
        // Use The Pointer Layout Of Option<T> For Each Windows Interface.
        let startup = *platform.get::<unsafe extern "system" fn(u32, u32) -> HRESULT>(b"MFStartup\0").map_err(|_| kind.unavailable())?;
        let shutdown = *platform.get::<unsafe extern "system" fn() -> HRESULT>(b"MFShutdown\0").map_err(|_| kind.unavailable())?;
        let create_file =
            *platform
                .get::<unsafe extern "system" fn(
                    MF_FILE_ACCESSMODE,
                    MF_FILE_OPENMODE,
                    MF_FILE_FLAGS,
                    PCWSTR,
                    *mut Option<IMFByteStream>,
                ) -> HRESULT>(b"MFCreateFile\0")
                .map_err(|_| kind.unavailable())?;
        let create_type = *platform
            .get::<unsafe extern "system" fn(*mut Option<IMFMediaType>) -> HRESULT>(b"MFCreateMediaType\0")
            .map_err(|_| kind.unavailable())?;
        let create_reader = *reader
            .get::<unsafe extern "system" fn(*mut std::ffi::c_void, *mut std::ffi::c_void, *mut Option<IMFSourceReader>) -> HRESULT>(
                b"MFCreateSourceReaderFromByteStream\0",
            )
            .map_err(|_| kind.unavailable())?;
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().map_err(damaged)?;
        if startup(MF_VERSION, MFSTARTUP_FULL).is_err() {
            CoUninitialize();
            return Err(kind.unavailable());
        }
        let apartment = Apartment { shutdown, _thread: PhantomData };
        let mut stream = None;
        create_file(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_NONE, PCWSTR(path.as_ptr()), &mut stream)
            .ok()
            .map_err(|e| Error::Read(std::io::Error::other(e)))?;
        let stream = stream.ok_or(Error::Damaged)?;
        stream.cast::<IMFAttributes>().map_err(damaged)?.SetString(&MF_BYTESTREAM_CONTENT_TYPE, mime).map_err(damaged)?;
        let mut source = None;
        create_reader(stream.as_raw(), std::ptr::null_mut(), &mut source).ok().map_err(|_| kind.unavailable())?;
        let source = source.ok_or(Error::Damaged)?;
        source.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).map_err(damaged)?;
        source.SetStreamSelection(AUDIO, true).map_err(|_| Error::NotAudio)?;
        let mut requested = None;
        create_type(&mut requested).ok().map_err(damaged)?;
        let requested = requested.ok_or(Error::Damaged)?;
        requested.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(damaged)?;
        requested.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float).map_err(damaged)?;
        source.SetCurrentMediaType(AUDIO, None, &requested).map_err(|_| kind.unavailable())?;
        let actual = source.GetCurrentMediaType(AUDIO).map_err(damaged)?;
        let rate = actual.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).map_err(damaged)?;
        let channels = actual.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).map_err(damaged)?;
        let mut format = Format::new(channels as usize, rate, None)?;
        format.duration = source
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .ok()
            .and_then(|v| {
                let value = &*v.Anonymous.Anonymous;
                // Read Only The Active Union Member
                match value.vt {
                    windows::Win32::System::Variant::VT_UI8 => Some(value.Anonymous.uhVal),
                    _ => None,
                }
            })
            .filter(|n| *n > 0)
            .map(|n| Duration::from_secs_f64(n as f64 / 1e7));
        Ok((
            format,
            Box::new(Reader {
                source,
                _apartment: apartment,
                rate,
                channels: format.channels,
                end: if matches!(kind, Container::Adts) {
                    None
                } else {
                    format.duration.map(|d| (d.as_secs_f64() * rate as f64).round() as i64)
                },
                position: 0,
                pending: None,
            }),
        ))
    }
}

/* === Private Functions === */

fn damaged(_: windows::core::Error) -> Error {
    Error::Damaged
}

/* === Tests === */
