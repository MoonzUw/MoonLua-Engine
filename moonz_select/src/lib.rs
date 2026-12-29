//! MoonzLua Engine — Character Select + Freeplay (fluxo do V-Slice).
//!
//! * `state`  — Parte 1: dados, máquinas de estado, input, preview debounced.
//! * `view`   — Parte 2: layout, animações, desenho em `DrawList` reutilizável.
//! * `tuning` — constantes de layout/timing (ajuste fino).
//! * `engine` — traits mínimos que a engine implementa (VFS, áudio, relógio).
//! * `assets` — banco de assets com fallback-first e descarregamento.
//!
//! Sem dependências externas; o backend gráfico entra via `view::Painter`.

pub mod assets;
pub mod engine;
pub mod ids;
pub mod lang;
pub mod module;
pub mod state;
pub mod tuning;
pub mod view;
