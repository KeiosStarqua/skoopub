//! The threaded scheduler: bounded parallelism, resource locks and skip rules.

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;

use crate::plan::{Plan, StepOutcome};

/// Phase 1 in `manifests/phases.json`: a failure here aborts the run, as in
/// `core/setup/flow.ps1`. Later phases only report their failures.
const FATAL_PHASE: &str = "core-terminal";

/// Outcomes of the steps that ran, plus the names of steps that never did.
#[derive(Default)]
pub struct RunReport {
    pub outcomes: Vec<(String, StepOutcome)>,
    pub skipped: Vec<String>,
}

impl RunReport {
    /// Names of steps whose callback reported failure.
    pub fn failed(&self) -> Vec<&str> {
        self.outcomes
            .iter()
            .filter(|(_, outcome)| !outcome.ok)
            .map(|(name, _)| name.as_str())
            .collect()
    }

    /// Names of steps that were never started (a failed dependency or a fatal stop).
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Pending,
    Running,
    Finished,
    Skipped,
}

struct Scheduler<'a> {
    plan: &'a Plan,
    dependents: Vec<Vec<usize>>,
    remaining: Vec<usize>,
    status: Vec<Status>,
    busy: HashMap<String, usize>,
    report: RunReport,
    fatal: bool,
    running: usize,
}

impl<'a> Scheduler<'a> {
    fn new(plan: &'a Plan) -> Self {
        let mut dependents = vec![Vec::new(); plan.steps.len()];
        let mut remaining = vec![0usize; plan.steps.len()];
        for (idx, step) in plan.steps.iter().enumerate() {
            remaining[idx] = step.dependencies.len();
            for dep in &step.dependencies {
                dependents[plan.names[dep]].push(idx);
            }
        }
        Self {
            plan,
            dependents,
            remaining,
            status: vec![Status::Pending; plan.steps.len()],
            busy: HashMap::new(),
            report: RunReport::default(),
            fatal: false,
            running: 0,
        }
    }

    fn runnable(&self, idx: usize) -> bool {
        self.status[idx] == Status::Pending
            && self.remaining[idx] == 0
            && self.plan.steps[idx]
                .resource
                .as_ref()
                .map_or(true, |key| !self.busy.contains_key(key))
    }

    /// Records one finished step and propagates its failure.
    fn finish(&mut self, idx: usize, outcome: StepOutcome) {
        self.status[idx] = Status::Finished;
        self.running -= 1;
        if let Some(key) = &self.plan.steps[idx].resource {
            self.busy.remove(key);
        }
        for &dependent in &self.dependents[idx] {
            self.remaining[dependent] -= 1;
        }
        if !outcome.ok {
            if self.plan.steps[idx].phase == FATAL_PHASE {
                self.fatal = true;
            }
            let dependents = self.dependents[idx].clone();
            for dependent in dependents {
                self.skip(dependent);
            }
        }
        self.report
            .outcomes
            .push((self.plan.steps[idx].name.clone(), outcome));
    }

    /// Skips a step and everything that depends on it, transitively.
    fn skip(&mut self, idx: usize) {
        if self.status[idx] != Status::Pending {
            return;
        }
        self.status[idx] = Status::Skipped;
        self.report.skipped.push(self.plan.steps[idx].name.clone());
        let dependents = self.dependents[idx].clone();
        for dependent in dependents {
            self.skip(dependent);
        }
    }
}

/// Runs the plan with at most `parallelism` callbacks at a time; a value of 0
/// is treated as 1. Steps sharing a resource key never overlap.
///
/// An invalid plan runs nothing and yields one failed outcome named `""`
/// carrying the validation error. Phase-1 failures stop new steps from being
/// launched; already-running callbacks finish and are reported.
pub fn run_plan(plan: &Plan, parallelism: usize) -> RunReport {
    if let Err(err) = plan.validate() {
        let mut report = RunReport::default();
        report
            .outcomes
            .push((String::new(), StepOutcome::new(false, err)));
        return report;
    }
    let mut sched = Scheduler::new(plan);

    let n = plan.steps.len();
    let limit = parallelism.max(1);
    let (tx, rx) = mpsc::channel::<(usize, StepOutcome)>();
    let mut handles = Vec::new();
    let mut started = 0;

    while started < n && !sched.fatal {
        while let Ok((idx, outcome)) = rx.try_recv() {
            sched.finish(idx, outcome);
        }
        if sched.fatal {
            break;
        }

        let mut launched = false;
        for idx in 0..n {
            if sched.running >= limit {
                break;
            }
            if !sched.runnable(idx) {
                continue;
            }
            sched.status[idx] = Status::Running;
            sched.running += 1;
            started += 1;
            if let Some(key) = &plan.steps[idx].resource {
                sched.busy.insert(key.clone(), idx);
            }
            let step = Arc::clone(&plan.steps[idx]);
            let tx = tx.clone();
            handles.push(thread::spawn(move || {
                let outcome = (step.run)();
                let _ = tx.send((idx, outcome));
            }));
            launched = true;
        }

        if !launched {
            if sched.running == 0 {
                break;
            }
            match rx.recv() {
                Ok((idx, outcome)) => sched.finish(idx, outcome),
                Err(_) => break,
            }
        }
    }

    drop(tx);
    while sched.running > 0 {
        match rx.recv() {
            Ok((idx, outcome)) => sched.finish(idx, outcome),
            Err(_) => break,
        }
    }
    for handle in handles {
        let _ = handle.join();
    }
    for idx in 0..n {
        if sched.status[idx] == Status::Pending {
            sched.skip(idx);
        }
    }
    sched.report
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread::sleep;
    use std::time::Duration;

    use super::*;
    use crate::plan::Step;

    fn run_step<F>(name: &str, phase: &str, deps: &[&str], resource: Option<&str>, f: F) -> Step
    where
        F: Fn() -> StepOutcome + Send + Sync + 'static,
    {
        Step {
            name: name.into(),
            phase: phase.into(),
            dependencies: deps.iter().map(|s| (*s).into()).collect(),
            resource: resource.map(str::to_string),
            run: Box::new(f),
        }
    }

    fn ok_step(name: &str, phase: &str, deps: &[&str]) -> Step {
        run_step(name, phase, deps, None, || StepOutcome::new(true, "ok"))
    }

    #[test]
    fn bounded_parallelism() {
        let current = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut plan = Plan::new();
        for i in 0..6 {
            let current = Arc::clone(&current);
            let peak = Arc::clone(&peak);
            plan.add_step(run_step(&format!("s{i}"), "shell", &[], None, move || {
                let now = current.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                sleep(Duration::from_millis(30));
                current.fetch_sub(1, Ordering::SeqCst);
                StepOutcome::new(true, "ok")
            }))
            .unwrap();
        }
        let report = run_plan(&plan, 3);
        assert!(report.failed().is_empty());
        let peak = peak.load(Ordering::SeqCst);
        assert!(peak <= 3, "more than 3 concurrent steps: {peak}");
        assert!(peak > 1, "steps did not overlap: {peak}");
    }

    #[test]
    fn resource_key_serializes_steps() {
        let current = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut plan = Plan::new();
        for i in 0..4 {
            let current = Arc::clone(&current);
            let peak = Arc::clone(&peak);
            plan.add_step(run_step(
                &format!("s{i}"),
                "shell",
                &[],
                Some("db"),
                move || {
                    let now = current.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    sleep(Duration::from_millis(20));
                    current.fetch_sub(1, Ordering::SeqCst);
                    StepOutcome::new(true, "ok")
                },
            ))
            .unwrap();
        }
        let report = run_plan(&plan, 4);
        assert!(report.failed().is_empty());
        assert_eq!(peak.load(Ordering::SeqCst), 1);
        assert_eq!(report.outcomes.len(), 4);
    }

    #[test]
    fn failed_step_skips_dependents() {
        let mut plan = Plan::new();
        plan.add_step(run_step("a", "apps", &[], None, || {
            StepOutcome::new(false, "boom")
        }))
        .unwrap();
        plan.add_step(ok_step("b", "apps", &["a"])).unwrap();
        plan.add_step(ok_step("c", "apps", &["b"])).unwrap();
        plan.add_step(ok_step("d", "shell", &[])).unwrap();

        let report = run_plan(&plan, 4);
        assert_eq!(report.failed(), vec!["a"]);
        assert_eq!(report.skipped().to_vec(), vec!["b", "c"]);
        assert!(report.outcomes.iter().any(|(name, o)| name == "d" && o.ok));
    }

    #[test]
    fn phase1_failure_is_fatal() {
        // `gate` is still running when `fatal` fails fast, so `later` is still
        // pending when the fatal stop is observed.
        let mut plan = Plan::new();
        plan.add_step(run_step("gate", "shell", &[], None, || {
            sleep(Duration::from_millis(80));
            StepOutcome::new(true, "ok")
        }))
        .unwrap();
        plan.add_step(run_step("fatal", "core-terminal", &[], None, || {
            StepOutcome::new(false, "phase 1 down")
        }))
        .unwrap();
        let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&ran);
        plan.add_step(run_step("later", "shell", &["gate"], None, move || {
            flag.store(true, Ordering::SeqCst);
            StepOutcome::new(true, "ok")
        }))
        .unwrap();

        let report = run_plan(&plan, 4);
        assert_eq!(report.failed(), vec!["fatal"]);
        assert_eq!(report.skipped().to_vec(), vec!["later"]);
        assert!(!ran.load(Ordering::SeqCst));
    }

    #[test]
    fn later_phase_failure_leaves_unrelated_steps_running() {
        let mut plan = Plan::new();
        plan.add_step(run_step("bad", "apps", &[], None, || {
            StepOutcome::new(false, "boom")
        }))
        .unwrap();
        plan.add_step(run_step("good", "shell", &[], None, || {
            sleep(Duration::from_millis(20));
            StepOutcome::new(true, "ok")
        }))
        .unwrap();
        let report = run_plan(&plan, 2);
        assert_eq!(report.failed(), vec!["bad"]);
        assert!(report
            .outcomes
            .iter()
            .any(|(name, o)| name == "good" && o.ok));
        assert!(report.skipped().is_empty());
    }

    #[test]
    fn invalid_plan_runs_nothing() {
        let mut plan = Plan::new();
        plan.add_step(ok_step("a", "shell", &["missing"])).unwrap();
        let report = run_plan(&plan, 2);
        assert!(report.outcomes.len() == 1 && !report.outcomes[0].1.ok);
        assert!(report.outcomes[0].1.message.contains("unknown dependency"));
    }
}
