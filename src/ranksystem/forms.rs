use serde_json::Value as Json;
use serde_json::json;

use crate::ranksystem::rank::Rank;
use crate::ranksystem::store::RankStore;
use crate::ranksystem::utils::{time_text, unix_now};

#[derive(Clone, Debug, PartialEq)]
pub enum FormRequest {
    Manage,
    RanksList,
    RankInfo { rank: String },
    RankEditor { rank: String },
    ConfirmDeleteRank { rank: String },
    UserInput,
    UserMenu { user: String },
    SelectRank { user: String },
    SelectRankDuration { user: String, rank: String },
    RemoveRank { user: String },
    SetPermission { user: String },
    RemovePermission { user: String },
    UserInfo { user: String },
}

fn simple(title: &str, content: &str, buttons: &[&str]) -> Json {
    json!({
        "type": "form",
        "title": title,
        "content": content,
        "buttons": buttons.iter().map(|b| json!({"text": b})).collect::<Vec<Json>>(),
    })
}

fn modal(title: &str, content: &str, button1: &str, button2: &str) -> Json {
    json!({
        "type": "modal",
        "title": title,
        "content": content,
        "button1": button1,
        "button2": button2,
    })
}

fn label(text: &str) -> Json {
    json!({"type": "label", "text": text})
}

fn input(text: &str, placeholder: &str, default: &str) -> Json {
    json!({"type": "input", "text": text, "placeholder": placeholder, "default": default})
}

fn expiry_suffix(expires: Option<i64>) -> String {
    match expires {
        Some(seconds) => format!(
            " §7(expires in {})",
            time_text((seconds - unix_now()).max(0))
        ),
        None => String::new(),
    }
}

impl FormRequest {
    pub fn body(&self, store: &RankStore) -> Json {
        match self {
            Self::Manage => simple(
                "RankSystem Manager",
                "Select a category",
                &["Ranks", "Users"],
            ),
            Self::RanksList => {
                let buttons: Vec<&str> = store
                    .ranks_in_order()
                    .iter()
                    .map(|rank| rank.name.as_str())
                    .collect();
                simple("Ranks Manager", "Select a rank", &buttons)
            }
            Self::RankInfo { rank } => {
                let info = store.get_rank(rank);
                match info {
                    Some(rank) => {
                        let content = format!(
                            "§7Prefix: §r{}\n§7Name color: §r{}\n§7Chat prefix: §r{}\n\
                             §7Chat color: §r{}\n§7Chat format: §r{}\n§7Permissions: §f{}\n\
                             §7Inheritance: §f{}",
                            rank.nametag_prefix,
                            rank.nametag_name_color,
                            rank.chat_prefix,
                            rank.chat_name_color,
                            rank.chat_format,
                            if rank.permissions.is_empty() {
                                "none".to_string()
                            } else {
                                rank.permissions.join(", ")
                            },
                            if rank.inheritance.is_empty() {
                                "none".to_string()
                            } else {
                                rank.inheritance.join(", ")
                            },
                        );
                        simple("Rank Info", &content, &["Edit", "Delete", "Back"])
                    }
                    None => simple("Rank Info", "§cRank not found", &["Back"]),
                }
            }
            Self::RankEditor { rank } => {
                let current = store.get_rank(rank).cloned().unwrap_or_else(|| Rank::new(rank));
                json!({
                    "type": "custom_form",
                    "title": "Rank Editor",
                    "elements": [
                        label("Nametag prefix"),
                        input("Prefix", "", &current.nametag_prefix),
                        label("Nametag name color"),
                        input("Name color", "", &current.nametag_name_color),
                        label("Chat prefix"),
                        input("Chat prefix", "", &current.chat_prefix),
                        label("Chat name color"),
                        input("Chat name color", "", &current.chat_name_color),
                        label("Chat format"),
                        input("Chat format", "", &current.chat_format),
                    ],
                })
            }
            Self::ConfirmDeleteRank { rank } => modal(
                "Delete Rank",
                &format!(
                    "Are you sure you want to §cdelete §rthe §b{} §rrank? \
                     This change is irreversible!",
                    rank
                ),
                "Yes",
                "No",
            ),
            Self::UserInput => json!({
                "type": "custom_form",
                "title": "User Manager",
                "elements": [label("Insert user name"), input("User", "Steve", "")],
            }),
            Self::UserMenu { user } => simple(
                "User Manager",
                &format!("Managing §e{}§r: select an action", user),
                &[
                    "Set rank",
                    "Remove rank",
                    "Set permission",
                    "Remove permission",
                    "User info",
                    "Back",
                ],
            ),
            Self::SelectRank { user } => {
                let buttons: Vec<String> = store
                    .ranks_in_order()
                    .iter()
                    .filter(|rank| {
                        Rank::key(&rank.name) != store.default_rank
                            && !store.has_rank(user, &rank.name)
                    })
                    .map(|rank| rank.name.clone())
                    .collect();
                if buttons.is_empty() {
                    simple("Set rank", "§cNo rank available to assign", &["Back"])
                } else {
                    let refs: Vec<&str> =
                        buttons.iter().map(|b| b.as_str()).collect();
                    simple("Set rank", "Select a rank", &refs)
                }
            }
            Self::SelectRankDuration { user, rank } => json!({
                "type": "custom_form",
                "title": "Set rank",
                "elements": [
                    label(&format!(
                        "Duration for §b{} §r-> §e{} (y M w d h m units, empty for permanent)",
                        rank, user
                    )),
                    input("Duration", "1d12h", ""),
                ],
            }),
            Self::RemoveRank { user } => {
                let data = store.user(user);
                let buttons: Vec<String> = data
                    .map(|u| {
                        u.ranks
                            .iter()
                            .map(|entry| {
                                format!("{}{}", entry.name, expiry_suffix(entry.expires))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if buttons.is_empty() {
                    simple("Remove rank", "§cUser has no extra ranks", &["Back"])
                } else {
                    let refs: Vec<&str> =
                        buttons.iter().map(|b| b.as_str()).collect();
                    simple("Remove rank", "Select the rank to remove", &refs)
                }
            }
            Self::SetPermission { user: _ } => json!({
                "type": "custom_form",
                "title": "Set permission",
                "elements": [
                    label("§7Write permission"),
                    input("Permission", "example.permission", ""),
                    label("§7Duration (y M w d h m units, empty for permanent)"),
                    input("Duration", "1d12h", ""),
                ],
            }),
            Self::RemovePermission { user } => {
                let nodes = store.user_permission_nodes(user);
                if nodes.is_empty() {
                    simple(
                        "Remove permission",
                        "§cUser has no personal permissions",
                        &["Back"],
                    )
                } else {
                    let refs: Vec<&str> =
                        nodes.iter().map(|b| b.as_str()).collect();
                    simple("Remove permission", "Select the permission", &refs)
                }
            }
            Self::UserInfo { user } => {
                let ranks: Vec<String> = store
                    .user(user)
                    .map(|u| {
                        u.ranks
                            .iter()
                            .map(|entry| {
                                format!("§f- §b{}{}", entry.name, expiry_suffix(entry.expires))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let perms: Vec<String> = store
                    .user(user)
                    .map(|u| {
                        u.permissions
                            .iter()
                            .map(|entry| {
                                format!(
                                    "§f- §e{}{}",
                                    entry.node,
                                    expiry_suffix(entry.expires)
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let content = format!(
                    "§7User: §e{}\n§7Ranks:\n{}\n§7Permissions:\n{}\n§7Highest rank: §b{}",
                    user,
                    if ranks.is_empty() {
                        "§f- §7(default only)".to_string()
                    } else {
                        ranks.join("\n")
                    },
                    if perms.is_empty() {
                        "§f- §7none".to_string()
                    } else {
                        perms.join("\n")
                    },
                    store.highest_rank(user).name,
                );
                simple("User Information", &content, &["Back"])
            }
        }
    }
}
