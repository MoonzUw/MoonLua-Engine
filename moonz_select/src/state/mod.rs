//! Parte 1 — estado e lógica. Não conhece pixels nem GPU.

pub mod catalog;
pub mod char_select;
pub mod data;
pub mod event;
pub mod freeplay;
pub mod input;
pub mod machine;
pub mod preview;

pub use char_select::{CharSelectState, CsConfig, CsOutcome, CsPhase, SlotStatus};
pub use data::*;
pub use event::{Event, EventQueue, Sfx};
pub use freeplay::{BeatInfo, CapsuleSlot, FpCtx, FpOutcome, FpPhase, FpTouch, FreeplayState};
pub use input::{Action, ActionSet, InputFrame, InputTracker, TouchFrame};
pub use machine::{CsTouch, FlowOutcome, Screen, SelectFlow};
pub use preview::{PreviewBackend, PreviewConfig, PreviewScheduler, PreviewWorker};
