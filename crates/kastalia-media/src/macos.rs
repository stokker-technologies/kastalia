/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Extended Audio File services convert system codecs to interleaved floats.

#![expect(unsafe_code, reason = "AudioToolbox uses the Core Audio C ABI.")]

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr::{NonNull, null_mut},
};

// Third Party Imports
use objc2_audio_toolbox::*;
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked, kAudioFormatLinearPCM,
};
use objc2_core_foundation::CFURL;

// Local Imports
use crate::{Container, Decoder, Error, Format, Result};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

struct Reader {
    file: AudioFileID,
    ext: ExtAudioFileRef,
    channels: u32,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: Wrapping borrows the file. Dispose the wrapper before closing it.
        unsafe {
            if !self.ext.is_null() {
                ExtAudioFileDispose(self.ext);
            }
            AudioFileClose(self.file);
        }
    }
}

impl Decoder for Reader {
    fn read(&mut self) -> Result<Option<Vec<f32>>> {
        let mut count = 2048u32;
        let mut samples = vec![0f32; count as usize * self.channels as usize];
        let mut buffers = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: self.channels,
                mDataByteSize: count * self.channels * 4,
                mData: samples.as_mut_ptr().cast(),
            }],
        };
        // SAFETY: One packed buffer holds count frames at the configured channel count.
        if unsafe { ExtAudioFileRead(self.ext, NonNull::from(&mut count), NonNull::from(&mut buffers)) } != 0 || count > 2048 {
            return Err(Error::Damaged);
        }
        samples.truncate(count as usize * self.channels as usize);
        Ok((count > 0).then_some(samples))
    }

    fn seek(&mut self, frame: u64) -> Result<u64> {
        let mut position = 0;
        // SAFETY: The file is open and position is writable for the call.
        unsafe {
            if ExtAudioFileSeek(self.ext, frame.try_into().map_err(|_| Error::Damaged)?) != 0
                || ExtAudioFileTell(self.ext, NonNull::from(&mut position)) != 0
            {
                return Err(Error::Damaged);
            }
        }
        position.try_into().map_err(|_| Error::Damaged)
    }
}

/* === Public Functions === */

pub(super) fn open(path: &Path, kind: Container) -> Result<(Format, Box<dyn Decoder>)> {
    let hint = match kind {
        Container::Adts => kAudioFileAAC_ADTSType,
        Container::M4a => kAudioFileM4AType,
        Container::Mp4 => kAudioFileMPEG4Type,
    };
    let path = path.canonicalize()?;
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: The URL copies the path. All property pointers address the exact
    // scalar or stream description requested and the reader owns both handles.
    unsafe {
        let url = CFURL::from_file_system_representation(None, bytes.as_ptr(), bytes.len() as isize, false).ok_or(Error::Damaged)?;
        let mut file = null_mut();
        if AudioFileOpenURL(&url, AudioFilePermissions::ReadPermission, hint, NonNull::from(&mut file)) != 0 {
            return Err(Error::NotAudio);
        }
        let mut reader = Reader { file, ext: null_mut(), channels: 0 };
        if ExtAudioFileWrapAudioFileID(file, false, NonNull::from(&mut reader.ext)) != 0 {
            return Err(kind.unavailable());
        }
        let mut spec: AudioStreamBasicDescription = std::mem::zeroed();
        let mut size = size_of::<AudioStreamBasicDescription>() as u32;
        if ExtAudioFileGetProperty(
            reader.ext,
            kExtAudioFileProperty_FileDataFormat,
            NonNull::from(&mut size),
            NonNull::from(&mut spec).cast(),
        ) != 0
        {
            return Err(Error::Damaged);
        }
        let mut length = 0i64;
        let mut len_size = 8;
        let known = ExtAudioFileGetProperty(
            reader.ext,
            kExtAudioFileProperty_FileLengthFrames,
            NonNull::from(&mut len_size),
            NonNull::from(&mut length).cast(),
        ) == 0
            && length > 0;
        reader.channels = spec.mChannelsPerFrame;
        let format = Format::new(reader.channels as usize, spec.mSampleRate as u32, known.then_some(length as u64))?;
        spec.mFormatID = kAudioFormatLinearPCM;
        spec.mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked;
        spec.mFramesPerPacket = 1;
        spec.mBitsPerChannel = 32;
        spec.mBytesPerFrame = 4 * reader.channels;
        spec.mBytesPerPacket = spec.mBytesPerFrame;
        if ExtAudioFileSetProperty(reader.ext, kExtAudioFileProperty_ClientDataFormat, size, NonNull::from(&mut spec).cast()) != 0 {
            return Err(kind.unavailable());
        }
        Ok((format, Box::new(reader)))
    }
}

/* === Private Functions === */

/* === Tests === */
