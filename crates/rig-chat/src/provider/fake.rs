//! A provider that follows a script, for tests here and in `rigd`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use tokio::sync::Semaphore;

use super::{Ask, End, Provider, ToolUpdate, Turn, TurnIo, Update};

#[derive(Debug, Clone)]
pub enum Step {
    Session(String),
    Text(String, String),
    Message(String, String),
    Tool(ToolUpdate),
    /// Asks, waits, and says `allowed` or `denied` in a message.
    Ask(String, Ask),
    /// Asks and goes on without the answer.
    AskOnly(String, Ask),
    Withdraw(String),
    /// Waits for a permit, so that a test can hold a turn open.
    Gate(Arc<Semaphore>),
    /// Works until it is stopped.
    UntilStopped,
    /// Works and does not listen to a stop.
    Deaf,
    Panic,
    End(End),
}

/// Plays one script a turn, then completes turns at once.
#[derive(Default)]
pub struct Fake {
    scripts: Mutex<VecDeque<Vec<Step>>>,
    turns: Mutex<Vec<Turn>>,
}

impl Fake {
    pub fn new(scripts: impl IntoIterator<Item = Vec<Step>>) -> Arc<Self> {
        Arc::new(Self {
            scripts: Mutex::new(scripts.into_iter().collect()),
            turns: Mutex::default(),
        })
    }

    /// The turns it was given so far.
    pub fn turns(&self) -> Vec<Turn> {
        self.turns.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

impl Provider for Fake {
    fn run(&self, turn: Turn, mut io: TurnIo) -> BoxFuture<'static, End> {
        let mut turns = self.turns.lock().unwrap_or_else(|p| p.into_inner());
        turns.push(turn);
        let mut scripts = self.scripts.lock().unwrap_or_else(|p| p.into_inner());
        let script = scripts.pop_front().unwrap_or_default();
        Box::pin(async move {
            for step in script {
                match step {
                    Step::Session(id) => io.send(Update::Session(id)).await,
                    Step::Text(id, text) => io.send(Update::Text { id, text }).await,
                    Step::Message(id, text) => io.send(Update::Message { id, text }).await,
                    Step::Tool(tool) => io.send(Update::Tool(tool)).await,
                    Step::Ask(id, ask) => {
                        let answer = io.ask(id.clone(), ask).await;
                        tokio::select! {
                            answer = answer => {
                                let text = match answer {
                                    Ok(true) => "allowed",
                                    Ok(false) => "denied",
                                    Err(_) => "no answer",
                                };
                                io.send(Update::Message {
                                    id: format!("{id}-answer"),
                                    text: text.to_owned(),
                                })
                                .await;
                            }
                            () = io.stopped() => return End::Stopped,
                        }
                    }
                    Step::AskOnly(id, ask) => drop(io.ask(id, ask).await),
                    Step::Withdraw(id) => io.send(Update::Withdrawn { id }).await,
                    Step::Gate(gate) => {
                        tokio::select! {
                            permit = gate.acquire() => {
                                if let Ok(permit) = permit {
                                    permit.forget();
                                }
                            }
                            () = io.stopped() => return End::Stopped,
                        }
                    }
                    Step::UntilStopped => {
                        io.stopped().await;
                        return End::Stopped;
                    }
                    Step::Deaf => std::future::pending::<()>().await,
                    Step::Panic => panic!("the script says so"),
                    Step::End(end) => return end,
                }
            }
            End::Completed
        })
    }
}
