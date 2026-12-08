//! Observation masking (ADR-006): old tool outputs are replaced by a short
//! placeholder; the model's own reasoning and actions stay intact.
//!
//! Masking rewrites earlier messages, which breaks the provider's prompt-cache
//! prefix. To keep the prefix stable most of the time, outputs are masked in
//! batches: the masked set only grows every `batch` new tool results.

use director_providers::{Block, Message};

#[derive(Debug, Clone, Copy)]
pub struct MaskPolicy {
    /// Most recent tool results always shown in full.
    pub keep_recent: usize,
    /// Mask in steps of this many results (1 = mask as soon as possible).
    pub batch: usize,
}

impl Default for MaskPolicy {
    fn default() -> Self {
        Self {
            keep_recent: 8,
            batch: 8,
        }
    }
}

/// Returns a copy of `messages` with older tool results masked.
pub fn mask(messages: &[Message], policy: MaskPolicy) -> Vec<Message> {
    let total = messages
        .iter()
        .flat_map(|m| &m.content)
        .filter(|b| matches!(b, Block::ToolResult { .. }))
        .count();
    let maskable = total.saturating_sub(policy.keep_recent);
    let batch = policy.batch.max(1);
    let mut to_mask = maskable / batch * batch;

    messages
        .iter()
        .map(|m| Message {
            role: m.role,
            content: m
                .content
                .iter()
                .map(|b| match b {
                    Block::ToolResult { id, name, content, is_error } if to_mask > 0 => {
                        to_mask -= 1;
                        Block::ToolResult {
                            id: id.clone(),
                            name: name.clone(),
                            content: format!("[older {name} output hidden to save context ({} bytes); run the tool again if you need it]", content.len()),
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
    use director_providers::Role;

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
            },
        );
        let Block::ToolResult { content, .. } = &out[4].content[0] else {
            panic!("expected tool result")
        };
        assert!(!content.starts_with("[older"));
    }
}
