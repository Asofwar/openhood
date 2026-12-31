//! The picture that is still recorded after its step has got its answer.
//!
//! The render worker answers a step of the window once it has read everything
//! the picture needs from the world. What the picture hands back (coverage,
//! pick, doors, lot details, portraits) follows with its end. The managed code
//! that ends the step still runs meanwhile. Nobody may start the next step or
//! read those values before: the thread that runs the steps and the window both
//! call [`Picture::finish`] first, and hold no lock meanwhile.

use std::{
    cell::RefCell,
    sync::{mpsc::Sender, Arc, Condvar, Mutex, MutexGuard, PoisonError},
};

use anyhow::Result;

use super::CompletedSavedFrame;

/// What a step learns from its own frame.
#[derive(Default)]
pub(super) struct StepFrame {
    pub(super) completed_seconds: Option<f32>,
    pub(super) scene_hidden: bool,
}

#[derive(Default)]
struct State {
    under_way: bool,
    failed: Option<String>,
}

#[derive(Default)]
struct Shared {
    frame: Mutex<StepFrame>,
    state: Mutex<State>,
    ended: Condvar,
}

#[derive(Clone, Default)]
pub(super) struct Picture(Arc<Shared>);

impl Picture {
    pub(super) fn frame(&self) -> MutexGuard<'_, StepFrame> {
        self.0.frame.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn begin(&self) -> UnderWay {
        self.state().under_way = true;
        UnderWay(self.clone())
    }

    /// Waits for the picture under way. Its error stays for [`Self::finish`].
    pub(super) fn wait(&self) {
        drop(self.ended());
    }

    /// Waits for the picture under way and returns its error, once.
    pub(super) fn finish(&self) -> Result<()> {
        match self.ended().failed.take() {
            Some(error) => Err(anyhow::anyhow!("Saved scene render failed: {error}")),
            None => Ok(()),
        }
    }

    fn ended(&self) -> MutexGuard<'_, State> {
        self.0
            .ended
            .wait_while(self.state(), |state| state.under_way)
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Ends the picture when it goes, also on a panic of the worker.
struct UnderWay(Picture);

impl Drop for UnderWay {
    fn drop(&mut self) {
        self.0.state().under_way = false;
        self.0 .0.ended.notify_all();
    }
}

/// The answer that a step waits for. It is given once.
pub(super) struct Answer {
    reply: Sender<Result<CompletedSavedFrame>>,
    under_way: RefCell<Option<UnderWay>>,
}

impl Answer {
    pub(super) fn new(reply: Sender<Result<CompletedSavedFrame>>) -> Self {
        Self {
            reply,
            under_way: RefCell::default(),
        }
    }

    pub(super) fn given(&self) -> bool {
        self.under_way.borrow().is_some()
    }

    /// Lets the step go on while its picture is recorded.
    pub(super) fn give(&self, picture: &Picture, step: StepFrame, frame: CompletedSavedFrame) {
        *picture.frame() = step;
        *self.under_way.borrow_mut() = Some(picture.begin());
        let _ = self.reply.send(Ok(frame));
    }

    /// The picture has ended and everything it hands back is in place.
    pub(super) fn end(self, result: Result<CompletedSavedFrame>) {
        let Some(under_way) = self.under_way.into_inner() else {
            let _ = self.reply.send(result);
            return;
        };
        if let Err(error) = result {
            under_way.0.state().failed = Some(format!("{error:#}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread, time::Duration};

    fn frame(number: u64) -> CompletedSavedFrame {
        CompletedSavedFrame {
            number,
            lot_id: 7,
            status: Default::default(),
            pending_nodes: 0,
            wall_geometry: super::super::Status::Complete,
            room_lighting: super::super::Status::Complete,
        }
    }

    fn step(seconds: f32) -> StepFrame {
        StepFrame {
            completed_seconds: Some(seconds),
            scene_hidden: false,
        }
    }

    #[test]
    fn the_answer_comes_before_the_picture_and_its_values_before_the_next_step() {
        let picture = Picture::default();
        let published = Arc::new(Mutex::new(0));
        let (requests, incoming) = mpsc::channel::<Sender<Result<CompletedSavedFrame>>>();
        let (go_on, recorded) = mpsc::channel::<()>();
        let worker = {
            let (picture, published) = (picture.clone(), published.clone());
            thread::spawn(move || {
                for (number, reply) in (1..).zip(incoming) {
                    let answer = Answer::new(reply);
                    answer.give(&picture, step(number as f32), frame(number));
                    assert!(answer.given());
                    recorded.recv().unwrap();
                    *published.lock().unwrap() = number;
                    answer.end(Ok(frame(number)));
                }
            })
        };
        for number in 1..=20 {
            picture.finish().unwrap();
            assert_eq!(*published.lock().unwrap(), number - 1);
            let (reply, answer) = mpsc::channel();
            requests.send(reply).unwrap();
            // The recording cannot end before it is told to below.
            assert_eq!(answer.recv().unwrap().unwrap().number, number);
            assert_eq!(picture.frame().completed_seconds, Some(number as f32));
            assert_eq!(*published.lock().unwrap(), number - 1);
            go_on.send(()).unwrap();
        }
        drop(requests);
        worker.join().unwrap();
    }

    #[test]
    fn an_error_after_the_answer_is_returned_once_and_not_lost_by_waiting() {
        let picture = Picture::default();
        let (reply, answer) = mpsc::channel();
        let given = Answer::new(reply);
        given.give(&picture, step(1.), frame(1));
        assert!(answer.recv().unwrap().is_ok());
        given.end(Err(anyhow::anyhow!("validation").context("record")));
        picture.wait();
        let error = picture.finish().unwrap_err().to_string();
        assert!(error.contains("record: validation"), "{error}");
        picture.finish().unwrap();
    }

    #[test]
    fn an_answer_not_given_early_carries_the_result_itself() {
        let picture = Picture::default();
        let (reply, answer) = mpsc::channel();
        Answer::new(reply).end(Err(anyhow::anyhow!("gather")));
        assert!(answer.recv().unwrap().is_err());
        picture.finish().unwrap();
    }

    #[test]
    fn a_worker_that_panics_leaves_nobody_waiting() {
        let picture = Picture::default();
        let (reply, _answer) = mpsc::channel();
        let shared = picture.clone();
        let worker = thread::spawn(move || {
            let answer = Answer::new(reply);
            answer.give(&shared, step(1.), frame(1));
            thread::sleep(Duration::from_millis(20));
            panic!("the worker stops");
        });
        assert!(worker.join().is_err());
        picture.finish().unwrap();
    }
}
