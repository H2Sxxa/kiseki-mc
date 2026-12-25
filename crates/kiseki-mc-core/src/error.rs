//! Typed error definitions for the `kiseki-mc-core` SC scheduler and protocol bridge.

use thiserror::Error;

/// Errors returned by `kiseki-mc-core` server/client schedulers, spell registry, and codec.
#[derive(Debug, Error)]
pub enum BridgeError {
    /// Error propagated from `kiseki-ir`.
    #[error("kiseki ir error: {0}")]
    Ir(#[from] kiseki_ir::IrError),

    /// Error propagated from `kiseki-core`.
    #[error("kiseki core error: {0}")]
    Core(#[from] kiseki_core::CoreError),

    /// Error propagated from `kiseki-dsl` compilation.
    #[error("kiseki dsl error: {0}")]
    Dsl(#[from] kiseki_dsl::DslError),

    /// Requested Minecraft dimension has not been initialized.
    #[error("dimension {0} is not loaded")]
    DimensionNotFound(u32),

    /// Referenced spell ID is not registered in the [`crate::SpellRegistry`].
    #[error("spell id {0} is not registered")]
    SpellNotRegistered(u32),

    /// Referenced cast ID does not exist in the active scheduler.
    #[error("cast id {0} not found")]
    CastNotFound(u64),

    /// Caller supplied a non-finite or inverted time interval.
    #[error("invalid time window [{start}, {end}]")]
    InvalidTimeWindow {
        /// Inclusive window start timestamp in seconds.
        start: f64,
        /// Inclusive window end timestamp in seconds.
        end: f64,
    },

    /// Spell manifest requires host bindings (`asset`, `anchor`, `material`, `param`, or `tag`)
    /// that were not supplied.
    #[error("missing required bindings for spell {spell_id}: {summary}")]
    MissingBindings {
        /// Registered spell identifier.
        spell_id: u32,
        /// Categorized summary of all missing bindings across all 5 manifest kinds.
        summary: String,
    },

    /// Malformed or truncated binary `SyncPacket` payload.
    #[error("invalid sync packet: {reason}")]
    InvalidPacket {
        /// Human-readable reason describing why decoding failed.
        reason: &'static str,
    },

    /// Caller supplied a destination buffer smaller than the exported frame bytes.
    #[error("output buffer too small: required {required} bytes, provided {provided} bytes")]
    BufferTooSmall {
        /// Number of bytes required for the exported frame.
        required: usize,
        /// Number of bytes available in the caller's slice.
        provided: usize,
    },
}
