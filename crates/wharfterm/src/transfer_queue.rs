//! The file transfer queue's model: jobs waiting, running, paused, done or
//! failed, with their progress, and which to start next so that no more
//! than a set number run at once. No network here: the window runs the
//! jobs it is told to start and hands their progress and results in.

use std::path::PathBuf;

/// Which way a file goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Upload,
    Download,
}

/// Where a job is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Waiting,
    Running,
    Paused,
    Done,
    /// Why it failed.
    Failed(String),
}

/// One file to copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub id: u64,
    pub way: Way,
    pub local: PathBuf,
    pub remote: String,
    pub state: State,
    /// Bytes copied and the file's size, as last reported.
    pub done: u64,
    pub total: u64,
    /// It was paused while running: keep what was copied and send the rest.
    pub resume: bool,
}

/// The queue, in the order jobs were added.
#[derive(Debug)]
pub struct Queue {
    jobs: Vec<Job>,
    next_id: u64,
    /// How many jobs may run at once (at least 1).
    parallel: usize,
}

impl Queue {
    pub fn new(parallel: usize) -> Queue {
        Queue { jobs: Vec::new(), next_id: 1, parallel: parallel.max(1) }
    }

    pub fn jobs(&self) -> &[Job] {
        &self.jobs
    }

    pub fn job(&self, id: u64) -> Option<&Job> {
        self.jobs.iter().find(|job| job.id == id)
    }

    fn job_mut(&mut self, id: u64) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| job.id == id)
    }

    /// Add a waiting job; returns its id.
    pub fn add(&mut self, way: Way, local: PathBuf, remote: String) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let state = State::Waiting;
        self.jobs.push(Job { id, way, local, remote, state, done: 0, total: 0, resume: false });
        id
    }

    /// How many jobs are running.
    pub fn running(&self) -> usize {
        self.jobs.iter().filter(|job| job.state == State::Running).count()
    }

    /// Mark the oldest waiting jobs running, as many as there is room
    /// for, and return them for the caller to start.
    pub fn start_next(&mut self) -> Vec<Job> {
        let room = self.parallel.saturating_sub(self.running());
        let mut started = Vec::new();
        for job in self.jobs.iter_mut().filter(|job| job.state == State::Waiting) {
            if started.len() == room {
                break;
            }
            job.state = State::Running;
            job.done = 0;
            started.push(job.clone());
        }
        started
    }

    /// Progress of a running job; ignored for any other.
    pub fn progress(&mut self, id: u64, done: u64, total: u64) {
        if let Some(job) = self.job_mut(id).filter(|job| job.state == State::Running) {
            (job.done, job.total) = (done, total);
        }
    }

    /// How a running job ended. A job paused or cancelled meanwhile keeps
    /// its state: the answer is late.
    pub fn finished(&mut self, id: u64, result: Result<(), String>) {
        let Some(job) = self.job_mut(id).filter(|job| job.state == State::Running) else {
            return;
        };
        job.state = match result {
            Ok(()) => {
                job.done = job.total;
                State::Done
            }
            Err(e) => State::Failed(e),
        };
    }

    /// Pause a waiting or running job. Returns whether it was running (its
    /// task is to be stopped).
    pub fn pause(&mut self, id: u64) -> bool {
        let Some(job) = self.job_mut(id) else { return false };
        let running = job.state == State::Running;
        if running || job.state == State::Waiting {
            job.state = State::Paused;
        }
        job.resume |= running;
        running
    }

    /// Put a paused job back in line.
    pub fn resume(&mut self, id: u64) {
        if let Some(job) = self.job_mut(id).filter(|job| job.state == State::Paused) {
            job.state = State::Waiting;
        }
    }

    /// Put a failed job back in line, from the start.
    pub fn retry(&mut self, id: u64) {
        if let Some(job) = self.job_mut(id).filter(|job| matches!(job.state, State::Failed(_))) {
            job.state = State::Waiting;
            job.done = 0;
            job.resume = false;
        }
    }

    /// Remove a job whatever its state. Returns whether it was running.
    pub fn cancel(&mut self, id: u64) -> bool {
        let Some(index) = self.jobs.iter().position(|job| job.id == id) else { return false };
        self.jobs.remove(index).state == State::Running
    }

    /// Drop the jobs that are done.
    pub fn clear_done(&mut self) {
        self.jobs.retain(|job| job.state != State::Done);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn states(queue: &Queue) -> Vec<State> {
        queue.jobs().iter().map(|job| job.state.clone()).collect()
    }

    fn add(queue: &mut Queue, name: &str) -> u64 {
        queue.add(Way::Upload, PathBuf::from(name), format!("/srv/{name}"))
    }

    #[test]
    fn at_most_n_run_in_order() {
        let mut queue = Queue::new(2);
        let ids: Vec<u64> = ["a", "b", "c"].iter().map(|name| add(&mut queue, name)).collect();
        let started: Vec<u64> = queue.start_next().iter().map(|job| job.id).collect();
        assert_eq!(started, ids[..2]);
        assert!(queue.start_next().is_empty(), "no room");

        queue.progress(ids[0], 5, 10);
        queue.progress(ids[2], 5, 10);
        assert_eq!((queue.job(ids[0]).unwrap().done, queue.job(ids[2]).unwrap().done), (5, 0));

        queue.finished(ids[0], Ok(()));
        assert_eq!(queue.job(ids[0]).unwrap().done, 10);
        assert_eq!(queue.start_next()[0].id, ids[2]);
        queue.finished(ids[1], Err("SFTP: no such file".into()));
        let failed = State::Failed("SFTP: no such file".into());
        assert_eq!(states(&queue), [State::Done, failed, State::Running]);

        queue.retry(ids[1]);
        assert_eq!(queue.job(ids[1]).unwrap().state, State::Waiting);
        queue.clear_done();
        assert_eq!(queue.jobs().len(), 2);
        assert_eq!(Queue::new(0).parallel, 1);
    }

    #[test]
    fn pause_resume_and_cancel() {
        let mut queue = Queue::new(1);
        let (a, b) = (add(&mut queue, "a"), add(&mut queue, "b"));
        queue.start_next();
        assert!(queue.pause(a), "a was running");
        assert!(!queue.pause(b), "b was waiting");
        assert_eq!((queue.job(a).unwrap().resume, queue.job(b).unwrap().resume), (true, false));
        // The paused job's late result is dropped.
        queue.finished(a, Ok(()));
        assert_eq!(states(&queue), [State::Paused, State::Paused]);
        assert!(queue.start_next().is_empty());

        queue.resume(b);
        assert_eq!(queue.start_next()[0].id, b);
        queue.retry(b);
        assert_eq!(queue.job(b).unwrap().state, State::Running, "only failed jobs retry");
        assert!(queue.cancel(b));
        assert!(!queue.cancel(a));
        assert!(!queue.cancel(99));
        assert!(queue.jobs().is_empty());
        queue.finished(b, Err("late".into()));
        assert!(queue.jobs().is_empty());
    }
}
