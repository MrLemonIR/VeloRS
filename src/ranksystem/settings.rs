use crate::config::Config;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub chat_enabled: bool,
    pub chat_format: String,
    pub nametag_enabled: bool,
    pub nametag_format: String,
    pub expire_notification: bool,
}

pub const DEFAULT_CHAT_FORMAT: &str =
    "{chat_ranks_prefix}{chat_name-color}{name}{chat_format}{message}";
pub const DEFAULT_NAMETAG_FORMAT: &str =
    "{nametag_ranks_prefix}{nametag_name-color}{name}";

impl Settings {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            enabled: cfg.rank_system_enabled,
            chat_enabled: cfg.rank_chat_enabled,
            chat_format: cfg.rank_chat_format.clone(),
            nametag_enabled: cfg.rank_nametag_enabled,
            nametag_format: cfg.rank_nametag_format.clone(),
            expire_notification: cfg.rank_expire_notification,
        }
    }
}
