//! UI Automation over COM (Windows, feature `uia`).
//!
//! One MTA worker thread owns every COM object. Callers send boxed jobs over
//! a channel and wait with a timeout; a worker that does not answer in time
//! is abandoned (never joined) and the next call starts a new one. Only plain
//! data (`UiNode`, `String`, errors) crosses back.

mod com;
mod walk;

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use windows::Win32::UI::Accessibility::{IUIAutomationValuePattern, UIA_ValuePatternId};
use windows::core::BSTR;

use crate::error::{Error, Result};
use crate::uia::selector::{require_pattern, require_value};
use crate::uia::{UNCONFIRMED, UiAction, UiNode, UiSelector};

use com::{Com, action_error, com_error, worker};
use walk::{perform, walk, walk_for};

/// Longest wait for a new worker to initialize COM and UI Automation.
const INIT_TIMEOUT: Duration = Duration::from_secs(10);
/// How often a waiting caller runs its `check` callback.
const CHECK_SLICE: Duration = Duration::from_millis(20);

type Job = Box<dyn FnOnce(&Com) + Send + 'static>;

const PENDING: u8 = 0;
const ACTING: u8 = 1;
const CANCELLED: u8 = 2;

/// Shared between a caller and its job: whoever moves it off `PENDING`
/// first wins. The job must win (`begin_action`) before it acts; a caller
/// that gives up wins (`cancel`) only if the action has not started, so an
/// abandoned or cancelled request never acts later.
#[derive(Clone, Default)]
pub(crate) struct Token(Arc<AtomicU8>);

impl Token {
    fn swap_from_pending(&self, to: u8) -> bool {
        self.0
            .compare_exchange(PENDING, to, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
    /// True when the caller gave up; jobs stop walking.
    fn cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst) == CANCELLED
    }
    /// Called by the job right before the pattern call or SetValue.
    fn begin_action(&self) -> Result<()> {
        if self.swap_from_pending(ACTING) {
            Ok(())
        } else {
            Err(Error::Uia("request was cancelled before the action".into()))
        }
    }
    /// Called by the caller; false when the action already started.
    fn cancel(&self) -> bool {
        self.swap_from_pending(CANCELLED)
    }
}

fn unconfirmed() -> Error {
    Error::Uia(UNCONFIRMED.into())
}

/// Handle to the worker thread. Holds no COM objects itself.
pub(crate) struct Engine {
    jobs: Option<mpsc::Sender<Job>>,
}

impl Engine {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self {
            jobs: Some(spawn(INIT_TIMEOUT)?),
        })
    }

    /// Runs `job` on the worker, waiting at most `timeout` and calling
    /// `check` every [`CHECK_SLICE`]. A `check` error or the timeout cancels
    /// the token; if the action already started, the caller waits for its
    /// outcome until the deadline, then reports it as unconfirmed.
    fn run<T: Send + 'static>(
        &mut self,
        timeout: Duration,
        check: &dyn Fn() -> Result<()>,
        job: impl FnOnce(&Com, &Token) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let deadline = Instant::now() + timeout;
        check()?;
        let sender = match &self.jobs {
            Some(sender) => sender.clone(),
            None => {
                let sender = spawn(timeout.clamp(Duration::from_secs(1), INIT_TIMEOUT))?;
                self.jobs = Some(sender.clone());
                sender
            }
        };
        let token = Token::default();
        let (reply, answer) = mpsc::sync_channel(1);
        let job_token = token.clone();
        let boxed: Job = Box::new(move |com: &Com| {
            let _ = reply.send(job(com, &job_token));
        });
        if sender.send(boxed).is_err() {
            self.jobs = None;
            return Err(Error::Uia("worker thread exited; retry".into()));
        }
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match answer.recv_timeout(left.min(CHECK_SLICE)) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.jobs = None;
                    return Err(Error::Uia("worker thread exited; retry".into()));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if let Err(error) = check() {
                if token.cancel() {
                    return Err(error);
                }
                // The action is in flight: report its outcome, not the cancel.
                let left = deadline.saturating_duration_since(Instant::now());
                return match answer.recv_timeout(left) {
                    Ok(result) => result,
                    Err(_) => {
                        self.jobs = None;
                        Err(unconfirmed())
                    }
                };
            }
            if Instant::now() >= deadline {
                // Abandon the worker: dropping the sender lets it exit once
                // its COM call returns. It is never joined.
                self.jobs = None;
                return Err(if token.cancel() {
                    Error::Uia(format!(
                        "no response within {:.1} s; the app may be hung",
                        timeout.as_secs_f64()
                    ))
                } else {
                    unconfirmed()
                });
            }
        }
    }

    pub(crate) fn walk(
        &mut self,
        hwnd: isize,
        max_nodes: usize,
        max_depth: usize,
        timeout: Duration,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<(Vec<UiNode>, Vec<Option<usize>>, bool)> {
        self.run(timeout, check, move |com, token| {
            let walked = walk(com, hwnd, max_nodes, max_depth, None, token)?;
            Ok((walked.nodes, walked.parents, walked.truncated))
        })
    }

    pub(crate) fn resolve(
        &mut self,
        hwnd: isize,
        selector: UiSelector,
        limit: usize,
        point: Option<crate::Point>,
        timeout: Duration,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<UiNode> {
        self.run(timeout, check, move |com, token| {
            let walked = walk_for(com, hwnd, limit, &selector, token)?;
            let (node, element, _) = walked.pick(&selector)?;
            if let Some(point) = point {
                walk::require_hit(com, element, point, token)?;
            }
            Ok(node.clone())
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn act(
        &mut self,
        hwnd: isize,
        selector: UiSelector,
        limit: usize,
        action: UiAction,
        timeout: Duration,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<UiNode> {
        self.run(timeout, check, move |com, token| {
            let walked = walk_for(com, hwnd, limit, &selector, token)?;
            let (node, element, _) = walked.pick(&selector)?;
            require_pattern(node, action)?;
            token.begin_action()?;
            perform(element, action)?;
            Ok(node.clone())
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_value(
        &mut self,
        hwnd: isize,
        selector: UiSelector,
        limit: usize,
        text: String,
        timeout: Duration,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<String> {
        self.run(timeout, check, move |com, token| {
            let walked = walk_for(com, hwnd, limit, &selector, token)?;
            let (node, element, password) = walked.pick(&selector)?;
            require_value(node)?;
            // SAFETY: `element` is a live COM interface from the cached walk on this worker thread, which initialised COM as an MTA;
            // the BSTR passed to SetValue is owned and valid for the call.
            unsafe {
                let pattern: IUIAutomationValuePattern = element
                    .GetCurrentPatternAs(UIA_ValuePatternId)
                    .map_err(|e| com_error("ValuePattern", &e))?;
                token.begin_action()?;
                pattern
                    .SetValue(&BSTR::from(text.as_str()))
                    .map_err(|e| action_error("ValuePattern.SetValue", &e))?;
                if password {
                    return Ok(String::new());
                }
                Ok(pattern
                    .CurrentValue()
                    .map_err(|e| action_error("ValuePattern.CurrentValue", &e))?
                    .to_string())
            }
        })
    }
}

/// Starts a worker and waits until UI Automation is ready on it.
fn spawn(wait: Duration) -> Result<mpsc::Sender<Job>> {
    let (jobs, inbox) = mpsc::channel::<Job>();
    let (ready, started) = mpsc::sync_channel::<Result<()>>(1);
    std::thread::Builder::new()
        .name("autogui-uia".into())
        .spawn(move || worker(inbox, ready))?;
    match started.recv_timeout(wait) {
        Ok(Ok(())) => Ok(jobs),
        Ok(Err(error)) => Err(error),
        Err(_) => Err(Error::Uia(
            "UI Automation did not initialize in time".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Accessibility::{UIA_E_ELEMENTNOTAVAILABLE, UIA_E_TIMEOUT};

    use super::*;

    #[test]
    fn token_lets_only_one_side_win() {
        let token = Token::default();
        assert!(token.cancel());
        assert!(token.cancelled());
        assert!(token.begin_action().is_err());
        let token = Token::default();
        assert!(token.begin_action().is_ok());
        assert!(!token.cancel(), "an action in flight cannot be cancelled");
        assert!(!token.cancelled());
    }

    #[test]
    fn timeouts_after_an_action_are_unconfirmed() {
        let hung = windows::core::Error::from_hresult(windows::core::HRESULT(UIA_E_TIMEOUT as i32));
        assert!(
            matches!(action_error("InvokePattern.Invoke", &hung), Error::Uia(m) if m.starts_with("unconfirmed:"))
        );
        let gone = windows::core::Error::from_hresult(windows::core::HRESULT(
            UIA_E_ELEMENTNOTAVAILABLE as i32,
        ));
        assert!(matches!(action_error("x", &gone), Error::ElementNotFound));
    }
}
