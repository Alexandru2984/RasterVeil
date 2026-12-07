use thiserror::Error;

/// Errors produced by the engine. Messages are safe to show to end users;
/// they never contain image data or host paths.
#[derive(Debug, Error, Clone, PartialEq)]
pub enum EngineError {
    #[error("invalid dimensions {width}x{height}")]
    InvalidDimensions { width: u64, height: u64 },
    #[error("memory budget exceeded: {requested} bytes requested, {available} available")]
    MemoryBudgetExceeded { requested: u64, available: u64 },
    #[error("layer {0} not found")]
    LayerNotFound(u64),
    #[error("document {0} not found")]
    DocumentNotFound(u32),
    #[error("layer is locked")]
    LayerLocked,
    #[error("operation not supported for this layer type: {0}")]
    UnsupportedLayerKind(&'static str),
    #[error("invalid parameter: {0}")]
    InvalidParameter(String),
    #[error("decode error: {0}")]
    Decode(String),
    #[error("encode error: {0}")]
    Encode(String),
    #[error("corrupt or unsupported project: {0}")]
    Project(String),
    #[error("operation cancelled")]
    Cancelled,
    #[error("nothing to do: {0}")]
    Noop(&'static str),
}

pub type EngineResult<T> = Result<T, EngineError>;

impl EngineError {
    /// Stable machine-readable code used by the WASM bridge.
    pub fn code(&self) -> &'static str {
        match self {
            EngineError::InvalidDimensions { .. } => "invalid_dimensions",
            EngineError::MemoryBudgetExceeded { .. } => "memory_budget_exceeded",
            EngineError::LayerNotFound(_) => "layer_not_found",
            EngineError::DocumentNotFound(_) => "document_not_found",
            EngineError::LayerLocked => "layer_locked",
            EngineError::UnsupportedLayerKind(_) => "unsupported_layer_kind",
            EngineError::InvalidParameter(_) => "invalid_parameter",
            EngineError::Decode(_) => "decode_error",
            EngineError::Encode(_) => "encode_error",
            EngineError::Project(_) => "project_error",
            EngineError::Cancelled => "cancelled",
            EngineError::Noop(_) => "noop",
        }
    }
}
