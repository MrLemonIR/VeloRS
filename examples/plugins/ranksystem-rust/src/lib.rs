//! RankSystem — ranks, chat prefixes and per-rank permissions
//! for velors, as ONE compiled file.
//!
//! Install: download `ranksystem.wasm` (any platform),
//! `ranksystem.so` (Linux) or `ranksystem.dll` (Windows),
//! drop that one file into `plugins/` and restart. The
//! manifest and the default config are embedded in the
//! binary; on first load the server creates
//! `plugins/ranksystem/` with `config.toml` and `data/`.
//!
//! Commands (one `/rank` head, subcommands parsed here):
//!   /rank list
//!   /rank info <player>
//!   /rank set <player> <rank>
//!   /rank create <name> [prefix...]
//!   /rank delete <name>
//!   /rank prefix <rank> <prefix...>
//!   /rank addperm <rank> <node>
//!   /rank removeperm <rank> <node>
//!   /rank inherit <rank> <parent-rank>
//!
//! Rank definitions and player assignments persist in the
//! plugin KV store (`plugins/ranksystem/data/kv.json`).
//! A rank's permission nodes are granted to its holders
//! through the server permission store, inheritance
//! included. Chat lines are formatted with the holder's
//! highest rank prefix (see `chat_format` in config.toml).
//!
//! Author: RealityRoham. Rank defaults and command
//! semantics follow the Apache-2.0 licensed
//! IvanCraft623/RankSystem PocketMine-MP plugin.
use velors_plugin_sdk::serde_json::{json, Value as Json};
use velors_plugin_sdk::*;

fn default_ranks() -> Json {
    json!({
        "Guest": {
            "prefix": "§7[Guest]§r",
            "permissions": [],
            "inheritance": []
        },
        "Admin": {
            "prefix": "§c[Admin]§r",
            "permissions": ["ranksystem.admin"],
            "inheritance": ["Guest"]
        },
        "Owner": {
            "prefix": "§4[Owner]§r",
            "permissions": ["ranksystem.admin"],
            "inheritance": ["Admin"]
        }
    })
}

fn load_ranks(ctx: &Context) -> Json {
    let v = ctx.kv_get("ranks");
    if v.is_object() && !v.as_object().unwrap().is_empty() {
        v
    } else {
        let ranks = default_ranks();
        ctx.kv_set("ranks", ranks.clone());
        ranks
    }
}

fn load_users(ctx: &Context) -> Json {
    let v = ctx.kv_get("users");
    if v.is_object() { v } else { json!({}) }
}

fn rank_of(ctx: &Context, player: &str) -> String {
    let users = load_users(ctx);
    if let Some(r) = users
        .get(player.to_lowercase())
        .and_then(|u| u.get("rank"))
        .and_then(|r| r.as_str())
    {
        return r.to_string();
    }
    ctx.config()
        .get("default_rank")
        .and_then(|v| v.as_str())
        .unwrap_or("Guest")
        .to_string()
}

/// Permission nodes of a rank, inheritance resolved
/// transitively (cycle-safe).
fn effective_permissions(ranks: &Json, rank: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut stack = vec![rank.to_string()];
    while let Some(name) = stack.pop() {
        if seen.contains(&name) {
            continue;
        }
        seen.push(name.clone());
        if let Some(def) = ranks.get(&name) {
            if let Some(perms) =
                def.get("permissions").and_then(|p| p.as_array())
            {
                for p in perms {
                    if let Some(node) = p.as_str() {
                        if !out.iter().any(|n| n == node) {
                            out.push(node.to_string());
                        }
                    }
                }
            }
            if let Some(parents) =
                def.get("inheritance").and_then(|p| p.as_array())
            {
                for p in parents {
                    if let Some(parent) = p.as_str() {
                        stack.push(parent.to_string());
                    }
                }
            }
        }
    }
    out
}

fn grant_rank_permissions(ctx: &Context, player: &str, rank: &str) {
    let ranks = load_ranks(ctx);
    for node in effective_permissions(&ranks, rank) {
        ctx.host_call(
            "permissions.grant",
            json!({"player": player, "node": node}),
        );
    }
}

fn is_admin(ctx: &Context, sender: &PlayerRef) -> bool {
    sender.op
        || sender.name == "CONSOLE"
        || ctx.has_permission(sender, "ranksystem.admin")
}

#[derive(Default)]
struct RankSystem;

impl Plugin for RankSystem {
    const EVENTS: &'static [EventSpec] = &[
        EventSpec::after("player.join"),
        EventSpec::before("player.chat"),
    ];
    const COMMANDS: &'static [CommandSpec] = &[
        CommandSpec::new(
            "rank",
            "RankSystem: list, inspect and manage ranks",
        )
        .permission("ranksystem.use")
        .params(&["args:message:optional"]),
    ];

    fn on_enable(&mut self, ctx: &mut Context) {
        let ranks = load_ranks(ctx);
        let count = ranks.as_object().map(|o| o.len()).unwrap_or(0);
        ctx.info(&format!(
            "RankSystem enabled ({count} ranks loaded)"));
    }

    fn on_join(&mut self, ctx: &mut Context, e: &mut JoinEvent) {
        let rank = rank_of(ctx, &e.player.name);
        grant_rank_permissions(ctx, &e.player.name, &rank);
    }

    fn on_chat(&mut self, ctx: &mut Context, e: &mut ChatEvent) {
        let cfg = ctx.config();
        if cfg.get("chat_enabled").and_then(|v| v.as_bool())
            == Some(false)
        {
            return;
        }
        let rank = rank_of(ctx, &e.player.name);
        let ranks = load_ranks(ctx);
        let prefix = ranks
            .get(&rank)
            .and_then(|d| d.get("prefix"))
            .and_then(|p| p.as_str())
            .unwrap_or("")
            .to_string();
        let format = cfg
            .get("chat_format")
            .and_then(|v| v.as_str())
            .unwrap_or("{prefix} {name}: {message}")
            .to_string();
        let line = format
            .replace("{prefix}", &prefix)
            .replace("{rank}", &rank)
            .replace("{name}", &e.player.name)
            .replace("{message}", &e.message);
        e.cancelled = true;
        ctx.broadcast(&line);
    }

    fn on_command(
        &mut self,
        ctx: &mut Context,
        cmd: &CommandContext,
    ) -> Result<String, String> {
        let args: Vec<&str> =
            cmd.args.iter().map(|s| s.as_str()).collect();
        let sub = args.first().copied().unwrap_or("help");
        let mut ranks = load_ranks(ctx);
        match sub {
            "help" => Ok(
                "RankSystem: /rank list | info <player> | \
                 set <player> <rank> | create <name> [prefix] | \
                 delete <name> | prefix <rank> <prefix> | \
                 addperm <rank> <node> | removeperm <rank> <node> | \
                 inherit <rank> <parent>"
                    .to_string(),
            ),
            "list" => {
                let mut names: Vec<String> = ranks
                    .as_object()
                    .map(|o| o.keys().cloned().collect())
                    .unwrap_or_default();
                names.sort();
                let lines: Vec<String> = names
                    .iter()
                    .map(|n| {
                        let prefix = ranks
                            .get(n)
                            .and_then(|d| d.get("prefix"))
                            .and_then(|p| p.as_str())
                            .unwrap_or("");
                        format!("{prefix} {n}")
                    })
                    .collect();
                Ok(format!("Ranks: {}", lines.join(", ")))
            }
            "info" => {
                let player = args.get(1).copied().unwrap_or(&cmd.sender.name);
                let rank = rank_of(ctx, player);
                let perms = effective_permissions(&ranks, &rank);
                Ok(format!(
                    "{player} has rank {rank} ({} permission nodes)",
                    perms.len()
                ))
            }
            "set" | "create" | "delete" | "prefix" | "addperm"
            | "removeperm" | "inherit" => {
                if !is_admin(ctx, &cmd.sender) {
                    return Err(
                        "You need the ranksystem.admin permission"
                            .to_string(),
                    );
                }
                match sub {
                    "set" => {
                        let (player, rank) = match (args.get(1), args.get(2)) {
                            (Some(p), Some(r)) => (*p, *r),
                            _ => return Err(
                                "Usage: /rank set <player> <rank>"
                                    .to_string()),
                        };
                        if ranks.get(rank).is_none() {
                            return Err(format!("Unknown rank {rank}"));
                        }
                        let mut users = load_users(ctx);
                        users[player.to_lowercase()] =
                            json!({"rank": rank});
                        ctx.kv_set("users", users);
                        grant_rank_permissions(ctx, player, rank);
                        Ok(format!("{player} now has rank {rank}"))
                    }
                    "create" => {
                        let name = match args.get(1) {
                            Some(n) => *n,
                            None => return Err(
                                "Usage: /rank create <name> [prefix]"
                                    .to_string()),
                        };
                        if ranks.get(name).is_some() {
                            return Err(format!("Rank {name} already exists"));
                        }
                        let prefix = if args.len() > 2 {
                            args[2..].join(" ")
                        } else {
                            format!("§7[{name}]§r")
                        };
                        ranks[name] = json!({
                            "prefix": prefix,
                            "permissions": [],
                            "inheritance": []
                        });
                        ctx.kv_set("ranks", ranks);
                        Ok(format!("Rank {name} created"))
                    }
                    "delete" => {
                        let name = match args.get(1) {
                            Some(n) => *n,
                            None => return Err(
                                "Usage: /rank delete <name>".to_string()),
                        };
                        if ranks.get(name).is_none() {
                            return Err(format!("Unknown rank {name}"));
                        }
                        if let Some(obj) = ranks.as_object_mut() {
                            obj.remove(name);
                        }
                        ctx.kv_set("ranks", ranks);
                        Ok(format!("Rank {name} deleted"))
                    }
                    "prefix" => {
                        let name = match args.get(1) {
                            Some(n) => *n,
                            None => return Err(
                                "Usage: /rank prefix <rank> <prefix>"
                                    .to_string()),
                        };
                        if ranks.get(name).is_none() {
                            return Err(format!("Unknown rank {name}"));
                        }
                        ranks[name]["prefix"] =
                            json!(args[2..].join(" "));
                        ctx.kv_set("ranks", ranks);
                        Ok(format!("Prefix of {name} updated"))
                    }
                    "addperm" | "removeperm" => {
                        let (name, node) = match (args.get(1), args.get(2)) {
                            (Some(n), Some(p)) => (*n, *p),
                            _ => return Err(format!(
                                "Usage: /rank {sub} <rank> <node>")),
                        };
                        if ranks.get(name).is_none() {
                            return Err(format!("Unknown rank {name}"));
                        }
                        let mut perms: Vec<String> = ranks[name]
                            .get("permissions")
                            .and_then(|p| p.as_array())
                            .map(|a| {
                                a.iter()
                                    .filter_map(|v| {
                                        v.as_str().map(str::to_string)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        if sub == "addperm" {
                            if !perms.iter().any(|n| n == node) {
                                perms.push(node.to_string());
                            }
                        } else {
                            perms.retain(|n| n != node);
                        }
                        ranks[name]["permissions"] = json!(perms);
                        ctx.kv_set("ranks", ranks);
                        Ok(format!("Permissions of {name} updated"))
                    }
                    _ => {
                        // inherit
                        let (name, parent) =
                            match (args.get(1), args.get(2)) {
                                (Some(n), Some(p)) => (*n, *p),
                                _ => return Err(
                                    "Usage: /rank inherit <rank> <parent>"
                                        .to_string()),
                            };
                        if ranks.get(name).is_none()
                            || ranks.get(parent).is_none()
                        {
                            return Err("Unknown rank".to_string());
                        }
                        let mut parents: Vec<String> = ranks[name]
                            .get("inheritance")
                            .and_then(|p| p.as_array())
                            .map(|a| {
                                a.iter()
                                    .filter_map(|v| {
                                        v.as_str().map(str::to_string)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        if !parents.iter().any(|n| n == parent) {
                            parents.push(parent.to_string());
                        }
                        ranks[name]["inheritance"] = json!(parents);
                        ctx.kv_set("ranks", ranks);
                        Ok(format!("{name} now inherits {parent}"))
                    }
                }
            }
            other => Err(format!(
                "Unknown subcommand {other} — try /rank help")),
        }
    }
}

export_plugin!(RankSystem, descriptor = r#"{
  "id": "ranksystem", "name": "RankSystem", "version": "1.0.0",
  "api": "0.1", "authors": ["RealityRoham"],
  "description": "Ranks with chat prefixes, inheritance and per-rank permissions",
  "capabilities": ["chat.send", "player.read", "kv", "config",
                   "permissions.admin"],
  "commands": [{"name": "rank",
                "description": "RankSystem: list, inspect and manage ranks",
                "usage": "/rank <help|list|info|set|create|delete|prefix|addperm|removeperm|inherit> [args...]",
                "permission": "ranksystem.use",
                "params": ["args:message:optional"]}],
  "permissions": {
    "ranksystem.use": {"default": "everyone"},
    "ranksystem.admin": {"default": "op",
                         "children": ["ranksystem.use"]}
  },
  "default_config": "default_rank = \"Guest\"\nchat_enabled = true\nchat_format = \"{prefix} {name}: {message}\"\n"
}"#);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inheritance_resolves_transitively() {
        let ranks = default_ranks();
        let owner = effective_permissions(&ranks, "Owner");
        assert!(owner.iter().any(|n| n == "ranksystem.admin"));
        let guest = effective_permissions(&ranks, "Guest");
        assert!(guest.is_empty());
    }

    #[test]
    fn inheritance_cycle_is_safe() {
        let ranks = json!({
            "A": {"prefix": "", "permissions": ["a.node"],
                  "inheritance": ["B"]},
            "B": {"prefix": "", "permissions": ["b.node"],
                  "inheritance": ["A"]}
        });
        let perms = effective_permissions(&ranks, "A");
        assert_eq!(perms.len(), 2);
    }

}
