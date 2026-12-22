//! Speaking to mail servers: the sockets, the sign-in, and one client per protocol.

pub mod autoconfig;
pub mod connection_check;
pub mod imap_client;
pub mod imap_session;
pub mod jmap_client;
pub mod net;
pub mod oauth;
pub mod pop3_client;
pub mod progress;
pub mod smtp_client;
