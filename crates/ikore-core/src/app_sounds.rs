//! What the app plays, and when it stays quiet (`N116`, `I36`). The sounds themselves are in
//! `ikore-voice`; this is the developer's choice and the one rule: nothing is played while a
//! note is being dictated or its own earcon is sounding (`N227`).

pub use ikore_voice::app_sound::{AppSound, Volume};
use serde::{Deserialize, Serialize};

use crate::persistence_service::{ActivityKind, PersistenceService, PersistenceServiceError};
use crate::voice::VoiceService;

const SETTINGS_KEY: &str = "ui.sounds.v1";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundVolume {
    Low,
    #[default]
    Medium,
    High,
}

impl SoundVolume {
    pub const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];

    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }
}

impl From<SoundVolume> for Volume {
    fn from(volume: SoundVolume) -> Self {
        match volume {
            SoundVolume::Low => Self::Low,
            SoundVolume::Medium => Self::Medium,
            SoundVolume::High => Self::High,
        }
    }
}

/// The developer's choice; every sound starts on, at medium volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SoundSettings {
    pub enabled: bool,
    pub volume: SoundVolume,
    pub checkpoint: bool,
    pub finished: bool,
    pub handoff: bool,
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            volume: SoundVolume::default(),
            checkpoint: true,
            finished: true,
            handoff: true,
        }
    }
}

impl SoundSettings {
    pub fn plays(&self, sound: AppSound) -> bool {
        self.enabled
            && match sound {
                AppSound::Checkpoint => self.checkpoint,
                AppSound::Finished => self.finished,
                AppSound::Handoff => self.handoff,
            }
    }

    pub fn set(&mut self, sound: AppSound, on: bool) {
        match sound {
            AppSound::Checkpoint => self.checkpoint = on,
            AppSound::Finished => self.finished = on,
            AppSound::Handoff => self.handoff = on,
        }
    }
}

/// The one sound for things that happened together: what asks for the developer wins, then what
/// ended. A reminder is written, never heard: only the three events have a sound.
pub fn sound_of(events: impl IntoIterator<Item = ActivityKind>) -> Option<AppSound> {
    events
        .into_iter()
        .filter_map(|kind| match kind {
            ActivityKind::CheckpointCreated => Some((0, AppSound::Checkpoint)),
            ActivityKind::ExecutionCompleted => Some((1, AppSound::Finished)),
            ActivityKind::Handoff => Some((2, AppSound::Handoff)),
            ActivityKind::CheckpointWaiting | ActivityKind::ScheduleStarted => None,
        })
        .min_by_key(|(order, _)| *order)
        .map(|(_, sound)| sound)
}

impl PersistenceService {
    /// A damaged choice reads as the default one.
    pub fn sound_settings(&self) -> SoundSettings {
        self.get_ui_preference(SETTINGS_KEY)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save_sound_settings(
        &self,
        settings: &SoundSettings,
    ) -> Result<(), PersistenceServiceError> {
        let text = serde_json::to_string(settings)
            .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
        self.set_ui_preference(SETTINGS_KEY, &text)
    }
}

impl VoiceService {
    /// Plays a sound of the app unless the developer is dictating. Says whether it played.
    pub fn play_app_sound(&self, sound: AppSound, volume: SoundVolume) -> bool {
        !self.is_listening_to_the_developer() && ikore_voice::app_sound::play(sound, volume.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn things_that_happen_together_make_one_sound_and_a_reminder_makes_none() {
        use ActivityKind::{
            CheckpointCreated, CheckpointWaiting, ExecutionCompleted, Handoff, ScheduleStarted,
        };
        assert_eq!(
            sound_of([Handoff, ExecutionCompleted, CheckpointCreated]),
            Some(AppSound::Checkpoint)
        );
        assert_eq!(
            sound_of([Handoff, ExecutionCompleted]),
            Some(AppSound::Finished)
        );
        assert_eq!(sound_of([Handoff]), Some(AppSound::Handoff));
        assert_eq!(sound_of([CheckpointWaiting, ScheduleStarted]), None);
    }

    #[test]
    #[allow(clippy::unwrap_used, reason = "A temporary database keeps the choice.")]
    fn the_choice_is_kept_and_silence_covers_every_sound() {
        let dir = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(dir.path()).unwrap();
        let mut settings = service.sound_settings();
        assert!(AppSound::ALL.iter().all(|sound| settings.plays(*sound)));
        settings.set(AppSound::Handoff, false);
        settings.volume = SoundVolume::Low;
        service.save_sound_settings(&settings).unwrap();
        let read = service.sound_settings();
        assert_eq!(read, settings);
        assert!(!read.plays(AppSound::Handoff) && read.plays(AppSound::Finished));
        settings.enabled = false;
        assert!(AppSound::ALL.iter().all(|sound| !settings.plays(*sound)));
        service.set_ui_preference(SETTINGS_KEY, "not json").unwrap();
        assert_eq!(service.sound_settings(), SoundSettings::default());
    }
}
