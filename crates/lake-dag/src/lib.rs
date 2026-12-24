//! The lake's DAG (ADR-051): which tasks exist, which job runs each, what
//! each one waits for, and when its result counts as OK, WARN or FAIL.
//!
//! The programs record their results with these [`Task`]s, and
//! `xtask docs` generates the status rules and the DAG dashboard from the
//! same table, so a task that is not here cannot be recorded and one that
//! is here is drawn.
//!
//! The two collector tasks are not recorded: their state is read from the
//! gauges the collector already pushes, so nothing is added to its
//! per-message path.
//!
//! Time: [`Recorder`] measures durations with the steady clock; the sample
//! time is given by the caller.

pub mod push;

use std::collections::BTreeMap;
use std::fmt::Display;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The program that runs a task: one box around its tasks in the DAG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Job {
    Collector,
    Seal,
    Archiver,
    Audit,
}

impl Job {
    pub const ALL: [Job; 4] = [Job::Collector, Job::Seal, Job::Archiver, Job::Audit];

    /// The name drawn in the DAG.
    pub fn title(self) -> &'static str {
        match self {
            Job::Collector => "md-collector",
            Job::Seal => "md-lake seal",
            Job::Archiver => "md-archiver",
            Job::Audit => "lake audit",
        }
    }

    pub fn schedule(self) -> &'static str {
        match self {
            Job::Collector => "always on",
            Job::Seal => "hourly",
            Job::Archiver | Job::Audit => "daily",
        }
    }

    /// The `job` label of `daily_job_*` (the unit template's name); `None`
    /// for the collector, which never ends.
    pub fn unit(self) -> Option<&'static str> {
        match self {
            Job::Collector => None,
            Job::Seal => Some("md-lake-seal"),
            Job::Archiver => Some("md-archiver"),
            Job::Audit => Some("crypto-lake-audit"),
        }
    }

    /// Hours after which a missing run is a FAIL: one period and slack.
    pub fn max_age_h(self) -> u32 {
        match self {
            Job::Collector | Job::Seal => 2,
            Job::Archiver | Job::Audit => 28,
        }
    }
}

/// How a task's value is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Rows,
    Hours,
    Days,
    /// Files the auditor found clean (its own metric).
    Files,
    Bytes,
    SecondsAgo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Task {
    StreamIngest,
    ReferenceIngest,
    HourSeal,
    DaySeal,
    ScaleUnits,
    CheckpointState,
    DedupEvents,
    SparseUpdate,
    CommitGaps,
    VerifyRaw,
    AuditTables,
}

impl Task {
    pub const ALL: [Task; 11] = [
        Task::StreamIngest,
        Task::ReferenceIngest,
        Task::HourSeal,
        Task::DaySeal,
        Task::ScaleUnits,
        Task::CheckpointState,
        Task::DedupEvents,
        Task::SparseUpdate,
        Task::CommitGaps,
        Task::VerifyRaw,
        Task::AuditTables,
    ];

    /// The name in the DAG and the `task` label.
    pub fn id(self) -> &'static str {
        match self {
            Task::StreamIngest => "stream_ingest",
            Task::ReferenceIngest => "reference_ingest",
            Task::HourSeal => "hour_seal",
            Task::DaySeal => "day_seal",
            Task::ScaleUnits => "scale_units",
            Task::CheckpointState => "checkpoint_state",
            Task::DedupEvents => "dedup_events",
            Task::SparseUpdate => "sparse_update",
            Task::CommitGaps => "commit_gaps",
            Task::VerifyRaw => "verify_raw",
            Task::AuditTables => "audit_tables",
        }
    }

    pub fn parse(id: &str) -> Option<Task> {
        Task::ALL.into_iter().find(|t| t.id() == id)
    }

    pub fn job(self) -> Job {
        match self {
            Task::StreamIngest | Task::ReferenceIngest => Job::Collector,
            Task::HourSeal | Task::DaySeal => Job::Seal,
            Task::ScaleUnits
            | Task::CheckpointState
            | Task::DedupEvents
            | Task::SparseUpdate
            | Task::CommitGaps => Job::Archiver,
            Task::VerifyRaw | Task::AuditTables => Job::Audit,
        }
    }

    /// The tasks whose output this one reads, or that start before it in
    /// the same job.
    pub fn after(self) -> &'static [Task] {
        match self {
            Task::StreamIngest | Task::ReferenceIngest => &[],
            Task::HourSeal => &[Task::StreamIngest, Task::ReferenceIngest],
            Task::DaySeal => &[Task::HourSeal],
            Task::ScaleUnits => &[Task::DaySeal],
            Task::CheckpointState | Task::DedupEvents | Task::SparseUpdate => &[Task::ScaleUnits],
            Task::CommitGaps => &[Task::CheckpointState, Task::DedupEvents, Task::SparseUpdate],
            Task::VerifyRaw => &[Task::CommitGaps],
            Task::AuditTables => &[Task::VerifyRaw],
        }
    }

    /// Two short lines: what it does.
    pub fn note(self) -> [&'static str; 2] {
        match self {
            Task::StreamIngest => ["WebSocket stream", "→ append-only log"],
            Task::ReferenceIngest => ["REST response", "→ append-only log"],
            Task::HourSeal => ["demux by topic,", "merge by time"],
            Task::DaySeal => ["finalize files, write", "checksum + manifest"],
            Task::ScaleUnits => ["decimal → integer", "+ exponent"],
            Task::CheckpointState => ["replay deltas, write", "periodic full state"],
            Task::DedupEvents => ["dedup by event id,", "keep first received"],
            Task::SparseUpdate => ["keep changed fields,", "null = unchanged"],
            Task::CommitGaps => ["record every break,", "then commit marker"],
            Task::VerifyRaw => ["framing, record count,", "checksum"],
            Task::AuditTables => ["schema, lineage,", "manifest listing"],
        }
    }

    pub fn unit(self) -> Unit {
        match self {
            Task::StreamIngest => Unit::SecondsAgo,
            Task::ReferenceIngest => Unit::Bytes,
            Task::HourSeal => Unit::Hours,
            Task::DaySeal | Task::VerifyRaw => Unit::Days,
            Task::AuditTables => Unit::Files,
            Task::ScaleUnits
            | Task::CheckpointState
            | Task::DedupEvents
            | Task::SparseUpdate
            | Task::CommitGaps => Unit::Rows,
        }
    }

    /// Hours after which a missing result is a FAIL. The day seal belongs
    /// to an hourly job but has work once a day.
    pub fn max_age_h(self) -> u32 {
        match self {
            Task::DaySeal => 28,
            t => t.job().max_age_h(),
        }
    }

    /// Whether a run can find no work for the task while others have some.
    pub fn may_idle(self) -> bool {
        self.job() == Job::Seal
    }

    /// Whether a value far from its 7-day median is a WARN. Not for gap
    /// rows (0 is the good value) nor for counts of hours and dates.
    pub fn steady_value(self) -> bool {
        matches!(
            self,
            Task::ScaleUnits | Task::CheckpointState | Task::DedupEvents | Task::SparseUpdate
        )
    }
}

/// WARN: a value below the median divided by this, or above it times this
/// (판단(모델 아님); quiet holidays had 0.42 of the median trades).
pub const VALUE_FACTOR: u32 = 3;
/// WARN: a duration above the 7-day median times this, and
pub const SLOW_FACTOR: u32 = 3;
/// longer than this, so that a task of a few seconds never warns.
pub const SLOW_MIN_S: u32 = 60;

/// A task's status. Programs record all but `Warn`, which the rules derive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Ok = 0,
    /// Did not finish because another task of the run failed.
    Skipped = 1,
    Warn = 2,
    Fail = 3,
}

impl State {
    pub const ALL: [State; 4] = [State::Ok, State::Skipped, State::Warn, State::Fail];

    pub fn name(self) -> &'static str {
        match self {
            State::Ok => "OK",
            State::Skipped => "SKIPPED",
            State::Warn => "WARN",
            State::Fail => "FAIL",
        }
    }
}

/// One result as the text format of `POST /api/v1/import/prometheus`.
/// `venue` is a registered venue's name (`[a-z0-9_-]+`): nothing to escape.
pub fn lines(
    venue: &str,
    task: Task,
    state: State,
    seconds: f64,
    value: f64,
    now_ms: i64,
) -> String {
    let labels = format!("task=\"{}\",venue=\"{venue}\"", task.id());
    let end = now_ms.div_euclid(1000);
    let mut out = String::new();
    let mut add = |name: &str, v: &dyn Display| {
        out.push_str(&format!("{name}{{{labels}}} {v} {now_ms}\n"));
    };
    add("lake_task_state", &(state as u8));
    add("lake_task_end_ts", &end);
    // A run cut short says nothing about the usual duration and amount.
    if state == State::Ok {
        add("lake_task_seconds", &seconds);
        add("lake_task_value", &value);
    }
    out
}

#[derive(Debug, Default, Clone)]
struct Entry {
    /// `None`: started or never reached; the run's lines say SKIPPED.
    state: Option<State>,
    spent: Duration,
    value: f64,
}

#[derive(Debug, Default)]
struct Inner {
    /// The job whose results are recorded; `None` before `begin`.
    job: Option<Job>,
    entries: BTreeMap<Task, Entry>,
    /// The task running now on the run's own thread.
    entered: Option<(Task, Instant)>,
    /// Tasks in the order they started.
    order: Vec<Task>,
    idle: Vec<Task>,
}

impl Inner {
    fn start(&mut self, t: Task) {
        if !self.order.contains(&t) {
            self.order.push(t);
        }
    }

    fn leave(&mut self) {
        if let Some((t, at)) = self.entered.take() {
            self.entries.entry(t).or_default().spent += at.elapsed();
        }
    }
}

/// A record taken out of a `Recorder`.
#[derive(Debug)]
pub struct Record(Inner);

/// The results of one run of a job. Clones share the record, so the threads
/// of a run write to one.
#[derive(Debug, Clone, Default)]
pub struct Recorder(Arc<Mutex<Inner>>);

impl Recorder {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // Plain values: usable after another thread's panic.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the record of a run (of one date, for the archiver), dropping
    /// what was there.
    pub fn begin(&self, job: Job) {
        *self.lock() = Inner {
            job: Some(job),
            ..Inner::default()
        };
    }

    /// Takes the record out, leaving none.
    pub fn take(&self) -> Record {
        Record(std::mem::take(&mut *self.lock()))
    }

    /// Puts back what `take` gave: what came after it had nothing to do.
    pub fn restore(&self, r: Record) {
        *self.lock() = r.0;
    }

    pub fn fail(&self, task: Task) {
        self.lock().entries.entry(task).or_default().state = Some(State::Fail);
    }

    /// `task` runs from here to the next `enter`, `finish` or `fail_entered`.
    pub fn enter(&self, task: Task) {
        let mut g = self.lock();
        g.leave();
        g.start(task);
        g.entered = Some((task, Instant::now()));
    }

    /// Ends the time of the entered task without a result.
    pub fn leave(&self) {
        self.lock().leave();
    }

    /// The entered task, if any, failed.
    pub fn fail_entered(&self) {
        let mut g = self.lock();
        if let Some((t, _)) = g.entered {
            g.leave();
            g.entries.entry(t).or_default().state = Some(State::Fail);
        }
    }

    /// `f` is a part of `task`, on any thread; an error fails the task.
    pub fn part<T, E>(&self, task: Task, f: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        self.lock().start(task);
        let at = Instant::now();
        let r = f();
        let mut g = self.lock();
        let e = g.entries.entry(task).or_default();
        e.spent += at.elapsed();
        if r.is_err() {
            e.state = Some(State::Fail);
        }
        r
    }

    /// `task` is done, unless a part of it failed.
    pub fn finish(&self, task: Task) {
        let mut g = self.lock();
        if g.entered.is_some_and(|(t, _)| t == task) {
            g.leave();
        }
        g.entries
            .entry(task)
            .or_default()
            .state
            .get_or_insert(State::Ok);
    }

    /// `task` had no work in this run: its last result stays, and the run
    /// says so (`lake_task_idle_ts`), or a failure elsewhere in the run
    /// would read as this task cut short.
    pub fn idle(&self, task: Task) {
        self.lock().idle.push(task);
    }

    pub fn value(&self, task: Task, value: f64) {
        self.lock().entries.entry(task).or_default().value = value;
    }

    /// The tasks in the order they started.
    pub fn order(&self) -> Vec<Task> {
        self.lock().order.clone()
    }

    /// The result of every task of the job that had work, in DAG order:
    /// SKIPPED when it neither finished nor failed. Empty before `begin`.
    pub fn results(&self) -> Vec<(Task, State, f64, f64)> {
        let g = self.lock();
        let Some(job) = g.job else { return Vec::new() };
        Task::ALL
            .into_iter()
            .filter(|t| t.job() == job && !g.idle.contains(t))
            .map(|t| {
                let e = g.entries.get(&t).cloned().unwrap_or_default();
                let state = e.state.unwrap_or(State::Skipped);
                (t, state, e.spent.as_secs_f64(), e.value)
            })
            .collect()
    }

    /// The results as one body for VictoriaMetrics.
    pub fn body(&self, venue: &str, now_ms: i64) -> String {
        let mut out: String = self
            .results()
            .into_iter()
            .map(|(t, state, seconds, value)| lines(venue, t, state, seconds, value, now_ms))
            .collect();
        for t in &self.lock().idle {
            out.push_str(&format!(
                "{}{{task=\"{}\",venue=\"{venue}\"}} {} {now_ms}\n",
                "lake_task_idle_ts",
                t.id(),
                now_ms.div_euclid(1000)
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn states(r: &Recorder) -> Vec<(&'static str, State)> {
        r.results().iter().map(|x| (x.0.id(), x.1)).collect()
    }

    #[test]
    fn every_task_follows_only_earlier_tasks_and_ids_are_unique() {
        for (i, t) in Task::ALL.into_iter().enumerate() {
            assert!(
                t.after().iter().all(|a| Task::ALL[..i].contains(a)),
                "{t:?}"
            );
            assert_eq!(Task::parse(t.id()), Some(t));
        }
    }

    #[test]
    fn a_failed_part_fails_its_task_and_the_unfinished_are_skipped() {
        let r = Recorder::default();
        r.begin(Job::Archiver);
        r.enter(Task::ScaleUnits);
        r.finish(Task::ScaleUnits);
        assert!(r.part(Task::DedupEvents, || Err::<(), _>("bad")).is_err());
        // A later finish does not hide the failed part.
        r.finish(Task::DedupEvents);
        assert_eq!(
            states(&r),
            [
                ("scale_units", State::Ok),
                ("checkpoint_state", State::Skipped),
                ("dedup_events", State::Fail),
                ("sparse_update", State::Skipped),
                ("commit_gaps", State::Skipped),
            ]
        );
    }

    #[test]
    fn the_entered_task_takes_the_failure() {
        let r = Recorder::default();
        r.begin(Job::Seal);
        r.enter(Task::HourSeal);
        r.fail_entered();
        r.idle(Task::DaySeal);
        assert_eq!(states(&r), [("hour_seal", State::Fail)]);
        assert!(
            r.body("bybit", 61_500)
                .ends_with("lake_task_idle_ts{task=\"day_seal\",venue=\"bybit\"} 61 61500\n")
        );
        // Nothing is entered any more.
        r.fail_entered();
        let earlier = r.take();
        assert_eq!(r.body("bybit", 0), "");
        r.begin(Job::Seal);
        r.restore(earlier);
        assert_eq!(states(&r), [("hour_seal", State::Fail)]);
    }

    #[test]
    fn only_an_ok_result_carries_its_duration_and_value() {
        let ok = lines("bybit", Task::DaySeal, State::Ok, 1.5, 2.0, 61_500);
        assert_eq!(
            ok,
            "lake_task_state{task=\"day_seal\",venue=\"bybit\"} 0 61500\n\
             lake_task_end_ts{task=\"day_seal\",venue=\"bybit\"} 61 61500\n\
             lake_task_seconds{task=\"day_seal\",venue=\"bybit\"} 1.5 61500\n\
             lake_task_value{task=\"day_seal\",venue=\"bybit\"} 2 61500\n"
        );
        let bad = lines("bybit", Task::DaySeal, State::Fail, 1.5, 2.0, 61_500);
        assert_eq!(bad.lines().count(), 2);
        assert!(bad.starts_with("lake_task_state{task=\"day_seal\",venue=\"bybit\"} 3 "));
    }
}
