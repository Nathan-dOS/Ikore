//! The same calls where there is no Windows to answer them.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::{Frame, Source, State};

const WHY: &str = "Only Windows plays and renders this type";

pub struct Player;

impl Player {
    pub fn open(_: Source, _: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        Err(WHY.into())
    }

    pub fn state(&self) -> State {
        State::default()
    }

    pub fn play(&self) {}
    pub fn pause(&self) {}
    pub fn seek(&self, _: Duration) {}
    pub fn volume(&self, _: f32) {}
    pub fn rate(&self, _: f32) {}
    pub fn repeat(&self, _: bool) {}
    pub fn room(&self, _: u32, _: u32) {}

    pub fn frame(&self) -> Option<Frame> {
        None
    }
}

pub fn peaks(_: &Source, _: usize, _: &AtomicBool) -> Result<Vec<f32>, String> {
    Err(WHY.into())
}

pub struct Document;

impl Document {
    pub fn open(_: &Source) -> Result<Self, String> {
        Err(WHY.into())
    }

    pub fn pages(&self) -> &[(f32, f32)] {
        &[]
    }

    pub fn page(&self, _: usize, _: u32) -> Result<Vec<u8>, String> {
        Err(WHY.into())
    }
}
