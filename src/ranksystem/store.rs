use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde_json::Value as Json;
use serde_json::json;

use velors_core::no_follow;

use crate::ranksystem::rank::Rank;
use crate::ranksystem::tags::{CustomTag, SessionView, TagResolver, apply_format};
use crate::ranksystem::users::{PermEntry, RankEntry, UserData};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RankError {
    InvalidInput,
    NotFound,
    AlreadyExists,
    IsDefault,
    UnknownField,
    MissingRank,
    AlreadyHasRank,
    MissingPermission,
    AlreadyHasPermission,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpiryKind {
    Rank,
    Permission,
}

pub struct ExpiryEvent {
    pub user: String,
    pub kind: ExpiryKind,
    pub name: String,
}

pub struct RankStore {
    pub ranks: BTreeMap<String, Rank>,
    pub users: BTreeMap<String, UserData>,
    pub hierarchy: Vec<String>,
    pub order: Vec<String>,
    pub default_rank: String,
    pub global_permissions: Vec<String>,
    pub custom_tags: Vec<CustomTag>,
}

const RANKS_DIR: &str = "ranksystem";
const RANKS_FILE: &str = "ranks.json";
const USERS_FILE: &str = "users.json";

impl RankStore {
    pub fn empty() -> Self {
        Self {
            ranks: BTreeMap::new(),
            users: BTreeMap::new(),
            hierarchy: Vec::new(),
            order: Vec::new(),
            default_rank: String::new(),
            global_permissions: Vec::new(),
            custom_tags: Vec::new(),
        }
    }

    pub fn load(data_dir: &Path) -> Self {
        let dir = data_dir.join(RANKS_DIR);
        let mut store = Self::empty();
        if let Ok(text) = std::fs::read_to_string(dir.join(RANKS_FILE)) {
            if let Ok(doc) = serde_json::from_str::<Json>(&text) {
                store.apply_ranks_doc(&doc);
            }
        }
        if let Ok(text) = std::fs::read_to_string(dir.join(USERS_FILE)) {
            if let Ok(Json::Object(map)) = serde_json::from_str::<Json>(&text) {
                for (name, data) in map {
                    store
                        .users
                        .insert(name.to_lowercase(), UserData::from_json(&data));
                }
            }
        }
        store.normalize();
        store
    }

    fn apply_ranks_doc(&mut self, doc: &Json) {
        let obj = match doc.as_object() {
            Some(o) => o,
            None => return,
        };
        self.default_rank = obj
            .get("default")
            .and_then(|d| d.as_str())
            .unwrap_or("")
            .trim()
            .to_lowercase();
        self.hierarchy = obj
            .get("hierarchy")
            .and_then(|h| h.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|n| n.as_str().map(|s| s.trim().to_lowercase()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        self.global_permissions = obj
            .get("global_permissions")
            .and_then(|g| g.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|n| n.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(Json::Object(ranks)) = obj.get("ranks") {
            for (name, data) in ranks {
                if let Some(rank) = Rank::from_json(name, data) {
                    self.ranks.insert(Rank::key(name), rank);
                }
            }
        }
    }

    pub fn save_ranks(&self, data_dir: &Path) {
        let dir = data_dir.join(RANKS_DIR);
        let _ = std::fs::create_dir_all(&dir);
        let mut ranks = serde_json::Map::new();
        for rank in self.ranks.values() {
            ranks.insert(rank.name.clone(), rank.to_json());
        }
        let doc = json!({
            "default": self.default_rank,
            "hierarchy": self.hierarchy,
            "global_permissions": self.global_permissions,
            "ranks": ranks,
        });
        let _ = no_follow::write_in(
            &dir.join(RANKS_FILE),
            doc.to_string().as_bytes(),
            false,
            &dir,
        );
    }

    pub fn save_users(&self, data_dir: &Path) {
        let dir = data_dir.join(RANKS_DIR);
        let _ = std::fs::create_dir_all(&dir);
        let mut users = serde_json::Map::new();
        for (name, data) in &self.users {
            users.insert(name.clone(), data.to_json());
        }
        let _ = no_follow::write_in(
            &dir.join(USERS_FILE),
            Json::Object(users).to_string().as_bytes(),
            false,
            &dir,
        );
    }

    pub fn normalize(&mut self) {
        if self.ranks.is_empty() {
            self.insert_default_ranks();
        }
        self.hierarchy.retain(|h| self.ranks.contains_key(h));
        if self.default_rank.is_empty() || !self.ranks.contains_key(&self.default_rank)
        {
            self.default_rank = "guest".to_string();
            if !self.ranks.contains_key(&self.default_rank) {
                self.default_rank =
                    self.ranks.keys().next().cloned().unwrap_or_default();
            }
        }
        let mut order: Vec<String> = Vec::with_capacity(self.ranks.len());
        for key in &self.hierarchy {
            if self.ranks.contains_key(key) && !order.contains(key) {
                order.push(key.clone());
            }
        }
        for key in self.ranks.keys() {
            if !order.contains(key) {
                order.push(key.clone());
            }
        }
        self.order = order;
        for data in self.users.values_mut() {
            data.ranks.retain(|r| self.ranks.contains_key(&r.name));
        }
    }

    fn insert_default_ranks(&mut self) {
        let mut guest = Rank::new("Guest");
        guest.nametag_prefix = "§2[§a+§2] ".to_string();
        guest.nametag_name_color = "§f".to_string();
        guest.chat_prefix = "§2[§a+§2] ".to_string();
        guest.chat_name_color = "§f".to_string();
        guest.chat_format = "§5: §7".to_string();
        self.ranks.insert("guest".to_string(), guest);

        let mut admin = Rank::new("Admin");
        admin.nametag_prefix = "§9[§bAdmin§9]§r ".to_string();
        admin.nametag_name_color = "§a".to_string();
        admin.chat_prefix = "§9[§bAdmin§9]§r ".to_string();
        admin.chat_name_color = "§a".to_string();
        admin.chat_format = "§5: §6".to_string();
        admin.permissions = vec![
            "ranksystem.command.list".to_string(),
            "ranksystem.command.rankinfo".to_string(),
            "ranksystem.command.userinfo".to_string(),
            "ranksystem.command.help".to_string(),
        ];
        admin.inheritance = vec!["guest".to_string()];
        self.ranks.insert("admin".to_string(), admin);

        let mut owner = Rank::new("Owner");
        owner.nametag_prefix = "§l§7|§aOwner§7|§r ".to_string();
        owner.nametag_name_color = "§9".to_string();
        owner.chat_prefix = "§l§7|§aOwner§7|§r ".to_string();
        owner.chat_name_color = "§9".to_string();
        owner.chat_format = " §4> §b".to_string();
        owner.permissions = vec!["ranksystem.command.*".to_string()];
        owner.inheritance = vec!["admin".to_string()];
        self.ranks.insert("owner".to_string(), owner);

        self.default_rank = "guest".to_string();
        self.hierarchy = vec![
            "owner".to_string(),
            "admin".to_string(),
            "guest".to_string(),
        ];
    }

    pub fn get_rank(&self, name: &str) -> Option<&Rank> {
        self.ranks.get(&Rank::key(name))
    }

    pub fn rank_exists(&self, name: &str) -> bool {
        self.ranks.contains_key(&Rank::key(name))
    }

    pub fn default(&self) -> &Rank {
        self.ranks
            .get(&self.default_rank)
            .or_else(|| self.ranks.values().next())
            .expect("normalize guarantees at least one rank")
    }

    pub fn ranks_in_order(&self) -> Vec<&Rank> {
        self.order
            .iter()
            .filter_map(|key| self.ranks.get(key))
            .collect()
    }

    fn position_of(&self, key: &str) -> usize {
        self.order
            .iter()
            .position(|k| k == key)
            .unwrap_or(usize::MAX)
    }

    pub fn user(&self, name: &str) -> Option<&UserData> {
        self.users.get(&name.to_lowercase())
    }

    fn ensure_user(&mut self, name: &str) -> &mut UserData {
        self.users
            .entry(name.trim().to_lowercase())
            .or_default()
    }

    pub fn has_rank(&self, user: &str, rank: &str) -> bool {
        let key = Rank::key(rank);
        self.user(user)
            .map(|u| u.ranks.iter().any(|r| r.name == key))
            .unwrap_or(false)
    }

    pub fn rank_expiry(&self, user: &str, rank: &str) -> Option<i64> {
        let key = Rank::key(rank);
        self.user(user)
            .and_then(|u| u.ranks.iter().find(|r| r.name == key))
            .and_then(|r| r.expires)
    }

    pub fn set_rank(
        &mut self,
        user: &str,
        rank: &str,
        expires: Option<i64>,
    ) -> Result<(), RankError> {
        let key = Rank::key(rank);
        if key.is_empty() {
            return Err(RankError::InvalidInput);
        }
        if !self.ranks.contains_key(&key) {
            return Err(RankError::NotFound);
        }
        if key == self.default_rank {
            return Err(RankError::IsDefault);
        }
        let user = user.trim();
        if user.is_empty() {
            return Err(RankError::InvalidInput);
        }
        let entry = self.ensure_user(user);
        if entry.ranks.iter().any(|r| r.name == key) {
            return Err(RankError::AlreadyHasRank);
        }
        entry.ranks.push(RankEntry { name: key, expires });
        Ok(())
    }

    pub fn remove_rank(&mut self, user: &str, rank: &str) -> Result<(), RankError> {
        let key = Rank::key(rank);
        if key == self.default_rank {
            return Err(RankError::IsDefault);
        }
        let user = user.trim().to_lowercase();
        let entry = match self.users.get_mut(&user) {
            Some(e) => e,
            None => return Err(RankError::MissingRank),
        };
        let index = match entry.ranks.iter().position(|r| r.name == key) {
            Some(i) => i,
            None => return Err(RankError::MissingRank),
        };
        entry.ranks.remove(index);
        Ok(())
    }

    pub fn user_permission_nodes(&self, user: &str) -> Vec<String> {
        self.user(user)
            .map(|u| u.permissions.iter().map(|p| p.node.clone()).collect())
            .unwrap_or_default()
    }

    pub fn permission_expiry(&self, user: &str, node: &str) -> Option<i64> {
        self.user(user)
            .and_then(|u| u.permissions.iter().find(|p| p.node == node))
            .and_then(|p| p.expires)
    }

    pub fn set_permission(
        &mut self,
        user: &str,
        node: &str,
        expires: Option<i64>,
    ) -> Result<(), RankError> {
        let node = node.trim();
        if node.is_empty() {
            return Err(RankError::InvalidInput);
        }
        let user = user.trim();
        if user.is_empty() {
            return Err(RankError::InvalidInput);
        }
        let entry = self.ensure_user(user);
        if entry.permissions.iter().any(|p| p.node == node) {
            return Err(RankError::AlreadyHasPermission);
        }
        entry
            .permissions
            .push(PermEntry { node: node.to_string(), expires });
        Ok(())
    }

    pub fn remove_permission(
        &mut self,
        user: &str,
        node: &str,
    ) -> Result<(), RankError> {
        let node = node.trim();
        let user = user.trim().to_lowercase();
        let entry = match self.users.get_mut(&user) {
            Some(e) => e,
            None => return Err(RankError::MissingPermission),
        };
        let index = match entry.permissions.iter().position(|p| p.node == node) {
            Some(i) => i,
            None => return Err(RankError::MissingPermission),
        };
        entry.permissions.remove(index);
        Ok(())
    }

    fn inherited_rank_keys(&self, user: &str) -> Vec<String> {
        let mut queue: Vec<String> = self
            .user(user)
            .map(|u| {
                u.ranks
                    .iter()
                    .filter(|r| self.ranks.contains_key(&r.name))
                    .map(|r| r.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        if queue.is_empty() {
            queue.push(self.default_rank.clone());
        }
        let mut seen: Vec<String> = Vec::new();
        let mut index = 0;
        while index < queue.len() {
            let key = queue[index].clone();
            if !seen.contains(&key) {
                seen.push(key.clone());
                if let Some(rank) = self.ranks.get(&key) {
                    for parent in &rank.inheritance {
                        let parent = Rank::key(parent);
                        if self.ranks.contains_key(&parent)
                            && !seen.contains(&parent)
                            && !queue.contains(&parent)
                        {
                            queue.push(parent);
                        }
                    }
                }
            }
            index += 1;
        }
        seen
    }

    pub fn effective_permissions(&self, user: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push = |list: &Vec<String>| {
            for perm in list {
                if !out.contains(perm) {
                    out.push(perm.clone());
                }
            }
        };
        for key in self.inherited_rank_keys(user) {
            if let Some(rank) = self.ranks.get(&key) {
                push(&rank.permissions);
            }
        }
        if let Some(data) = self.user(user) {
            push(
                &data
                    .permissions
                    .iter()
                    .map(|p| p.node.clone())
                    .collect::<Vec<String>>(),
            );
        }
        push(&self.global_permissions);
        out
    }

    pub fn node_matches(grant: &str, node: &str) -> bool {
        grant == "*"
            || grant == node
            || grant
                .strip_suffix('*')
                .map(|prefix| {
                    prefix.len() > 1
                        && prefix.ends_with('.')
                        && node.len() > prefix.len()
                        && node.starts_with(prefix)
                })
                .unwrap_or(false)
    }

    pub fn has_permission(&self, player: &str, node: &str, is_op: bool) -> bool {
        if is_op {
            return true;
        }
        self.effective_permissions(player)
            .iter()
            .any(|grant| Self::node_matches(grant, node))
    }

    pub fn user_ranks(&self, user: &str) -> Vec<Rank> {
        let keys: Vec<String> = self
            .user(user)
            .map(|u| u.ranks.iter().map(|r| r.name.clone()).collect())
            .unwrap_or_default();
        let mut ordered: Vec<String> = keys;
        ordered.sort_by_key(|key| self.position_of(key));
        let ranks: Vec<Rank> = ordered
            .iter()
            .filter_map(|key| self.ranks.get(key).cloned())
            .collect();
        if ranks.is_empty() {
            return vec![self.default().clone()];
        }
        ranks
    }

    pub fn highest_rank(&self, user: &str) -> Rank {
        let ranks = self.user_ranks(user);
        ranks
            .into_iter()
            .next()
            .unwrap_or_else(|| self.default().clone())
    }

    pub fn session_view(&self, name: &str, display_name: &str) -> SessionView {
        let ranks = self.user_ranks(name);
        let highest = ranks.first().cloned().unwrap_or_else(|| self.default().clone());
        SessionView {
            name: name.to_string(),
            display_name: display_name.to_string(),
            ranks,
            highest,
        }
    }

    pub fn format_with_tags(&self, format: &str, view: &SessionView) -> String {
        apply_format(format, view, &self.custom_tags)
    }

    pub fn register_custom_tag(&mut self, id: &str, resolver: TagResolver) {
        let id = id.trim().to_string();
        if id.is_empty() {
            return;
        }
        if let Some(existing) = self
            .custom_tags
            .iter_mut()
            .find(|tag| tag.id == id)
        {
            existing.resolver = resolver;
            return;
        }
        self.custom_tags.push(CustomTag { id, resolver });
    }

    pub fn create_rank(
        &mut self,
        name: &str,
        nametag_prefix: &str,
        nametag_name_color: &str,
        chat_prefix: &str,
        chat_name_color: &str,
        chat_format: &str,
        permissions: &[String],
        inheritance: &[String],
    ) -> Result<(), RankError> {
        let key = Rank::key(name);
        if key.is_empty() {
            return Err(RankError::InvalidInput);
        }
        if self.ranks.contains_key(&key) {
            return Err(RankError::AlreadyExists);
        }
        let mut rank = Rank::new(name.trim());
        rank.nametag_prefix = nametag_prefix.to_string();
        rank.nametag_name_color = nametag_name_color.to_string();
        rank.chat_prefix = chat_prefix.to_string();
        rank.chat_name_color = chat_name_color.to_string();
        rank.chat_format = chat_format.to_string();
        rank.permissions = permissions.to_vec();
        rank.inheritance = inheritance
            .iter()
            .map(|i| Rank::key(i))
            .filter(|i| !i.is_empty() && *i != key)
            .collect();
        self.ranks.insert(key, rank);
        self.normalize();
        Ok(())
    }

    pub fn delete_rank(&mut self, name: &str) -> Result<(), RankError> {
        let key = Rank::key(name);
        if key.is_empty() {
            return Err(RankError::InvalidInput);
        }
        if key == self.default_rank {
            return Err(RankError::IsDefault);
        }
        if self.ranks.remove(&key).is_none() {
            return Err(RankError::NotFound);
        }
        for data in self.users.values_mut() {
            data.ranks.retain(|r| r.name != key);
        }
        self.normalize();
        Ok(())
    }

    pub fn edit_rank(
        &mut self,
        name: &str,
        field: &str,
        value: &str,
    ) -> Result<(), RankError> {
        let key = Rank::key(name);
        let rank = match self.ranks.get_mut(&key) {
            Some(r) => r,
            None => return Err(RankError::NotFound),
        };
        match field {
            "nametag-prefix" => rank.nametag_prefix = value.to_string(),
            "nametag-color" => rank.nametag_name_color = value.to_string(),
            "chat-prefix" => rank.chat_prefix = value.to_string(),
            "chat-color" => rank.chat_name_color = value.to_string(),
            "chat-format" => rank.chat_format = value.to_string(),
            "add-permission" => {
                let node = value.trim();
                if node.is_empty() {
                    return Err(RankError::InvalidInput);
                }
                if !rank.permissions.iter().any(|p| p == node) {
                    rank.permissions.push(node.to_string());
                }
            }
            "remove-permission" => {
                rank.permissions.retain(|p| p != value.trim());
            }
            "add-inheritance" => {
                let parent = Rank::key(value);
                if parent.is_empty() {
                    return Err(RankError::InvalidInput);
                }
                if parent == key {
                    return Err(RankError::InvalidInput);
                }
                if !rank.inheritance.contains(&parent) {
                    rank.inheritance.push(parent);
                }
            }
            "remove-inheritance" => {
                let parent = Rank::key(value);
                rank.inheritance.retain(|p| *p != parent);
            }
            _ => return Err(RankError::UnknownField),
        }
        self.normalize();
        Ok(())
    }

    pub fn set_default_rank(&mut self, name: &str) -> Result<(), RankError> {
        let key = Rank::key(name);
        if !self.ranks.contains_key(&key) {
            return Err(RankError::NotFound);
        }
        self.default_rank = key;
        Ok(())
    }

    pub fn tick_expiry(&mut self, now: i64) -> Vec<ExpiryEvent> {
        let mut events: Vec<ExpiryEvent> = Vec::new();
        for (user, data) in self.users.iter_mut() {
            let expired_ranks: Vec<String> = data
                .ranks
                .iter()
                .filter(|r| r.expires.map(|e| e <= now).unwrap_or(false))
                .map(|r| r.name.clone())
                .collect();
            for name in &expired_ranks {
                events.push(ExpiryEvent {
                    user: user.clone(),
                    kind: ExpiryKind::Rank,
                    name: name.clone(),
                });
            }
            data.ranks
                .retain(|r| !expired_ranks.contains(&r.name));
            let expired_perms: Vec<String> = data
                .permissions
                .iter()
                .filter(|p| p.expires.map(|e| e <= now).unwrap_or(false))
                .map(|p| p.node.clone())
                .collect();
            for node in &expired_perms {
                events.push(ExpiryEvent {
                    user: user.clone(),
                    kind: ExpiryKind::Permission,
                    name: node.clone(),
                });
            }
            data.permissions
                .retain(|p| !expired_perms.contains(&p.node));
        }
        events
    }

    pub fn arc_resolver(
        f: impl Fn(&SessionView) -> String + Send + Sync + 'static,
    ) -> TagResolver {
        Arc::new(f)
    }
}
