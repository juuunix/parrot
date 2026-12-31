//! Downloads the model when the app asks, and reports its state.
use super::{Hub, Inside, StayAwake};
use crate::fail::{Fail, Why};
use crate::setup;
use std::sync::PoisonError;
use std::time::{Duration, Instant};
use parrot_core::json::{obj, Json};
use parrot_core::log::{request_id, Level};
use parrot_core::model::MODEL_NAME;

impl Hub {
    pub(super) fn has_model(&self) -> bool { setup::is_ready(&self.files) }

    pub(super) fn setup_view(&self, s: &Inside) -> Json {
        let (ready, got) = (self.has_model(), setup::got(&self.files));
        let state = if ready { "ready" } else if s.getting { "downloading" } else if got > 0 || s.get_failed.is_some() { "stopped" } else { "none" };
        let model = obj([("name", MODEL_NAME.into()), ("size", setup::size().into())]);
        obj([("ready", ready.into()), ("state", state.into()), ("size", setup::size().into()), ("got", got.into()),
            ("failure", s.get_failed.map(Why::to_json).into()), ("models", vec![model].into()),
            ("library", self.files.library().to_string_lossy().into_owned().into())])
    }

    pub(super) fn tell_setup(&self, s: &Inside) { s.tell("setup.changed", self.setup_view(s)); }

    /// Only marks the download as wanted. `run_setup` does the work
    pub(super) fn start_setup(&self) -> Json {
        let mut s = self.lock();
        if !self.has_model() && !s.getting {
            s.getting = true;
            s.get_failed = None;
            self.wake.notify_all();
        }
        self.tell_setup(&s);
        self.setup_view(&s)
    }

    /// Downloads the model when the app asks. If the app goes away, stops and keeps what it has.
    pub fn run_setup(&self) {
        loop {
            let mut s = self.lock();
            while !s.getting && !s.closing { s = self.wake.wait_timeout(s, Duration::from_secs(1)).unwrap_or_else(PoisonError::into_inner).0; }
            if s.closing { return; }
            drop(s);
            let request = request_id().unwrap_or_default();
            self.log.write(Level::Info, "setup.started", &request, obj([("got", setup::got(&self.files).into())]));
            let _awake = StayAwake::start();
            let mut told = Instant::now();
            let done = setup::download(&self.files, &mut |_| {
                let s = self.lock();
                if told.elapsed() > Duration::from_millis(300) { told = Instant::now(); self.tell_setup(&s); }
                s.getting && !s.closing
            });
            let mut s = self.lock();
            s.getting = false;
            match done {
                Ok(()) => self.log.write(Level::Info, "setup.finished", &request, obj([])),
                Err(Fail::Stopped) => self.log.write(Level::Info, "setup.stopped", &request, obj([("got", setup::got(&self.files).into())])),
                Err(Fail::Because(why, detail)) => {
                    s.get_failed = Some(why);
                    self.log.write(Level::Warn, why.event().unwrap_or("setup.failed"), &request, obj([("detail", detail.into())]));
                }
            }
            self.tell_setup(&s);
            self.wake.notify_all();
        }
    }
}
