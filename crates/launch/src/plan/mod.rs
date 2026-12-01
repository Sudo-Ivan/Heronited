//! Launch plans: pure data describing *how* a game would be started.
//!
//! Building a plan never spawns anything. The [`crate::runtime::Launcher`]
//! executes plans through a [`crate::runtime::Spawner`].

mod build;
mod context;
mod emulator;
mod types;

#[cfg(test)]
mod tests;

pub use build::{build_plan, build_plan_with_settings};
pub(crate) use build::{native_plan, stored_env, windows_plan};
pub use context::{LaunchOptions, PlanContext};
pub use emulator::{emulator_executable, open_emulator_command, pick_rom_path};
pub use types::{
    ClientHandoff, CloudSaves, Command, CompanionPlan, FirstLaunch, Handoff, LaunchPlan, MinecraftPrep, PrepSpec, ProcessPlan, SetupOutput,
    SetupOutputRoot, SetupStep, SteamExtras, StopSpec, WineRuntime,
};
