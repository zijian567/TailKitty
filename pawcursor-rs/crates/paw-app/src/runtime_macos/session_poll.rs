//! The periodic window list query and AppKit transactions synchronize on
//! the same WindowServer connection, even on separate threads. Keep the
//! missed-notification check on a separate connection in a headless copy
//! of this executable. Explicit notifications, startup and suspended states
//! still query synchronously before drawing.
use super::{query_macos_displays_asleep, query_macos_session_lock_state};
use objc2::rc::autoreleasepool;
use paw_platform::OsSessionLockState;
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

type State = (OsSessionLockState, Option<bool>);
const UNKNOWN: State = (OsSessionLockState::Unavailable, None);
const PERIOD: Duration = Duration::from_millis(250);

fn query() -> State {
    (
        query_macos_session_lock_state(),
        query_macos_displays_asleep(),
    )
}

// Only a lock flag, a display flag and the helper's footprint cross the
// anonymous pipes. No window names, event data or application IPC endpoint.
const QUERY: u8 = b'?';
const REPLY_BYTES: usize = 10;

fn encode((lock, asleep): State, mib: f64) -> [u8; REPLY_BYTES] {
    let mut bytes = [0; REPLY_BYTES];
    bytes[0] = match lock {
        OsSessionLockState::Locked => 1,
        OsSessionLockState::Unlocked => 2,
        OsSessionLockState::Unavailable => 0,
    };
    bytes[1] = match asleep {
        Some(true) => 1,
        Some(false) => 2,
        None => 0,
    };
    bytes[2..].copy_from_slice(&mib.to_ne_bytes());
    bytes
}

fn decode(bytes: [u8; REPLY_BYTES]) -> (State, f64) {
    let lock = match bytes[0] {
        1 => OsSessionLockState::Locked,
        2 => OsSessionLockState::Unlocked,
        _ => OsSessionLockState::Unavailable,
    };
    let asleep = match bytes[1] {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    };
    (
        (lock, asleep),
        f64::from_ne_bytes(bytes[2..].try_into().unwrap()),
    )
}

/// No application, tray, event monitors or audio objects in the helper.
/// A closed pipe (including parent termination) ends the loop.
pub(crate) fn serve_session_queries() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut request = [0];
    while input.read(&mut request)? == 1 && request[0] == QUERY {
        let state = autoreleasepool(|_| query());
        let mib = crate::process_phys_footprint_mib().unwrap_or_default();
        output.write_all(&encode(state, mib))?;
        output.flush()?;
    }
    Ok(())
}

struct Worker {
    request: SyncSender<u64>,
    response: Receiver<(u64, State, f64)>,
}

impl Worker {
    fn spawn() -> Option<Self> {
        let (request, requests) = sync_channel(1);
        let (responses, response) = sync_channel(1);
        // Spawn lazily, outside the frame path. Only one request may be in
        // flight. Benchmarks with live polling disabled never start a helper.
        std::thread::Builder::new()
            .name("paw-session-poll".into())
            .spawn(move || -> io::Result<()> {
                let Ok(mut epoch) = requests.recv() else {
                    return Ok(());
                };
                let mut child = Command::new(std::env::current_exe()?)
                    .arg("--session-observer")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()?;
                let mut reply = [0; REPLY_BYTES];
                let mut input = child.stdin.take().unwrap();
                let mut output = child.stdout.take().unwrap();
                loop {
                    if input.write_all(&[QUERY]).is_err() || output.read_exact(&mut reply).is_err()
                    {
                        break;
                    }
                    let (state, mib) = decode(reply);
                    if responses.send((epoch, state, mib)).is_err() {
                        break;
                    }
                    match requests.recv() {
                        Ok(next) => epoch = next,
                        Err(_) => break,
                    }
                }
                drop(input);
                child.wait()?;
                Ok(())
            })
            .ok()?;
        Some(Self { request, response })
    }
}

pub(super) struct SessionPoll {
    worker: Option<Worker>,
    last_request: Instant,
    epoch: u64,
    pending: bool,
    fallback: Option<State>,
    pub samples: usize,
    pub peak_mib: f64,
}

impl SessionPoll {
    pub(super) fn new() -> Self {
        Self {
            worker: Worker::spawn(),
            last_request: Instant::now(),
            epoch: 0,
            pending: false,
            fallback: None,
            samples: 0,
            peak_mib: 0.,
        }
    }

    pub(super) fn read(&mut self, immediate: bool) -> State {
        let fallback = self.fallback.take();
        if immediate {
            // A reply dispatched before a sleep/lock transition cannot clear it.
            self.epoch = self.epoch.wrapping_add(1);
            self.last_request = Instant::now();
            return query();
        }
        if self.pending {
            if let Some(worker) = &self.worker {
                match worker.response.try_recv() {
                    Ok((epoch, state, mib)) => {
                        self.peak_mib = self.peak_mib.max(mib);
                        self.samples += 1;
                        self.pending = false;
                        if epoch == self.epoch {
                            return state;
                        }
                    }
                    Err(TryRecvError::Empty) => return UNKNOWN,
                    Err(TryRecvError::Disconnected) => {
                        self.worker = None;
                        self.pending = false;
                    }
                }
            }
        }
        fallback.unwrap_or(UNKNOWN)
    }

    pub(super) fn after_frame(&mut self) {
        if self.pending || self.last_request.elapsed() < PERIOD {
            return;
        }
        self.last_request = Instant::now();
        if let Some(worker) = &self.worker {
            if worker.request.try_send(self.epoch).is_ok() {
                self.pending = true;
                return;
            }
        }
        // Retain the original synchronous fallback if the worker is unavailable.
        self.fallback = Some(query());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_roundtrips_all_states_including_missing_values() {
        use OsSessionLockState::*;
        for lock in [Locked, Unlocked, Unavailable] {
            for asleep in [None, Some(true), Some(false)] {
                let state = (lock, asleep);
                assert_eq!(decode(encode(state, 3.25)), (state, 3.25));
            }
        }
        assert_eq!(decode([255; REPLY_BYTES]).0, UNKNOWN);
    }

    #[test]
    fn request_only_after_commit_and_keep_one_query_in_flight() {
        let (request, rx) = sync_channel(1);
        let (tx, response) = sync_channel(1);
        let mut probe = SessionPoll {
            worker: Some(Worker { request, response }),
            last_request: Instant::now() - PERIOD,
            epoch: 4,
            pending: false,
            fallback: None,
            samples: 0,
            peak_mib: 0.,
        };
        assert_eq!(probe.read(false), UNKNOWN);
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
        probe.after_frame();
        assert_eq!(rx.try_recv(), Ok(4));
        probe.last_request -= PERIOD;
        probe.after_frame();
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
        let state = (OsSessionLockState::Locked, Some(false));
        tx.send((4, state, 3.5)).unwrap();
        assert_eq!(probe.read(false), state);
        assert_eq!(probe.read(false), UNKNOWN);
    }

    #[test]
    fn replies_before_a_lifecycle_boundary_are_discarded() {
        let (request, _rx) = sync_channel(1);
        let (tx, response) = sync_channel(1);
        let mut probe = SessionPoll {
            worker: Some(Worker { request, response }),
            last_request: Instant::now(),
            epoch: 3,
            pending: true,
            fallback: None,
            samples: 0,
            peak_mib: 0.,
        };
        tx.send((2, (OsSessionLockState::Unlocked, Some(false)), 1.))
            .unwrap();
        assert_eq!(probe.read(false), UNKNOWN);
        assert!(!probe.pending);
        probe.pending = true;
        let locked = (OsSessionLockState::Locked, Some(true));
        tx.send((3, locked, 2.)).unwrap();
        assert_eq!(probe.read(false), locked);
    }
}
