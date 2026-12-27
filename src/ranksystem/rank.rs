use serde_json::Value as Json;
use serde_json::json;

#[derive(Clone, Debug, PartialEq)]
pub struct Rank {
    pub name: String,
    pub nametag_prefix: String,
    pub nametag_name_color: String,
    pub chat_prefix: String,
    pub chat_name_color: String,
    pub chat_format: String,
    pub permissions: Vec<String>,
    pub inheritance: Vec<String>,
}

impl Rank {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            nametag_prefix: String::new(),
            nametag_name_color: String::new(),
            chat_prefix: String::new(),
            chat_name_color: String::new(),
            chat_format: String::new(),
            permissions: Vec::new(),
            inheritance: Vec::new(),
        }
    }

    pub fn key(name: &str) -> String {
        name.trim().to_lowercase()
    }

    pub fn from_json(name: &str, data: &Json) -> Option<Self> {
        let obj = data.as_object()?;
        let nametag = obj.get("nametag")?.as_object()?;
        let chat = obj.get("chat")?.as_object()?;
        let text = |o: &serde_json::Map<String, Json>, k: &str| {
            o.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string()
        };
        let perms = |v: Option<&Json>| -> Vec<String> {
            v.and_then(|p| p.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|p| p.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default()
        };
        Some(Self {
            name: name.to_string(),
            nametag_prefix: text(nametag, "prefix"),
            nametag_name_color: text(nametag, "nameColor"),
            chat_prefix: text(chat, "prefix"),
            chat_name_color: text(chat, "nameColor"),
            chat_format: text(chat, "chatFormat"),
            permissions: perms(obj.get("permissions")),
            inheritance: perms(obj.get("inheritance")),
        })
    }

    pub fn to_json(&self) -> Json {
        json!({
            "nametag": {
                "prefix": self.nametag_prefix,
                "nameColor": self.nametag_name_color,
            },
            "chat": {
                "prefix": self.chat_prefix,
                "nameColor": self.chat_name_color,
                "chatFormat": self.chat_format,
            },
            "permissions": self.permissions,
            "inheritance": self.inheritance,
        })
    }
}
