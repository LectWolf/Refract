use serde::{Deserialize, Serialize};

use crate::{
    error::{CanonicalError, FirstByteBarrier},
    request::OpaqueReasoning,
    response::StopReason,
    usage::{NormalizedUsage, UsageUpdateMode},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BlockKind {
    Text,
    Reasoning,
    RedactedReasoning { data: String },
    ToolCall { id: String, name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum IrStreamEvent {
    MessageStart {
        response_id: String,
        model: String,
        initial_usage: Option<NormalizedUsage>,
    },
    BlockStart {
        index: u32,
        kind: BlockKind,
    },
    TextDelta {
        index: u32,
        delta: String,
    },
    ReasoningDelta {
        index: u32,
        delta: String,
    },
    ReasoningOpaqueDelta {
        index: u32,
        opaque: OpaqueReasoning,
    },
    ToolCallArgsDelta {
        index: u32,
        arguments_delta: String,
    },
    BlockStop {
        index: u32,
    },
    UsageUpdate {
        mode: UsageUpdateMode,
        usage: NormalizedUsage,
    },
    MessageStop {
        stop_reason: StopReason,
    },
    KeepAlive,
    Error(CanonicalError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamPhase {
    Init,
    Open,
    Finished,
    Errored,
}

/// Validates and normalizes streaming IR transitions across mismatched provider dialects.
/// Automatically closes unclosed blocks on block switches or stream completion.
#[derive(Debug, Clone)]
pub struct StreamStateMachine {
    phase: StreamPhase,
    next_block_index: u32,
    active_block: Option<(u32, BlockKind)>,
    usage: NormalizedUsage,
    barrier: FirstByteBarrier,
}

impl Default for StreamStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamStateMachine {
    pub fn new() -> Self {
        Self {
            phase: StreamPhase::Init,
            next_block_index: 0,
            active_block: None,
            usage: NormalizedUsage::default(),
            barrier: FirstByteBarrier::PreFirstByte,
        }
    }

    pub fn barrier(&self) -> FirstByteBarrier {
        self.barrier
    }

    /// Marks that at least one business byte has been flushed to the downstream client.
    pub fn mark_first_byte_committed(&mut self) {
        self.barrier.commit();
    }

    pub fn usage(&self) -> &NormalizedUsage {
        &self.usage
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.phase, StreamPhase::Finished | StreamPhase::Errored)
    }

    pub fn active_block_index(&self) -> Option<u32> {
        self.active_block.as_ref().map(|(index, _)| *index)
    }

    /// Pushes one raw IR event and returns a normalized, invariant-preserving event sequence.
    pub fn push(&mut self, event: IrStreamEvent) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        if matches!(event, IrStreamEvent::KeepAlive) {
            return Ok(vec![IrStreamEvent::KeepAlive]);
        }

        if self.is_finished() {
            return Err(CanonicalError::codec(
                "cannot push IR stream events after stream has finished",
            ));
        }

        let mut out = Vec::with_capacity(2);
        match event {
            IrStreamEvent::MessageStart {
                response_id,
                model,
                initial_usage,
            } => {
                if self.phase != StreamPhase::Init {
                    return Err(CanonicalError::codec(
                        "duplicate MessageStart in stream state machine",
                    ));
                }
                self.phase = StreamPhase::Open;
                if let Some(ref u) = initial_usage {
                    self.usage.merge(UsageUpdateMode::MergeDelta, u);
                }
                out.push(IrStreamEvent::MessageStart {
                    response_id,
                    model,
                    initial_usage,
                });
            }
            IrStreamEvent::BlockStart { index, kind } => {
                self.ensure_open(&mut out);
                if let Some((prev_idx, _)) = self.active_block.take() {
                    out.push(IrStreamEvent::BlockStop { index: prev_idx });
                }
                self.next_block_index = self.next_block_index.max(index.saturating_add(1));
                self.active_block = Some((index, kind.clone()));
                out.push(IrStreamEvent::BlockStart { index, kind });
            }
            IrStreamEvent::TextDelta { index, delta } => {
                self.ensure_open(&mut out);
                self.ensure_block(index, BlockKind::Text, &mut out);
                out.push(IrStreamEvent::TextDelta { index, delta });
            }
            IrStreamEvent::ReasoningDelta { index, delta } => {
                self.ensure_open(&mut out);
                self.ensure_block(index, BlockKind::Reasoning, &mut out);
                out.push(IrStreamEvent::ReasoningDelta { index, delta });
            }
            IrStreamEvent::ReasoningOpaqueDelta { index, opaque } => {
                self.ensure_open(&mut out);
                if self.active_block.is_none() {
                    self.ensure_block(index, BlockKind::Reasoning, &mut out);
                }
                out.push(IrStreamEvent::ReasoningOpaqueDelta { index, opaque });
            }
            IrStreamEvent::ToolCallArgsDelta {
                index,
                arguments_delta,
            } => {
                self.ensure_open(&mut out);
                let Some((active_idx, BlockKind::ToolCall { .. })) = &self.active_block else {
                    return Err(CanonicalError::codec(
                        "ToolCallArgsDelta received without an active ToolCall block",
                    ));
                };
                if *active_idx != index {
                    return Err(CanonicalError::codec(format!(
                        "ToolCallArgsDelta block index mismatch: expected {active_idx}, got {index}"
                    )));
                }
                out.push(IrStreamEvent::ToolCallArgsDelta {
                    index,
                    arguments_delta,
                });
            }
            IrStreamEvent::BlockStop { index } => {
                if let Some((active_idx, _)) = self.active_block.take() {
                    if active_idx != index {
                        return Err(CanonicalError::codec(format!(
                            "BlockStop index mismatch: expected {active_idx}, got {index}"
                        )));
                    }
                    out.push(IrStreamEvent::BlockStop { index });
                }
            }
            IrStreamEvent::UsageUpdate { mode, usage } => {
                self.ensure_open(&mut out);
                self.usage.merge(mode, &usage);
                out.push(IrStreamEvent::UsageUpdate { mode, usage });
            }
            IrStreamEvent::MessageStop { stop_reason } => {
                self.ensure_open(&mut out);
                if let Some((active_idx, _)) = self.active_block.take() {
                    out.push(IrStreamEvent::BlockStop { index: active_idx });
                }
                self.phase = StreamPhase::Finished;
                out.push(IrStreamEvent::MessageStop { stop_reason });
            }
            IrStreamEvent::Error(err) => {
                if let Some((active_idx, _)) = self.active_block.take() {
                    out.push(IrStreamEvent::BlockStop { index: active_idx });
                }
                self.phase = StreamPhase::Errored;
                out.push(IrStreamEvent::Error(err));
            }
            IrStreamEvent::KeepAlive => unreachable!(),
        }
        Ok(out)
    }

    fn ensure_open(&mut self, out: &mut Vec<IrStreamEvent>) {
        if self.phase == StreamPhase::Init {
            self.phase = StreamPhase::Open;
            out.push(IrStreamEvent::MessageStart {
                response_id: String::new(),
                model: String::new(),
                initial_usage: None,
            });
        }
    }

    fn ensure_block(&mut self, index: u32, kind: BlockKind, out: &mut Vec<IrStreamEvent>) {
        match &self.active_block {
            Some((active_idx, active_kind)) if *active_idx == index && *active_kind == kind => {}
            Some((active_idx, _)) => {
                let prev = *active_idx;
                self.active_block = Some((index, kind.clone()));
                self.next_block_index = self.next_block_index.max(index.saturating_add(1));
                out.push(IrStreamEvent::BlockStop { index: prev });
                out.push(IrStreamEvent::BlockStart { index, kind });
            }
            None => {
                self.active_block = Some((index, kind.clone()));
                self.next_block_index = self.next_block_index.max(index.saturating_add(1));
                out.push(IrStreamEvent::BlockStart { index, kind });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{ErrorKind, RetryDisposition};

    #[test]
    fn state_machine_auto_closes_blocks_across_thinking_text_tool_switch() {
        let mut sm = StreamStateMachine::new();

        let e1 = sm
            .push(IrStreamEvent::MessageStart {
                response_id: "resp_1".into(),
                model: "claude-sonnet-4-5".into(),
                initial_usage: Some(NormalizedUsage::from_anthropic(100, 50, 0, 10, 0, 0)),
            })
            .unwrap();
        assert_eq!(e1.len(), 1);

        let e2 = sm
            .push(IrStreamEvent::ReasoningDelta {
                index: 0,
                delta: "let me think".into(),
            })
            .unwrap();
        assert!(matches!(e2[0], IrStreamEvent::BlockStart { index: 0, .. }));
        assert!(matches!(e2[1], IrStreamEvent::ReasoningDelta { index: 0, .. }));

        // Switching to text without explicit BlockStop(0) auto-emits BlockStop(0) before BlockStart(1).
        let e3 = sm
            .push(IrStreamEvent::TextDelta {
                index: 1,
                delta: "hello".into(),
            })
            .unwrap();
        assert_eq!(e3.len(), 3);
        assert!(matches!(e3[0], IrStreamEvent::BlockStop { index: 0 }));
        assert!(matches!(e3[1], IrStreamEvent::BlockStart { index: 1, .. }));
        assert!(matches!(e3[2], IrStreamEvent::TextDelta { index: 1, .. }));

        let e4 = sm
            .push(IrStreamEvent::BlockStart {
                index: 2,
                kind: BlockKind::ToolCall {
                    id: "call_1".into(),
                    name: "read_file".into(),
                },
            })
            .unwrap();
        assert!(matches!(e4[0], IrStreamEvent::BlockStop { index: 1 }));
        assert!(matches!(e4[1], IrStreamEvent::BlockStart { index: 2, .. }));

        let e5 = sm
            .push(IrStreamEvent::ToolCallArgsDelta {
                index: 2,
                arguments_delta: "{\"path\":\"a\"}".into(),
            })
            .unwrap();
        assert_eq!(e5.len(), 1);

        sm.push(IrStreamEvent::UsageUpdate {
            mode: UsageUpdateMode::MergeDelta,
            usage: NormalizedUsage::from_anthropic(0, 0, 0, 0, 0, 42),
        })
        .unwrap();

        let e6 = sm
            .push(IrStreamEvent::MessageStop {
                stop_reason: StopReason::ToolUse,
            })
            .unwrap();
        assert!(matches!(e6[0], IrStreamEvent::BlockStop { index: 2 }));
        assert!(matches!(
            e6[1],
            IrStreamEvent::MessageStop {
                stop_reason: StopReason::ToolUse
            }
        ));
        assert_eq!(sm.usage().uncached_input_tokens, 100);
        assert_eq!(sm.usage().cache_read_tokens, 50);
        assert_eq!(sm.usage().output_tokens, 42);
    }

    #[test]
    fn keepalive_does_not_commit_barrier_and_error_respects_barrier() {
        let mut sm = StreamStateMachine::new();
        sm.push(IrStreamEvent::KeepAlive).unwrap();
        assert!(!sm.barrier().is_committed());

        let err = CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            503,
            "Service temporarily unavailable",
        );
        assert_eq!(
            err.retry_disposition(sm.barrier()),
            RetryDisposition::FailoverNextAccount
        );

        sm.mark_first_byte_committed();
        assert_eq!(
            err.retry_disposition(sm.barrier()),
            RetryDisposition::PostFirstByteFatal
        );
    }
}
