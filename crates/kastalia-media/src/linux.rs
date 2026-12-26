/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// GStreamer is optional. Only its stable C entry points cross this boundary.

#![expect(unsafe_code, reason = "The system GStreamer ABI is loaded at runtime.")]

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    ffi::{CString, c_char, c_void},
    fs::File,
    os::fd::AsRawFd,
    path::Path,
    ptr::null_mut,
    sync::OnceLock,
    time::Duration,
};

// Third Party Imports
use libloading::Library;

// Local Imports
use crate::{Container, Decoder, Error, Format, MAX_BYTES, Result};

/* === Constants === */

const TIME: i32 = 3;
const PULL_TIMEOUT_NS: u64 = 5_000_000_000;

/* === Macros === */

macro_rules! symbol {
    ($kind:expr, $lib:expr, $name:ident, $args:tt $(-> $ret:ty)?) => {
        *$lib.get::<unsafe extern "C" fn $args $(-> $ret)?>(concat!(stringify!($name), "\0").as_bytes())
            .map_err(|_| $kind.unavailable())?
    };
}

/* === Type Aliases === */

type Ptr = *mut c_void;

/* === Structs === */

struct Api {
    core: Library,
    app: Library,
}

struct Reader {
    api: &'static Api,
    kind: Container,
    pipeline: Ptr,
    sink: Ptr,
    _file: File,
    rate: u32,
    first: Option<Vec<f32>>,
    unref: unsafe extern "C" fn(Ptr),
    state: unsafe extern "C" fn(Ptr, i32) -> i32,
}

struct Sample(Ptr, unsafe extern "C" fn(Ptr));

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: The pipeline owns the elements and the sink lookup adds one reference.
        unsafe {
            (self.state)(self.pipeline, 1);
            if !self.sink.is_null() {
                (self.unref)(self.sink)
            }
            (self.unref)(self.pipeline);
        }
    }
}

impl Drop for Sample {
    fn drop(&mut self) {
        // SAFETY: A successful pull transfers one sample reference.
        unsafe { (self.1)(self.0) }
    }
}

impl Reader {
    fn pull(&self) -> Result<Option<(Format, Vec<f32>)>> {
        let core = &self.api.core;
        let app = &self.api.app;
        // SAFETY: These signatures follow GStreamer's C ABI. Caps, structure and
        // buffer are borrowed from the live sample. Extract copies at most size bytes.
        unsafe {
            let release = symbol!(self.kind, core, gst_sample_unref, (Ptr));
            let raw = symbol!(self.kind, app,gst_app_sink_try_pull_sample,(Ptr,u64)->Ptr)(self.sink, PULL_TIMEOUT_NS);
            if raw.is_null() {
                return if symbol!(self.kind, app,gst_app_sink_is_eos,(Ptr)->i32)(self.sink) != 0 { Ok(None) } else { Err(Error::Damaged) };
            }
            let sample = Sample(raw, release);
            let caps = symbol!(self.kind, core,gst_sample_get_caps,(Ptr)->Ptr)(sample.0);
            let buffer = symbol!(self.kind, core,gst_sample_get_buffer,(Ptr)->Ptr)(sample.0);
            if caps.is_null() || buffer.is_null() {
                return Err(Error::Damaged);
            }
            let fields = symbol!(self.kind, core,gst_caps_get_structure,(Ptr,u32)->Ptr)(caps, 0);
            let get = symbol!(self.kind, core,gst_structure_get_int,(Ptr,*const c_char,*mut i32)->i32);
            let (mut channels, mut rate) = (0, 0);
            if fields.is_null() || get(fields, c"channels".as_ptr(), &mut channels) == 0 || get(fields, c"rate".as_ptr(), &mut rate) == 0 {
                return Err(Error::Damaged);
            }
            let format = Format::new(channels as usize, rate as u32, None)?;
            let size = symbol!(self.kind, core,gst_buffer_get_size,(Ptr)->usize)(buffer);
            if size == 0 || size > MAX_BYTES || !size.is_multiple_of(4) {
                return Err(Error::Damaged);
            }
            let mut samples = vec![0f32; size / 4];
            if symbol!(self.kind, core,gst_buffer_extract,(Ptr,usize,Ptr,usize)->usize)(buffer, 0, samples.as_mut_ptr().cast(), size)
                != size
            {
                return Err(Error::Damaged);
            }
            Ok(Some((format, samples)))
        }
    }
}

impl Decoder for Reader {
    fn read(&mut self) -> Result<Option<Vec<f32>>> {
        if let Some(first) = self.first.take() {
            return Ok(Some(first));
        }
        Ok(self.pull()?.map(|(_, samples)| samples))
    }

    fn seek(&mut self, frame: u64) -> Result<u64> {
        let ns = (frame as f64 * 1e9 / self.rate as f64) as i64;
        // SAFETY: The pipeline remains referenced across the flushing accurate seek.
        unsafe {
            if symbol!(self.kind, self.api.core,gst_element_seek_simple,(Ptr,i32,u32,i64)->i32)(self.pipeline, TIME, 3, ns) == 0 {
                return Err(Error::Damaged);
            }
        }
        self.first = None;
        Ok(frame)
    }
}

/* === Public Functions === */

pub(super) fn open(path: &Path, kind: Container) -> Result<(Format, Box<dyn Decoder>)> {
    // GStreamer Registers Process-Wide Types During Initialization
    static API: OnceLock<Option<Api>> = OnceLock::new();
    let file = File::open(path)?;
    let description = CString::new(format!(
        "filesrc location=/proc/self/fd/{} ! decodebin caps=audio/x-raw ! audioconvert ! \
audio/x-raw,format=F32LE,layout=interleaved ! appsink name=pcm sync=false max-buffers=4",
        file.as_raw_fd()
    ))
    .map_err(|_| Error::Damaged)?;
    // SAFETY: The libraries remain resident. All symbols use the GStreamer 1.0
    // ABI and only the numeric file descriptor enters the pipeline description.
    unsafe {
        let api = API
            .get_or_init(|| {
                Some(Api {
                    core: Library::new("libgstreamer-1.0.so.0").ok()?,
                    app: Library::new("libgstapp-1.0.so.0").ok()?,
                })
            })
            .as_ref()
            .ok_or(kind.unavailable())?;
        let core = &api.core;
        if symbol!(kind, core,gst_init_check,(*mut i32,*mut *mut *mut c_char,*mut Ptr)->i32)(null_mut(), null_mut(), null_mut()) == 0 {
            return Err(kind.unavailable());
        }
        let unref = symbol!(kind, core, gst_object_unref, (Ptr));
        let state = symbol!(kind, core,gst_element_set_state,(Ptr,i32)->i32);
        let pipeline = symbol!(kind, core,gst_parse_launch,(*const c_char,*mut Ptr)->Ptr)(description.as_ptr(), null_mut());
        if pipeline.is_null() {
            return Err(kind.unavailable());
        }
        let mut reader = Reader {
            kind,
            pipeline,
            sink: null_mut(),
            _file: file,
            api,
            unref,
            state,
            rate: 0,
            first: None,
        };
        reader.sink = symbol!(kind, core,gst_bin_get_by_name,(Ptr,*const c_char)->Ptr)(pipeline, c"pcm".as_ptr());
        if reader.sink.is_null() || state(pipeline, 4) == 0 {
            return Err(kind.unavailable());
        }
        let (mut format, first) = reader.pull().map_err(|_| kind.unavailable())?.ok_or(kind.unavailable())?;
        reader.first = Some(first);
        reader.rate = format.rate;
        let mut ns = 0;
        if symbol!(kind, core,gst_element_query_duration,(Ptr,i32,*mut i64)->i32)(pipeline, TIME, &mut ns) != 0 && ns > 0 {
            format.duration = Some(Duration::from_nanos(ns as u64))
        }
        Ok((format, Box::new(reader)))
    }
}

/* === Private Functions === */

/* === Tests === */
