//! A simulated clock around the engine and the fake audio layer.
#![allow(dead_code)]

use audiolock_engine::activity::{LogAction, LogEntry};
use audiolock_engine::fake::FakeAudio;
use audiolock_engine::notify::Notice;
use audiolock_engine::*;

pub struct Sim {
    pub engine: Engine,
    pub audio: FakeAudio,
    pub now: Now,
    pub notices: Vec<Notice>,
    pub log: Vec<LogEntry>,
    pub saves: usize,
}

impl Sim {
    /// Starts the engine on `audio` with events from the setup discarded.
    pub fn start(audio: FakeAudio, settings: Settings) -> Self {
        audio.state().events.clear();
        let engine = Engine::new(
            Box::new(audio.clone()),
            Box::new(audio.clone()),
            settings,
            None,
        );
        let mut sim = Self {
            engine,
            audio,
            now: Now {
                mono: 1_000_000,
                wall: 1_700_000_000_000,
                local_offset: 0,
            },
            notices: Vec::new(),
            log: Vec::new(),
            saves: 0,
        };
        sim.engine.start(sim.now);
        sim.settle();
        sim
    }

    /// Delivers queued audio events and collects what the engine produced.
    pub fn settle(&mut self) {
        loop {
            let event = self.audio.state().events.pop_front();
            let Some(event) = event else { break };
            self.engine.handle(event, self.now);
        }
        for output in self.engine.take_outputs() {
            match output {
                Output::Notice(n) => self.notices.push(n),
                Output::Log(e) => self.log.push(e),
                Output::Save => self.saves += 1,
                Output::Diag(_) => {}
            }
        }
    }

    /// Runs time forward, stopping at every deadline the engine asks for.
    pub fn run(&mut self, ms: u64) {
        self.settle();
        let end = self.now.mono + ms;
        loop {
            let next = self
                .engine
                .next_deadline()
                .unwrap_or(end)
                .clamp(self.now.mono, end);
            self.advance_to(next);
            self.engine.tick(self.now);
            self.settle();
            if next == end && self.engine.next_deadline().is_none_or(|d| d > end) {
                break;
            }
        }
    }

    fn advance_to(&mut self, mono: u64) {
        self.now.wall += (mono - self.now.mono) as i64;
        self.now.mono = mono;
    }

    pub fn command(&mut self, command: Command) {
        self.engine.command(command, self.now);
        self.settle();
    }

    pub fn system(&mut self, event: SystemEvent) {
        self.engine.system(event, self.now);
        self.settle();
    }

    pub fn actions(&self) -> Vec<LogAction> {
        self.log.iter().map(|e| e.action).collect()
    }

    pub fn snapshot(&mut self) -> state::Snapshot {
        self.engine.snapshot(self.now, 0, false)
    }
}

/// A headset and speakers, with the headset as default for both flows.
pub fn desk() -> FakeAudio {
    let audio = FakeAudio::new();
    audio.add(Flow::Output, "out-headset", "Headphones (HyperX Cloud II)");
    audio.add(Flow::Output, "out-speakers", "Speakers (Realtek)");
    audio.add(Flow::Mic, "mic-headset", "Microphone (HyperX Cloud II)");
    audio.add(Flow::Mic, "mic-webcam", "Microphone (Webcam)");
    audio
}

pub fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.001
}
