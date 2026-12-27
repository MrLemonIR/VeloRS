use std::sync::Arc;

use crate::ranksystem::rank::Rank;

pub struct SessionView {
    pub name: String,
    pub display_name: String,
    pub ranks: Vec<Rank>,
    pub highest: Rank,
}

pub type TagResolver = Arc<dyn Fn(&SessionView) -> String + Send + Sync>;

pub struct CustomTag {
    pub id: String,
    pub resolver: TagResolver,
}

pub fn default_tag_value(id: &str, view: &SessionView) -> Option<String> {
    match id {
        "name" => Some(view.name.clone()),
        "display_name" => Some(view.display_name.clone()),
        "nametag_ranks_prefix" => Some(
            view.ranks
                .iter()
                .map(|r| r.nametag_prefix.clone())
                .collect(),
        ),
        "nametag_highest-rank_prefix" => Some(view.highest.nametag_prefix.clone()),
        "nametag_name-color" => Some(view.highest.nametag_name_color.clone()),
        "chat_ranks_prefix" => Some(
            view.ranks
                .iter()
                .map(|r| r.chat_prefix.clone())
                .collect(),
        ),
        "chat_highest-rank_prefix" => Some(view.highest.chat_prefix.clone()),
        "chat_name-color" => Some(view.highest.chat_name_color.clone()),
        "chat_format" => Some(view.highest.chat_format.clone()),
        _ => None,
    }
}

pub fn apply_format(
    format: &str,
    view: &SessionView,
    custom_tags: &[CustomTag],
) -> String {
    let chars: Vec<char> = format.chars().collect();
    let mut out = String::with_capacity(format.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '{' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let mut close = None;
        let mut j = i + 1;
        while j < chars.len() {
            if chars[j] == '{' {
                break;
            }
            if chars[j] == '}' {
                close = Some(j);
                break;
            }
            j += 1;
        }
        match close {
            Some(end) if end > i + 1 => {
                let id: String = chars[i + 1..end].iter().collect();
                let mut replaced = false;
                for tag in custom_tags {
                    if tag.id == id {
                        out.push_str(&(tag.resolver)(view));
                        replaced = true;
                        break;
                    }
                }
                if !replaced {
                    if let Some(value) = default_tag_value(&id, view) {
                        out.push_str(&value);
                        replaced = true;
                    }
                }
                if replaced {
                    i = end + 1;
                } else {
                    out.push(chars[i]);
                    i += 1;
                }
            }
            _ => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}
