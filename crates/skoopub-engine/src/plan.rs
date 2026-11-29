//! Steps and plans: the pure, dependency-free part of the scheduler.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// What one step's callback reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepOutcome {
    pub ok: bool,
    pub message: String,
}

impl StepOutcome {
    pub fn new(ok: bool, message: impl Into<String>) -> Self {
        Self {
            ok,
            message: message.into(),
        }
    }
}

/// A step's callback. `Send + Sync` so it can run on a worker thread.
pub type StepRun = Box<dyn Fn() -> StepOutcome + Send + Sync>;

/// One unit of work in a [`Plan`].
pub struct Step {
    pub name: String,
    /// Phase name. Only `core-terminal` failures abort the whole run.
    pub phase: String,
    pub dependencies: Vec<String>,
    /// Steps sharing a key are serialized.
    pub resource: Option<String>,
    pub run: StepRun,
}

/// An ordered set of named steps. Steps are shared with worker threads as `Arc`s.
#[derive(Clone, Default)]
pub struct Plan {
    pub(crate) steps: Vec<Arc<Step>>,
    pub(crate) names: HashMap<String, usize>,
}

impl Plan {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a step, rejecting a name that is already used.
    pub fn add_step(&mut self, step: Step) -> Result<(), String> {
        if self.names.contains_key(&step.name) {
            return Err(format!("duplicate step name `{}`", step.name));
        }
        self.names.insert(step.name.clone(), self.steps.len());
        self.steps.push(Arc::new(step));
        Ok(())
    }

    /// Checks for duplicate names, unknown dependencies and cycles.
    pub fn validate(&self) -> Result<(), String> {
        self.topo().map(|_| ())
    }

    /// Steps in dependency order (insertion order breaks ties).
    pub fn order(&self) -> Result<Vec<String>, String> {
        Ok(self
            .topo()?
            .into_iter()
            .map(|i| self.steps[i].name.clone())
            .collect())
    }

    /// Kahn's algorithm; also the validation pass for unknown deps and cycles.
    fn topo(&self) -> Result<Vec<usize>, String> {
        let mut dependents = vec![Vec::new(); self.steps.len()];
        let mut remaining = vec![0usize; self.steps.len()];
        for (idx, step) in self.steps.iter().enumerate() {
            for dep in &step.dependencies {
                let Some(&d) = self.names.get(dep) else {
                    return Err(format!(
                        "step `{}` has unknown dependency `{}`",
                        step.name, dep
                    ));
                };
                remaining[idx] += 1;
                dependents[d].push(idx);
            }
        }

        let mut queue: VecDeque<usize> = (0..self.steps.len())
            .filter(|&i| remaining[i] == 0)
            .collect();
        let mut order = Vec::with_capacity(self.steps.len());
        while let Some(idx) = queue.pop_front() {
            order.push(idx);
            for &dependent in &dependents[idx] {
                remaining[dependent] -= 1;
                if remaining[dependent] == 0 {
                    queue.push_back(dependent);
                }
            }
        }

        if order.len() != self.steps.len() {
            let stuck: Vec<&str> = self
                .steps
                .iter()
                .enumerate()
                .filter(|(i, _)| remaining[*i] > 0)
                .map(|(_, step)| step.name.as_str())
                .collect();
            return Err(format!("cycle detected among steps: {}", stuck.join(", ")));
        }
        Ok(order)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_step(name: &str, deps: &[&str]) -> Step {
        Step {
            name: name.into(),
            phase: "shell".into(),
            dependencies: deps.iter().map(|s| (*s).into()).collect(),
            resource: None,
            run: Box::new(|| StepOutcome::new(true, "ok")),
        }
    }

    #[test]
    fn topological_order_respects_dependencies() {
        let mut plan = Plan::new();
        for step in [
            ok_step("a", &[]),
            ok_step("b", &[]),
            ok_step("c", &["a"]),
            ok_step("d", &["b", "c"]),
        ] {
            plan.add_step(step).unwrap();
        }
        let order = plan.order().unwrap();
        let at = |name: &str| order.iter().position(|n| n == name).unwrap();
        assert!(at("a") < at("c"));
        assert!(at("b") < at("d"));
        assert!(at("c") < at("d"));
    }

    #[test]
    fn duplicate_names_are_rejected() {
        let mut plan = Plan::new();
        plan.add_step(ok_step("a", &[])).unwrap();
        let err = plan.add_step(ok_step("a", &[])).unwrap_err();
        assert!(err.contains("duplicate"), "{err}");
        assert_eq!(plan.steps.len(), 1);
    }

    #[test]
    fn unknown_dependency_is_rejected() {
        let mut plan = Plan::new();
        plan.add_step(ok_step("a", &["missing"])).unwrap();
        let err = plan.validate().unwrap_err();
        assert!(
            err.contains("unknown dependency") && err.contains("missing"),
            "{err}"
        );
        assert!(plan.order().is_err());
    }

    #[test]
    fn cycles_are_detected() {
        let mut plan = Plan::new();
        plan.add_step(ok_step("a", &["c"])).unwrap();
        plan.add_step(ok_step("b", &["a"])).unwrap();
        plan.add_step(ok_step("c", &["b"])).unwrap();
        let err = plan.validate().unwrap_err();
        assert!(err.contains("cycle"), "{err}");
    }
}
