//! Where the music plays: on this computer, or on another device.

use std::cell::RefCell;
use tokio::sync::broadcast;
use ytmusic_audio::{AudioCommand, AudioEngine, AudioEvent, VideoScreen};
use ytmusic_cast::{Order, Player, Song};

pub struct Output {
    engine: AudioEngine,
    /// The other device, while one plays.
    device: RefCell<Option<Player>>,
}

impl Output {
    pub fn new() -> Self {
        Self {
            engine: AudioEngine::new(),
            device: RefCell::default(),
        }
    }

    /// Takes the music there, or back with nothing. Returns the device that played until now, which stops when
    /// that is dropped.
    pub fn play_on(&self, device: Option<Player>) -> Option<Player> {
        if device.is_some() {
            self.engine.send(AudioCommand::PreloadNext(None));
            self.engine.send(AudioCommand::Stop);
        }
        self.device.replace(device)
    }

    pub fn send(&self, command: AudioCommand) {
        let device = self.device.borrow();
        let Some(device) = device.as_ref() else {
            self.engine.send(command);
            return;
        };
        device.send(match command {
            AudioCommand::Play => Order::Play,
            AudioCommand::Pause => Order::Pause,
            AudioCommand::Stop => Order::Stop,
            AudioCommand::Seek { secs, .. } => Order::Seek(secs),
            AudioCommand::SetVolume(level) => Order::SetVolume(level),
            AudioCommand::SetMuted(is_muted) => Order::SetMuted(is_muted),
            // A device gets its songs through `load_there`, one after the other
            AudioCommand::Load { .. } | AudioCommand::PreloadNext(_) => return,
            // How it sounds here once the music is back
            here => {
                self.engine.send(here);
                return;
            }
        });
    }

    pub fn load_there(&self, song: Song) {
        if let Some(device) = self.device.borrow().as_ref() {
            device.send(Order::Load(Box::new(song)));
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AudioEvent> {
        self.engine.subscribe()
    }

    /// How often the song was sent elsewhere where it plays now.
    pub fn seeks(&self) -> u64 {
        let device = self.device.borrow();
        device
            .as_ref()
            .map_or_else(|| self.engine.seeks(), Player::seeks)
    }

    pub fn screen(&self) -> VideoScreen {
        self.engine.screen()
    }
}
