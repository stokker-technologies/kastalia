/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Playback and recording information for one window.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::problem::Problem;
use kastalia_domain::{File, NodeId};

/* === Structs === */

#[derive(Default)]
pub(crate) struct MediaPlayer {}

/* === Implementations === */

impl MediaPlayer {
    pub(crate) fn close(&mut self, _: &mut Context<Self>) {}
    pub(crate) fn forget(&mut self, _: &str) {}
    pub(crate) fn duration_label(&self, _: &File) -> Option<String> {
        None
    }
}

impl Outliner {
    pub(crate) fn check_recording(&self, _: &mut Context<Self>) {}
    pub(crate) fn compact_player(&self, _: &mut Context<Self>) -> Option<AnyElement> {
        None
    }
    pub(crate) fn recording_problem(&self, _: &File, _: PathBuf, _: &mut Context<Self>) -> Option<Problem> {
        None
    }
    pub(crate) fn audio_tile(&self, _: NodeId, _: File, _: &mut Context<Self>) -> AnyElement {
        div().into_any_element()
    }
}

/* === Public Functions === */

pub(crate) fn audio(_: &File) -> bool {
    false
}
pub(crate) fn video(_: &File) -> bool {
    false
}
