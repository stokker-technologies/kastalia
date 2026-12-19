/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Signalsmith Stretch on the decoding thread.

#![expect(unsafe_code, reason = "Signalsmith Stretch uses a C ABI.")]

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{ffi::c_void, ptr::NonNull};

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

type Stereo = [f32; 2];

/* === Structs === */

pub(crate) struct Stretch {
    handle: NonNull<c_void>,
    speed: f32,
    lead: usize,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Stretch {
    pub(crate) fn new(rate: u32, speed: f32) -> Self {
        assert!((8000..=384000).contains(&rate) && (0.5..=3.).contains(&speed));
        // SAFETY: The wrapper constructs an owned stereo processor at a supported rate.
        let handle = NonNull::new(unsafe { kastalia_stretch_new(rate as f32) }).unwrap();
        // SAFETY: The fresh processor is live and speed is finite and positive.
        let lead = unsafe { kastalia_stretch_seek_length(handle.as_ptr(), speed) };
        Self {
            handle,
            speed,
            lead: lead.try_into().unwrap(),
        }
    }

    pub(crate) fn lead(&self) -> usize {
        self.lead
    }

    pub(crate) fn seek(&mut self, input: &[Stereo]) {
        assert_eq!(input.len(), self.lead);
        // SAFETY: The exclusive processor reads exactly the required stereo prefix.
        unsafe { kastalia_stretch_seek(self.handle.as_ptr(), input.as_ptr(), frames(input)) }
    }

    pub(crate) fn process(&mut self, input: &[Stereo], output: &mut [Stereo]) {
        // SAFETY: The disjoint stereo slices cover both counts and remain live throughout the call.
        unsafe { kastalia_stretch_process(self.handle.as_ptr(), input.as_ptr(), frames(input), output.as_mut_ptr(), frames(output)) }
    }

    pub(crate) fn flush(&mut self, output: &mut [Stereo]) {
        // SAFETY: The exclusive slice covers the entire tail and speed was checked at construction.
        unsafe { kastalia_stretch_flush(self.handle.as_ptr(), output.as_mut_ptr(), frames(output), self.speed) }
    }
}

impl Drop for Stretch {
    fn drop(&mut self) {
        // SAFETY: This is the sole owner of the pointer returned by kastalia_stretch_new.
        unsafe { kastalia_stretch_free(self.handle.as_ptr()) }
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn frames(slice: &[Stereo]) -> i32 {
    assert!(!slice.is_empty() && slice.len() <= 384000);
    slice.len() as i32
}

// SAFETY: The declarations match stretch.cpp and stereo arrays have contiguous float layout.
unsafe extern "C" {
    fn kastalia_stretch_new(rate: f32) -> *mut c_void;
    fn kastalia_stretch_free(handle: *mut c_void);
    fn kastalia_stretch_seek_length(handle: *const c_void, speed: f32) -> i32;
    fn kastalia_stretch_seek(handle: *mut c_void, input: *const Stereo, count: i32);
    fn kastalia_stretch_process(handle: *mut c_void, input: *const Stereo, count: i32, output: *mut Stereo, length: i32);
    fn kastalia_stretch_flush(handle: *mut c_void, output: *mut Stereo, length: i32, speed: f32);
}
