//! Lets the programs started by the worker be stopped at any time.
use crate::fail::Fail;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::sync::{Mutex, PoisonError};

extern "C" { fn kill(pid: i32, signal: i32) -> i32; }
const SIGKILL: i32 = 9;

/// A handle for stopping one job. Shared between threads.
#[derive(Default)]
pub struct Stop { state: Mutex<State> }

#[derive(Default)]
struct State { stopped: bool, group: Option<i32> }

impl Stop {
    fn state(&self) -> std::sync::MutexGuard<'_, State> { self.state.lock().unwrap_or_else(PoisonError::into_inner) }

    pub fn stop(&self) {
        let mut s = self.state();
        s.stopped = true;
        // yt-dlp starts another program, so kill the whole group
        if let Some(group) = s.group { unsafe { kill(-group, SIGKILL) }; }
    }

    pub fn is_stopped(&self) -> bool { self.state().stopped }

    /// A sleep that ends as soon as a stop is requested
    pub fn sleep(&self, time: std::time::Duration) -> Result<(), Fail> {
        let end = std::time::Instant::now() + time;
        while std::time::Instant::now() < end { self.check()?; std::thread::sleep(std::time::Duration::from_millis(100)); }
        self.check()
    }

    pub fn check(&self) -> Result<(), Fail> { if self.is_stopped() { Err(Fail::Stopped) } else { Ok(()) } }

    /// Starts the command in its own process group. Doesn't start it if a stop was already requested.
    pub fn spawn(&self, command: &mut Command) -> Result<Running<'_>, Fail> {
        let mut s = self.state();
        if s.stopped { return Err(Fail::Stopped); }
        let child = command.process_group(0).spawn()?;
        s.group = Some(child.id() as i32);
        Ok(Running { child, stop: self })
    }
}

pub struct Running<'a> { pub child: Child, stop: &'a Stop }

impl Running<'_> {
    pub fn kill(&mut self) { unsafe { kill(-(self.child.id() as i32), SIGKILL) }; }

    pub fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        // Reap the child and clear its group under one lock. Otherwise a stop could kill an unrelated program that got the same number.
        // Poll in short steps, so a stop still works while waiting
        loop {
            let mut s = self.stop.state();
            if let Some(status) = self.child.try_wait()? { s.group = None; return Ok(status); }
            drop(s);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if self.stop.state().group.is_some() { self.kill(); let _ = self.wait(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn stop_ends_the_program_and_what_it_started() {
        let stop = Stop::default();
        let begin = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| { std::thread::sleep(Duration::from_millis(100)); stop.stop(); });
            let mut run = stop.spawn(Command::new("/bin/sh").args(["-c", "sleep 30 & wait"])).unwrap();
            assert!(!run.wait().unwrap().success());
        });
        assert!(begin.elapsed() < Duration::from_secs(5));
        assert!(matches!(stop.spawn(&mut Command::new("/usr/bin/true")), Err(Fail::Stopped)));
    }
}
