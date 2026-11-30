//! `SQLite` runtime persistence and disposable turn storage.
mod channel_identity;
mod conversation_owners;
mod notification_outbox;
mod state;
pub use notification_outbox::TaskNotification;
pub use sqlx::Error as StorageError;
pub use state::{SqliteState, StoredTurnView};
mod turn_cache;
pub use turn_cache::TurnCache;

mod session_switch;
pub use session_switch::{SessionSwitch, SwitchPrompt};

mod session_topics;
pub use session_topics::StoredSessionTopic;
