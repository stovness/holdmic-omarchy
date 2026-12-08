//! Input level of the source that feeds the microphone, for the meter.
//!
//! One long-lived record stream is kept for the life of the app and always
//! reads, whether the microphones are muted or not; the window decides what to
//! display. It is attached to the physical capture source (the one feeding a
//! filter-chain or remap source), because the virtual source is muted and
//! suspended when HoldMic is idle and would report silence on every press.
//!
//! Everything happens on the thread that owns the main loop. Teardown is
//! explicit and ordered: stream (callbacks cleared, disconnected, drained),
//! then context (disconnected, drained), then main loop. Dropping the context
//! while the main loop or the stream was still alive used to crash in
//! `pa_pdispatch_unregister_reply`.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use pulse::context::{Context, FlagSet as ContextFlagSet, State as ContextState};
use pulse::def::{BufferAttr, Retval};
use pulse::mainloop::standard::{IterateResult, Mainloop};
use pulse::sample::{Format, Spec};
use pulse::stream::{FlagSet as StreamFlagSet, PeekResult, State as StreamState, Stream};

/// Sample rate of the monitor stream.
const SAMPLE_RATE: u32 = 48_000;
/// Poll interval of the monitor thread.
const POLL: Duration = Duration::from_millis(10);
/// How often a peak is reported (25 Hz).
const REPORT: Duration = Duration::from_millis(40);
/// Chunk size requested from the server (40 ms).
const FRAGSIZE: u32 = SAMPLE_RATE / 25 * 2;
/// How long connecting and starting the stream may take.
const START_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a disconnect may take before we stop waiting for it.
const TEARDOWN_TIMEOUT: Duration = Duration::from_millis(500);
/// First retry delay after a failed connection.
const RETRY_MIN: Duration = Duration::from_millis(500);
/// Longest retry delay.
const RETRY_MAX: Duration = Duration::from_secs(8);

enum Cmd {
    /// Read this source (`None` = system default). Sent at startup and whenever
    /// the source list changes.
    Start { source: Option<String> },
    /// Tear everything down and stop the thread.
    Shutdown(Option<Sender<()>>),
}

/// Handle used by the engine.
#[derive(Clone)]
pub struct LevelHandle {
    tx: Sender<Cmd>,
}

impl LevelHandle {
    /// Start the monitor thread. `emit` receives peaks in 0..1.
    pub fn spawn<F>(emit: F) -> Self
    where
        F: Fn(f32) + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("holdmic-level".into())
            .spawn(move || run(rx, emit))
            .ok();
        Self { tx }
    }

    /// Read a source (None = the system default). Reopens the stream when the
    /// source changes; the monitor always reads, muted or not.
    pub fn start(&self, source: Option<String>) {
        let _ = self.tx.send(Cmd::Start { source });
    }

    /// Tear the audio objects down in order and wait for the thread to finish.
    pub fn shutdown(&self) {
        let (done_tx, done_rx) = mpsc::channel();
        if self.tx.send(Cmd::Shutdown(Some(done_tx))).is_ok() {
            let _ = done_rx.recv_timeout(Duration::from_secs(3));
        }
    }
}

fn run<F>(rx: Receiver<Cmd>, emit: F)
where
    F: Fn(f32) + Send + 'static,
{
    let mut source: Option<String> = None;
    let mut requested = false;
    let mut session: Option<Session> = None;
    let mut retry_at = Instant::now();
    let mut retry = RETRY_MIN;

    loop {
        match rx.recv_timeout(POLL) {
            Ok(Cmd::Start { source: next }) => {
                requested = true;
                if next != source {
                    source = next;
                    if let Some(old) = session.take() {
                        old.shutdown();
                    }
                    retry_at = Instant::now();
                    retry = RETRY_MIN;
                }
            }
            Ok(Cmd::Shutdown(done)) => {
                if let Some(session) = session.take() {
                    session.shutdown();
                }
                emit(0.0);
                if let Some(done) = done {
                    let _ = done.send(());
                }
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(session) = session.take() {
                    session.shutdown();
                }
                return;
            }
        }

        if requested && session.is_none() && Instant::now() >= retry_at {
            match Session::connect(source.as_deref()) {
                Ok(connected) => {
                    session = Some(connected);
                    retry = RETRY_MIN;
                }
                Err(_) => {
                    retry_at = Instant::now() + retry;
                    retry = (retry * 2).min(RETRY_MAX);
                    emit(0.0);
                }
            }
        }

        if let Some(current) = session.as_mut() {
            match current.pump() {
                Pump::Idle => {}
                Pump::Report(level) => emit(level),
                Pump::Failed => {
                    if let Some(failed) = session.take() {
                        failed.shutdown();
                    }
                    retry_at = Instant::now() + retry;
                    retry = (retry * 2).min(RETRY_MAX);
                    emit(0.0);
                }
            }
        }
    }
}

enum Pump {
    Idle,
    Report(f32),
    Failed,
}

/// One context, one stream, owned by the monitor thread.
struct Session {
    // Options so teardown can drop in dependency order: stream, context,
    // then main loop. Field order alone would drop the main loop first.
    mainloop: Option<Mainloop>,
    context: Option<Context>,
    stream: Option<Stream>,
    pending: f32,
    last_report: Instant,
}

impl Session {
    fn connect(source: Option<&str>) -> Result<Self, String> {
        let mut mainloop = Mainloop::new().ok_or("cannot create the level main loop")?;
        let mut context =
            Context::new(&mainloop, "HoldMic level").ok_or("cannot create the level context")?;
        context
            .connect(None, ContextFlagSet::NOFLAGS, None)
            .map_err(|err| format!("cannot connect for levels: {err}"))?;
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            pump_once(&mut mainloop)?;
            match context.get_state() {
                ContextState::Ready => break,
                ContextState::Failed | ContextState::Terminated => {
                    return Err("the level context failed".to_string())
                }
                _ => {}
            }
            if Instant::now() >= deadline {
                return Err("timed out connecting the level stream".to_string());
            }
        }

        let mut session = Self {
            mainloop: Some(mainloop),
            context: Some(context),
            stream: None,
            pending: 0.0,
            last_report: Instant::now() - REPORT,
        };
        session.open_stream(source)?;
        Ok(session)
    }

    fn open_stream(&mut self, source: Option<&str>) -> Result<(), String> {
        let Some(context) = self.context.as_mut() else {
            return Err("the level context is gone".to_string());
        };
        let spec = Spec {
            format: Format::S16le,
            channels: 1,
            rate: SAMPLE_RATE,
        };
        let mut stream = Stream::new(context, "HoldMic level", &spec, None)
            .ok_or("cannot create the level stream")?;
        let attr = BufferAttr {
            maxlength: u32::MAX,
            tlength: u32::MAX,
            prebuf: u32::MAX,
            minreq: u32::MAX,
            fragsize: FRAGSIZE,
        };
        // Stay on this source even if it is not the default, and ask the
        // server for low latency on it.
        stream
            .connect_record(
                source,
                Some(&attr),
                StreamFlagSet::DONT_MOVE | StreamFlagSet::ADJUST_LATENCY,
            )
            .map_err(|err| format!("cannot record for levels: {err}"))?;

        let Some(mainloop) = self.mainloop.as_mut() else {
            return Err("the level main loop is gone".to_string());
        };
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            match stream.get_state() {
                StreamState::Ready => break,
                StreamState::Failed | StreamState::Terminated => {
                    return Err("the level stream failed".to_string())
                }
                _ => {}
            }
            pump_once(mainloop)?;
            if Instant::now() >= deadline {
                return Err("timed out starting the level stream".to_string());
            }
        }
        self.stream = Some(stream);
        Ok(())
    }

    /// Pump the stream. Reports a peak about 25 times a second.
    fn pump(&mut self) -> Pump {
        let Some(mainloop) = self.mainloop.as_mut() else {
            return Pump::Failed;
        };
        match mainloop.iterate(false) {
            IterateResult::Success(_) => {}
            IterateResult::Quit(_) | IterateResult::Err(_) => return Pump::Failed,
        }
        if let Some(context) = self.context.as_ref() {
            if matches!(
                context.get_state(),
                ContextState::Failed | ContextState::Terminated
            ) {
                return Pump::Failed;
            }
        }
        if let Some(stream) = self.stream.as_mut() {
            match stream.get_state() {
                StreamState::Failed | StreamState::Terminated => return Pump::Failed,
                _ => {}
            }
            if let Ok(PeekResult::Data(bytes)) = stream.peek() {
                self.pending = self.pending.max(peak_of(bytes));
                let _ = stream.discard();
            }
        }
        if self.last_report.elapsed() >= REPORT {
            self.last_report = Instant::now();
            let level = self.pending;
            self.pending = 0.0;
            return Pump::Report(level);
        }
        Pump::Idle
    }

    /// Remove the stream's callbacks, disconnect it and let the server finish.
    fn close_stream(&mut self, mut stream: Stream) {
        stream.set_read_callback(None);
        stream.set_state_callback(None);
        stream.set_overflow_callback(None);
        stream.set_underflow_callback(None);
        stream.set_latency_update_callback(None);
        stream.set_moved_callback(None);
        stream.set_suspended_callback(None);
        let _ = stream.disconnect();
        let deadline = Instant::now() + TEARDOWN_TIMEOUT;
        while stream.get_state() != StreamState::Terminated && Instant::now() < deadline {
            if let Some(mainloop) = self.mainloop.as_mut() {
                let _ = mainloop.iterate(false);
            }
            thread::sleep(Duration::from_millis(2));
        }
        drop(stream);
    }

    /// Ordered teardown, on the thread that owns the main loop.
    fn shutdown(mut self) {
        self.teardown();
    }

    fn teardown(&mut self) {
        if let Some(stream) = self.stream.take() {
            self.close_stream(stream);
        }
        if let Some(mut context) = self.context.take() {
            context.disconnect();
            let deadline = Instant::now() + TEARDOWN_TIMEOUT;
            while context.get_state() != ContextState::Terminated && Instant::now() < deadline {
                if let Some(mainloop) = self.mainloop.as_mut() {
                    let _ = mainloop.iterate(false);
                }
                thread::sleep(Duration::from_millis(2));
            }
            drop(context);
        }
        if let Some(mut mainloop) = self.mainloop.take() {
            mainloop.quit(Retval(0));
            drop(mainloop);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Safety net: the stream must never outlive the context, and the
        // context must never outlive the loop.
        self.stream.take();
        self.context.take();
        self.mainloop.take();
    }
}

fn pump_once(mainloop: &mut Mainloop) -> Result<(), String> {
    match mainloop.iterate(false) {
        IterateResult::Success(_) => {
            thread::sleep(Duration::from_millis(2));
            Ok(())
        }
        IterateResult::Quit(_) => Err("the level main loop quit".to_string()),
        IterateResult::Err(err) => Err(format!("level main loop error: {err}")),
    }
}

/// Peak amplitude of S16LE samples, in 0..1.
fn peak_of(bytes: &[u8]) -> f32 {
    let mut peak: i32 = 0;
    for chunk in bytes.as_chunks::<2>().0 {
        let sample = i32::from(i16::from_le_bytes(*chunk)).abs();
        peak = peak.max(sample);
    }
    (peak as f32 / f32::from(i16::MAX)).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(values: &[i16]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn peak_of_silence_is_zero() {
        assert_eq!(peak_of(&samples(&[0, 0, 0])), 0.0);
        assert_eq!(peak_of(&[]), 0.0);
    }

    #[test]
    fn peak_finds_the_loudest_sample() {
        let level = peak_of(&samples(&[0, 1000, -16_384, 42]));
        assert!((level - 0.5).abs() < 0.001, "{level}");
    }

    #[test]
    fn peak_is_capped() {
        assert_eq!(peak_of(&samples(&[i16::MIN])), 1.0);
        assert!(peak_of(&samples(&[i16::MAX])) <= 1.0);
    }

    /// Cork/uncork are gone: the stream always reads. This exercises repeated
    /// connect/teardown and source changes, the paths that used to crash and go
    /// quiet. Skips where no audio server answers.
    #[test]
    fn stress_reopen_and_teardown() {
        let Ok(mut session) = Session::connect(None) else {
            eprintln!("skipping level stress test: no audio server");
            return;
        };
        for _ in 0..100 {
            let _ = session.pump();
        }
        for _ in 0..25 {
            let Ok(mut fresh) = Session::connect(None) else {
                break;
            };
            for _ in 0..5 {
                let _ = fresh.pump();
            }
            fresh.shutdown();
        }
        session.shutdown();
    }
}
