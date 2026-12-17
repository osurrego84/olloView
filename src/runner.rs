// Collection Runner: ejecuta en orden los requests de una colección o carpeta,
// con sus tests, pasando las variables extraídas de un request al siguiente.

use crate::checks::{self, TestResult};
use crate::http;
use crate::model::*;
use crate::script;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct RunResult {
    pub iteration: u32,
    pub name: String,
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub elapsed_ms: u64,
    pub tests: Vec<TestResult>,
    pub console: Vec<script::ConsoleLine>,
}

impl RunResult {
    pub fn passed(&self) -> bool {
        self.error.is_none() && self.tests.iter().all(|t| t.passed)
    }
}

pub enum RunMsg {
    /// Empieza el request n.º `index` (0..total) de la iteración.
    Running {
        iteration: u32,
        index: usize,
        name: String,
    },
    Done(RunResult),
    /// Variable cambiada durante la ejecución (para aplicarla también a los datos de la app).
    Var(script::VarChange),
    Finished {
        cancelled: bool,
    },
}

pub struct RunHandle {
    pub rx: Receiver<RunMsg>,
    cancel: Arc<AtomicBool>,
}

impl RunHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Lanza la ejecución. `store` es una copia: las variables cambian en la copia y se
/// avisan con `RunMsg::VarSet` para que la app las guarde.
pub fn start(
    mut store: Store,
    col: u64,
    folder: Option<String>,
    iterations: u32,
    delay_ms: u64,
    repaint: impl Fn() + Send + 'static,
) -> RunHandle {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    std::thread::spawn(move || {
        let requests: Vec<Request> = store
            .collection(col)
            .map(|c| {
                c.requests_in(folder.as_deref())
                    .into_iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let send = |msg| {
            let _ = tx.send(msg);
            repaint();
        };
        let mut cancelled = false;
        let total = iterations.max(1);
        'outer: for iteration in 1..=total {
            let mut index = 0;
            let mut steps = 0;
            while index < requests.len() {
                let req = &requests[index];
                if stop.load(Ordering::Relaxed) {
                    cancelled = true;
                    break 'outer;
                }
                send(RunMsg::Running {
                    iteration,
                    index,
                    name: req.name.clone(),
                });
                let ex = script::exchange(&store, Some(col), req, (iteration, total), http::send);
                let vars = script::VarMaps::from_store(&store, Some(col)).vars();
                let mut result = RunResult {
                    iteration,
                    name: req.name.clone(),
                    method: ex.request.method.clone(),
                    url: ex.request.url.clone(),
                    status: None,
                    error: None,
                    elapsed_ms: 0,
                    tests: ex.tests.clone(),
                    console: ex.console.clone(),
                };
                for change in &ex.changes {
                    script::apply_change(&mut store, Some(col), change);
                    send(RunMsg::Var(change.clone()));
                }
                match &ex.result {
                    Ok(resp) => {
                        result.status = Some(resp.status);
                        result.elapsed_ms = resp.elapsed_ms;
                        let mut rules = checks::run_tests(&req.tests, resp, &vars);
                        rules.append(&mut result.tests);
                        result.tests = rules;
                        for (scope, name, value) in checks::run_extractions(&req.extract, resp) {
                            checks::set_var(&mut store, Some(col), scope, &name, &value);
                            send(RunMsg::Var(script::VarChange {
                                scope,
                                name,
                                value: Some(value),
                            }));
                        }
                    }
                    Err(e) => result.error = Some(e.clone()),
                }
                send(RunMsg::Done(result));
                if delay_ms > 0 {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                }
                // pm.execution.setNextRequest: salta a otro request o termina la iteración.
                index = match &ex.next_request {
                    None => index + 1,
                    Some(None) => requests.len(),
                    Some(Some(name)) => requests
                        .iter()
                        .position(|r| &r.name == name)
                        .unwrap_or(requests.len()),
                };
                steps += 1;
                // Evita bucles infinitos con setNextRequest.
                if steps > requests.len() * 50 + 100 {
                    break;
                }
            }
        }
        send(RunMsg::Finished { cancelled });
    });
    RunHandle { rx, cancel }
}
