//! Monte les modules Battle.net de `src-tauri` sans les copier (aucune duplication, aucune
//! modification du cœur métier). `mod.rs` (commandes Tauri) et `wow.rs` ne sont pas montés.
#[path = "core/battlenet/auth.rs"]
pub mod auth;
#[path = "core/battlenet/detector.rs"]
pub mod detector;
#[path = "core/battlenet/launcher.rs"]
pub mod launcher;
#[path = "core/battlenet/wow.rs"]
pub mod wow;
