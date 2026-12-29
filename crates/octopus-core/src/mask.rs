//! Observation masking (ADR-006): old tool outputs are replaced by a short
//! placeholder; the model's own reasoning and actions stay intact.
//!
//! Masking rewrites earlier messages, which breaks the provider's prompt-cache
//! prefix. To keep the prefix stable most of the time, outputs are masked in
//! batches: the masked set only grows every `batch` new tool results.
//!
//! A model whose thinking goes back to it loses that thinking as well, from
//! the first message that is changed on (ADR-108). Once there is any, outputs
//! are masked only when the conversation has grown past `room`, and then as
//! many as may be, so that it seldom happens.

use octopus_providers::{Block, Message, Role};

#[derive(Debug, Clone, Copy)]
pub struct MaskPolicy {
    /// Most recent tool results always shown in full.
    pub keep_recent: usize,
    /// Mask in steps of this many results (1 = mask as soon as possible).
    pub batch: usize,
    /// What a conversation with thinking in it may hold, in characters,
    /// before anything is masked.
    pub room: usize,
}

impl Default for MaskPolicy {
    fn default() -> Self {
        Self {
            keep_recent: 8,
            batch: 8,
            // About 120,000 tokens. Models that think unasked read a million.
            room: 300_000,
        }
    }
}

fn placeholder(name: &str, bytes: usize) -> String {
    format!(
        "[older {name} output hidden to save context ({bytes} bytes); run the tool again if you need it]"
    )
}

/// How many of the oldest tool results are masked. It is found by going
/// through the conversation as it grew, so that every call comes to the same
/// answer about what an earlier one saw.
fn to_mask(messages: &[Message], policy: MaskPolicy) -> usize {
    let batch = policy.batch.max(1);
    // What masking each result so far would save.
    let mut saves: Vec<usize> = Vec::new();
    let mut masked = 0;
    let mut shown = 0;
    let mut room = policy.room;
    let mut thinks = false;
    // How much of what is shown is thinking.
    let mut thought = 0;
    for m in messages {
        for b in &m.content {
            shown += b.size();
            match b {
                Block::Thinking { .. } => {
                    thinks = true;
                    thought += b.size();
                }
                Block::ToolResult { name, content, .. } => saves.push(
                    content
                        .len()
                        .saturating_sub(placeholder(name, content.len()).len()),
                ),
                _ => {}
            }
        }
        // The model is asked after what the user's side says.
        if m.role != Role::User {
            continue;
        }
        let maskable = saves.len().saturating_sub(policy.keep_recent);
        let now = if !thinks {
            maskable / batch * batch
        } else if shown > room {
            maskable
        } else {
            masked
        };
        if now > masked {
            shown -= saves[masked..now].iter().sum::<usize>();
            masked = now;
            if thinks {
                // It is not sent behind what has changed.
                shown -= std::mem::take(&mut thought);
                // If little could be masked, the next result is no reason
                // to do it again.
                room = policy.room.max(shown + shown / 2);
            }
        }
    }
    masked
}

/// Returns a copy of `messages` with older tool results masked.
pub fn mask(messages: &[Message], policy: MaskPolicy) -> Vec<Message> {
    let mut left = to_mask(messages, policy);
    messages
        .iter()
        .map(|m| Message {
            role: m.role,
            content: m
                .content
                .iter()
                .map(|b| match b {
                    Block::ToolResult {
                        id,
                        name,
                        content,
                        is_error,
                    } if left > 0 => {
                        left -= 1;
                        Block::ToolResult {
                            id: id.clone(),
                            name: name.clone(),
                            content: placeholder(name, content.len()),
                            is_error: *is_error,
                        }
                    }
                    other => other.clone(),
                })
                .collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn results(n: usize) -> Vec<Message> {
        (0..n)
            .map(|i| Message {
                role: Role::User,
                content: vec![Block::ToolResult {
                    id: format!("c{i}"),
                    name: "read_file".into(),
                    content: "x".repeat(100),
                    is_error: false,
                }],
            })
            .collect()
    }

    fn masked_count(m: &[Message]) -> usize {
        m.iter()
            .flat_map(|m| &m.content)
            .filter(
                |b| matches!(b, Block::ToolResult { content, .. } if content.starts_with("[older")),
            )
            .count()
    }

    #[test]
    fn keeps_recent_and_masks_in_batches() {
        let p = MaskPolicy {
            keep_recent: 3,
            batch: 4,
            room: 0,
        };
        assert_eq!(masked_count(&mask(&results(6), p)), 0); // 3 maskable < batch
        assert_eq!(masked_count(&mask(&results(7), p)), 4);
        assert_eq!(masked_count(&mask(&results(10), p)), 4); // prefix unchanged
        assert_eq!(masked_count(&mask(&results(11), p)), 8);
    }

    #[test]
    fn masks_oldest_first() {
        let out = mask(
            &results(5),
            MaskPolicy {
                keep_recent: 1,
                batch: 1,
                room: 0,
            },
        );
        let Block::ToolResult { content, .. } = &out[4].content[0] else {
            panic!("expected tool result")
        };
        assert!(!content.starts_with("[older"));
    }

    /// `n` rounds of a model that thinks, calls a tool and reads 1000
    /// characters.
    fn thoughts(n: usize) -> Vec<Message> {
        results(n)
            .into_iter()
            .flat_map(|mut r| {
                if let Block::ToolResult { content, .. } = &mut r.content[0] {
                    *content = "x".repeat(1_000);
                }
                let thinks = Message {
                    role: Role::Assistant,
                    content: vec![Block::Thinking {
                        data: json!({"type": "thinking", "thinking": "", "signature": "s"}),
                        seal: "seal".into(),
                    }],
                };
                [thinks, r]
            })
            .collect()
    }

    #[test]
    fn a_conversation_with_thinking_is_left_alone_until_it_is_large_and_then_seldom_changed() {
        let p = MaskPolicy {
            keep_recent: 3,
            batch: 1,
            room: 20_000,
        };
        assert_eq!(
            masked_count(&mask(&thoughts(19), p)),
            0,
            "without thinking: 16"
        );
        let counts: Vec<usize> = (1..=100)
            .map(|n| masked_count(&mask(&thoughts(n), p)))
            .collect();
        assert!(counts.is_sorted(), "what is masked stays masked");
        let steps = counts.windows(2).filter(|w| w[0] != w[1]).count();
        assert!((4..=9).contains(&steps), "{steps} changes in 100 rounds");
        let shown = |n: usize| -> usize {
            let m = mask(&thoughts(n), p);
            m.iter().flat_map(|m| &m.content).map(Block::size).sum()
        };
        assert!((1..=100).all(|n| shown(n) <= 21_000), "it stays bounded");
    }

    #[test]
    fn thinking_that_is_no_longer_sent_takes_no_room() {
        let p = MaskPolicy {
            keep_recent: 3,
            batch: 1,
            room: 20_000,
        };
        let mut talk = thoughts(200);
        for b in talk.iter_mut().flat_map(|m| &mut m.content) {
            if let Block::Thinking { data, .. } = b {
                *data = json!({"type": "thinking", "signature": "s".repeat(1_000)});
            }
        }
        // A round is 2000 characters, so 10 rounds fill the room.
        for n in 1..=200 {
            let left = n - masked_count(&mask(&talk[..2 * n], p));
            assert!(left <= 14, "{left} results are shown after {n} rounds");
        }
    }

    #[test]
    fn what_was_masked_before_the_first_thought_stays_masked() {
        let p = MaskPolicy {
            keep_recent: 1,
            batch: 2,
            room: 1_000_000,
        };
        let mut talk = results(5);
        assert_eq!(masked_count(&mask(&talk, p)), 4);
        talk.extend(thoughts(6));
        assert_eq!(masked_count(&mask(&talk, p)), 4);
    }

    #[test]
    fn large_results_that_cannot_be_masked_do_not_change_it_at_every_call() {
        let p = MaskPolicy {
            keep_recent: 4,
            batch: 1,
            room: 2_000,
        };
        let counts: Vec<usize> = (1..=24)
            .map(|n| masked_count(&mask(&thoughts(n), p)))
            .collect();
        let steps = counts.windows(2).filter(|w| w[0] != w[1]).count();
        assert!(steps <= 14, "{steps} changes in 24 rounds: {counts:?}");
    }
}
