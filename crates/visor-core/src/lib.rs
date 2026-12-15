pub mod color;
pub mod config;
pub mod discovery;
pub mod picker;
pub mod reconnect;
pub mod sessions;
pub mod ssh;
pub mod titles;

pub use color::{HOST_PALETTE, Rgb, pick_host_color};
pub use config::{HostOverride, RemoteSessionMode, VisorConfig};
pub use discovery::{HostEntry, HostSource, build_host_list, discover_hosts};
pub use picker::{PickerCandidate, PickerTarget, ScoredCandidate, filter_candidates};
pub use reconnect::{ConnectionState, ExitDisposition, ReconnectTracker};
pub use sessions::{Session, list_sessions};
pub use ssh::{argv_to_command_string, build_host_argv, build_host_argv_with_session};
