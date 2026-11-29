//! MyAbandonware: search and browse its catalog, optional sign-in, and
//! download game files the way the site expects (game page first, then the
//! file link with the same cookies).

mod client;
pub mod collection;
mod cookies;
pub mod parse;
mod session;
mod throttle;

pub use client::{browse_year, download, game, login_code, login_email, login_password, search, DownloadProgress};
pub use parse::{File, Game, Hit};
pub use session::{default_session_file, FileStore, LoginStep, Session, SessionStore};
pub use throttle::{max_bytes_per_sec, pace};

pub const BASE: &str = "https://www.myabandonware.com";
pub const USER_AGENT: &str = "Heronited/1.9";
pub const STORE_NAME: &str = "MyAbandonware";
pub const STORE_KEY: &str = "abandonware";
