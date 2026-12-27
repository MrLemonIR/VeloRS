use serde_json::Value as Json;
use serde_json::json;

#[derive(Clone, Debug, PartialEq)]
pub struct RankEntry {
    pub name: String,
    pub expires: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PermEntry {
    pub node: String,
    pub expires: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserData {
    pub ranks: Vec<RankEntry>,
    pub permissions: Vec<PermEntry>,
}

impl UserData {
    pub fn from_json(data: &Json) -> Self {
        let obj = match data.as_object() {
            Some(o) => o,
            None => return Self::default(),
        };
        let ranks = obj
            .get("ranks")
            .and_then(|r| r.as_object())
            .map(|map| {
                map.iter()
                    .map(|(name, exp)| RankEntry {
                        name: name.to_lowercase(),
                        expires: exp.as_i64(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let permissions = obj
            .get("permissions")
            .and_then(|p| p.as_object())
            .map(|map| {
                map.iter()
                    .map(|(node, exp)| PermEntry {
                        node: node.clone(),
                        expires: exp.as_i64(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self { ranks, permissions }
    }

    pub fn to_json(&self) -> Json {
        let mut ranks = serde_json::Map::new();
        for entry in &self.ranks {
            ranks.insert(
                entry.name.clone(),
                entry.expires.map(|e| json!(e)).unwrap_or(Json::Null),
            );
        }
        let mut permissions = serde_json::Map::new();
        for entry in &self.permissions {
            permissions.insert(
                entry.node.clone(),
                entry.expires.map(|e| json!(e)).unwrap_or(Json::Null),
            );
        }
        json!({"ranks": ranks, "permissions": permissions})
    }

    pub fn is_empty(&self) -> bool {
        self.ranks.is_empty() && self.permissions.is_empty()
    }
}
