use std::path::PathBuf;

use crate::ranksystem::forms::FormRequest;
use crate::ranksystem::rank::Rank;
use crate::ranksystem::store::{ExpiryKind, RankError, RankStore};
use crate::ranksystem::tags::{SessionView, apply_format};
use crate::ranksystem::utils::{get_time, parse_duration, time_text};

fn fresh_store() -> RankStore {
    let mut store = RankStore::empty();
    store.normalize();
    store
}

fn view<'a>(store: &'a RankStore, name: &str) -> SessionView {
    store.session_view(name, name)
}

#[test]
fn normalize_creates_default_ranks() {
    let store = fresh_store();
    assert_eq!(store.ranks.len(), 3);
    assert_eq!(store.default_rank, "guest");
    assert_eq!(store.order, vec!["owner", "admin", "guest"]);
    assert!(store.rank_exists("Guest"));
    assert_eq!(store.default().name, "Guest");
}

#[test]
fn user_ranks_follow_hierarchy_order() {
    let mut store = fresh_store();
    store.set_rank("Steve", "Admin", None).unwrap();
    store.set_rank("Steve", "Owner", None).unwrap();
    let ranks = store.user_ranks("Steve");
    assert_eq!(ranks.len(), 2);
    assert_eq!(ranks[0].name, "Owner");
    assert_eq!(ranks[1].name, "Admin");
    assert_eq!(store.highest_rank("Steve").name, "Owner");
}

#[test]
fn user_without_ranks_gets_default() {
    let store = fresh_store();
    let ranks = store.user_ranks("Alex");
    assert_eq!(ranks.len(), 1);
    assert_eq!(ranks[0].name, "Guest");
}

#[test]
fn effective_permissions_include_inheritance() {
    let mut store = fresh_store();
    store.set_rank("Steve", "Owner", None).unwrap();
    let perms = store.effective_permissions("Steve");
    assert!(perms.contains(&"ranksystem.command.*".to_string()));
    assert!(perms.contains(&"ranksystem.command.list".to_string()));
    assert!(store.has_permission("Steve", "ranksystem.command.setrank", false));
}

#[test]
fn global_permissions_apply_to_everyone() {
    let mut store = fresh_store();
    store.global_permissions.push("example.perm".to_string());
    assert!(store.has_permission("Nobody", "example.perm", false));
    assert!(!store.has_permission("Nobody", "example.other", false));
}

#[test]
fn wildcard_permission_matching_fails_closed() {
    let mut store = fresh_store();
    store
        .set_permission("Steve", "ranksystem.command.*", None)
        .unwrap();
    assert!(store.has_permission("Steve", "ranksystem.command.setrank", false));
    assert!(!store.has_permission("Steve", "ranksystem.other", false));
    store.set_permission("Bob", "*", None).unwrap();
    assert!(store.has_permission("Bob", "anything.at.all", false));
}

#[test]
fn set_rank_rules() {
    let mut store = fresh_store();
    assert_eq!(store.set_rank("Steve", "Missing", None), Err(RankError::NotFound));
    assert_eq!(store.set_rank("Steve", "Guest", None), Err(RankError::IsDefault));
    store.set_rank("Steve", "Admin", None).unwrap();
    assert_eq!(
        store.set_rank("Steve", "Admin", None),
        Err(RankError::AlreadyHasRank)
    );
    assert!(store.has_rank("Steve", "admin"));
    assert_eq!(store.rank_expiry("Steve", "Admin"), None);
}

#[test]
fn remove_rank_rules() {
    let mut store = fresh_store();
    assert_eq!(
        store.remove_rank("Steve", "Guest"),
        Err(RankError::IsDefault)
    );
    assert_eq!(
        store.remove_rank("Steve", "Admin"),
        Err(RankError::MissingRank)
    );
    store.set_rank("Steve", "Admin", None).unwrap();
    store.remove_rank("Steve", "Admin").unwrap();
    assert!(!store.has_rank("Steve", "Admin"));
}

#[test]
fn set_rank_with_expiry() {
    let mut store = fresh_store();
    store.set_rank("Steve", "Admin", Some(5_000_000)).unwrap();
    assert_eq!(store.rank_expiry("Steve", "Admin"), Some(5_000_000));
}

#[test]
fn permission_set_remove_rules() {
    let mut store = fresh_store();
    assert_eq!(
        store.set_permission("Steve", "  ", None),
        Err(RankError::InvalidInput)
    );
    store.set_permission("Steve", "example.perm", None).unwrap();
    assert_eq!(
        store.set_permission("Steve", "example.perm", None),
        Err(RankError::AlreadyHasPermission)
    );
    assert_eq!(
        store.remove_permission("Bob", "example.perm"),
        Err(RankError::MissingPermission)
    );
    store.remove_permission("Steve", "example.perm").unwrap();
    assert!(!store.has_permission("Steve", "example.perm", false));
}

#[test]
fn operator_bypasses_permission_checks() {
    let store = fresh_store();
    assert!(store.has_permission("Steve", "anything.else", true));
}

#[test]
fn tick_expiry_removes_expired_entries() {
    let mut store = fresh_store();
    store.set_rank("Steve", "Admin", Some(100)).unwrap();
    store.set_permission("Steve", "example.perm", Some(200)).unwrap();
    let events = store.tick_expiry(150);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, ExpiryKind::Rank);
    assert_eq!(events[0].name, "admin");
    assert!(!store.has_rank("Steve", "Admin"));
    assert!(store.has_permission("Steve", "example.perm", false));
    let events = store.tick_expiry(300);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, ExpiryKind::Permission);
    assert!(!store.has_permission("Steve", "example.perm", false));
}

#[test]
fn create_edit_delete_rank_rules() {
    let mut store = fresh_store();
    assert_eq!(
        store.create_rank("Admin", "", "", "", "", "", &[], &[]),
        Err(RankError::AlreadyExists)
    );
    store
        .create_rank(
            "VIP",
            "§6[VIP] ",
            "§e",
            "§6[VIP] ",
            "§e",
            " §7> §f",
            &["vip.node".to_string()],
            &["guest".to_string()],
        )
        .unwrap();
    assert!(store.rank_exists("vip"));
    assert!(!store.has_permission("Newbie", "vip.node", false));
    store.set_rank("Newbie", "VIP", None).unwrap();
    assert!(store.has_permission("Newbie", "vip.node", false));
    store.edit_rank("vip", "nametag-prefix", "§6[VIP]§r ").unwrap();
    assert_eq!(
        store.get_rank("VIP").unwrap().nametag_prefix,
        "§6[VIP]§r "
    );
    store.edit_rank("vip", "add-permission", "extra.node").unwrap();
    assert!(store.has_permission("Newbie", "extra.node", false));
    store.edit_rank("vip", "remove-permission", "extra.node").unwrap();
    assert!(!store.has_permission("Newbie", "extra.node", false));
    assert_eq!(
        store.edit_rank("vip", "unknown-field", "x"),
        Err(RankError::UnknownField)
    );
    assert_eq!(store.delete_rank("Guest"), Err(RankError::IsDefault));
    store.delete_rank("VIP").unwrap();
    assert!(!store.rank_exists("VIP"));
    assert!(!store.has_rank("Newbie", "VIP"));
}

#[test]
fn self_inheritance_is_refused() {
    let mut store = fresh_store();
    store
        .create_rank("Loop", "", "", "", "", "", &[], &["loop".to_string()])
        .unwrap();
    assert!(store.get_rank("Loop").unwrap().inheritance.is_empty());
    assert_eq!(
        store.edit_rank("Loop", "add-inheritance", "Loop"),
        Err(RankError::InvalidInput)
    );
}

#[test]
fn set_default_rank_rules() {
    let mut store = fresh_store();
    assert_eq!(
        store.set_default_rank("Missing"),
        Err(RankError::NotFound)
    );
    store.set_default_rank("Admin").unwrap();
    assert_eq!(store.default_rank, "admin");
    assert_eq!(store.set_rank("Steve", "Admin", None), Err(RankError::IsDefault));
}

fn duration_offset(text: &str, expected: i64) -> i64 {
    let before = crate::ranksystem::utils::unix_now();
    let parsed = parse_duration(text).expect("duration should parse");
    let offset = parsed - before;
    assert!(
        offset >= expected && offset <= expected + 2,
        "offset {offset} not within {expected}..{} for {text}",
        expected + 2
    );
    offset
}

#[test]
fn parse_duration_vectors() {
    assert!(parse_duration("").is_some());
    assert_eq!(
        duration_offset("60m", crate::ranksystem::utils::SECONDS_PER_HOUR),
        crate::ranksystem::utils::SECONDS_PER_HOUR
    );
    assert_eq!(
        duration_offset("1h", crate::ranksystem::utils::SECONDS_PER_HOUR),
        crate::ranksystem::utils::SECONDS_PER_HOUR
    );
    assert_eq!(
        duration_offset(
            "1d12h",
            crate::ranksystem::utils::SECONDS_PER_DAY
                + 12 * crate::ranksystem::utils::SECONDS_PER_HOUR,
        ),
        crate::ranksystem::utils::SECONDS_PER_DAY
            + 12 * crate::ranksystem::utils::SECONDS_PER_HOUR
    );
    assert_eq!(duration_offset("1y", crate::ranksystem::utils::SECONDS_PER_YEAR),
        crate::ranksystem::utils::SECONDS_PER_YEAR);
    assert_eq!(parse_duration("12x"), None);
    assert_eq!(parse_duration("h"), None);
    assert_eq!(parse_duration("12"), None);
    assert_eq!(parse_duration("-5d"), None);
}

#[test]
fn get_time_and_text_vectors() {
    assert_eq!(get_time(0), [0, 0, 0, 0, 0, 0]);
    assert_eq!(get_time(59), [0, 0, 0, 0, 0, 59]);
    assert_eq!(get_time(60), [0, 0, 0, 0, 1, 0]);
    assert_eq!(get_time(3661), [0, 0, 0, 1, 1, 1]);
    let day = crate::ranksystem::utils::SECONDS_PER_DAY;
    assert_eq!(get_time(day + 1), [0, 0, 1, 0, 0, 1]);
    assert_eq!(time_text(90), "1 minutes, 30 seconds");
    assert_eq!(time_text(0), "0 seconds");
}

#[test]
fn apply_format_replaces_default_tags() {
    let mut store = fresh_store();
    store.set_rank("Steve", "Admin", None).unwrap();
    let session = view(&store, "Steve");
    let out = apply_format(
        "{nametag_ranks_prefix}{nametag_name-color}{name}{chat_format}hi",
        &session,
        &store.custom_tags,
    );
    assert_eq!(out, "§9[§bAdmin§9]§r §aSteve§5: §6hi");
}

#[test]
fn apply_format_keeps_unknown_tags() {
    let store = fresh_store();
    let session = view(&store, "Alex");
    let out = apply_format("§7{unknown_tag} {name}", &session, &store.custom_tags);
    assert_eq!(out, "§7{unknown_tag} Alex");
}

#[test]
fn custom_tags_override_defaults() {
    use std::sync::Arc;
    let mut store = fresh_store();
    store.register_custom_tag(
        "name",
        crate::ranksystem::store::RankStore::arc_resolver(|view| {
            format!("§b{}", view.name)
        }),
    );
    let session = view(&store, "Steve");
    assert_eq!(
        apply_format("{name}", &session, &store.custom_tags),
        "§bSteve"
    );
    assert!(Arc::strong_count(
        &store.custom_tags.first().unwrap().resolver
    ) >= 1);
}

#[test]
fn rank_json_roundtrip() {
    let mut rank = Rank::new("Moderator");
    rank.nametag_prefix = "§3[M] ".to_string();
    rank.nametag_name_color = "§b".to_string();
    rank.chat_prefix = "§3[M] ".to_string();
    rank.chat_name_color = "§b".to_string();
    rank.chat_format = " §7: §f".to_string();
    rank.permissions = vec!["a.b".to_string()];
    rank.inheritance = vec!["guest".to_string()];
    let json = rank.to_json();
    let parsed = Rank::from_json("Moderator", &json).unwrap();
    assert_eq!(parsed, rank);
    assert!(Rank::from_json("Bad", &serde_json::json!(42)).is_none());
}

#[test]
fn user_data_json_roundtrip() {
    let mut store = fresh_store();
    store.set_rank("Steve", "Admin", Some(1234)).unwrap();
    store.set_permission("Steve", "example.node", None).unwrap();
    let data = store.user("Steve").unwrap();
    let json = data.to_json();
    let parsed = crate::ranksystem::users::UserData::from_json(&json).unwrap();
    assert_eq!(parsed, *data);
}

#[test]
fn store_load_save_roundtrip() {
    let mut store = fresh_store();
    store.set_rank("Steve", "Owner", None).unwrap();
    store.set_permission("Steve", "example.perm", Some(999)).unwrap();
    let mut dir: PathBuf = std::env::temp_dir();
    dir.push(format!(
        "velors-ranksystem-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(store.save_ranks(&dir));
    assert!(store.save_users(&dir));
    let loaded = RankStore::load(&dir);
    assert!(loaded.rank_exists("Owner"));
    assert!(loaded.has_rank("Steve", "Owner"));
    assert!(loaded.has_permission("Steve", "ranksystem.command.*", false));
    assert_eq!(
        loaded.permission_expiry("Steve", "example.perm"),
        Some(999)
    );
    assert_eq!(loaded.default_rank, "guest");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn load_from_missing_directory_uses_defaults() {
    let dir: PathBuf = std::env::temp_dir().join(format!(
        "velors-ranksystem-missing-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let store = RankStore::load(&dir);
    assert_eq!(store.ranks.len(), 3);
    assert_eq!(store.default_rank, "guest");
}

#[test]
fn load_with_broken_files_uses_defaults() {
    let mut dir: PathBuf = std::env::temp_dir();
    dir.push(format!(
        "velors-ranksystem-broken-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let sub = dir.join("ranksystem");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("ranks.json"), "{not json").unwrap();
    std::fs::write(sub.join("users.json"), "[1,2").unwrap();
    let store = RankStore::load(&dir);
    assert_eq!(store.ranks.len(), 3);
    assert!(store.users.is_empty());
    // A broken file is never overwritten with defaults.
    assert!(store.ranks_load_failed && store.users_load_failed);
    assert!(!store.save_ranks(&dir));
    assert!(!store.save_users(&dir));
    assert_eq!(
        std::fs::read_to_string(sub.join("ranks.json")).unwrap(),
        "{not json"
    );
    assert_eq!(
        std::fs::read_to_string(sub.join("users.json")).unwrap(),
        "[1,2"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn store_prunes_ranks_missing_definitions() {
    let mut store = fresh_store();
    store.set_rank("Steve", "Admin", None).unwrap();
    store.delete_rank("Admin").unwrap();
    assert!(!store.has_rank("Steve", "Admin"));
    let ranks = store.user_ranks("Steve");
    assert_eq!(ranks[0].name, "Guest");
}

#[test]
fn form_bodies_are_well_formed() {
    let mut store = fresh_store();
    store.set_rank("Steve", "Admin", None).unwrap();
    let manage = FormRequest::Manage.body(&store);
    assert_eq!(manage["type"], "form");
    assert_eq!(manage["buttons"].as_array().unwrap().len(), 2);
    let editor = FormRequest::RankEditor { rank: "Admin".into() }.body(&store);
    assert_eq!(editor["type"], "custom_form");
    assert_eq!(editor["elements"].as_array().unwrap().len(), 10);
    let confirm = FormRequest::ConfirmDeleteRank { rank: "Admin".into() }.body(&store);
    assert_eq!(confirm["type"], "modal");
    let info = FormRequest::UserInfo { user: "Steve".into() }.body(&store);
    assert!(info["content"].as_str().unwrap().contains("Admin"));
}

#[test]
fn module_is_off_by_default() {
    // Existing servers must keep vanilla chat/nametag
    // behaviour until an operator enables the module.
    assert!(!crate::config::Config::default().rank_system_enabled);
}

#[test]
fn default_rank_permissions_reach_ranked_users() {
    let mut store = fresh_store();
    store
        .edit_rank("Guest", "add-permission", "guest.node")
        .unwrap();
    assert!(store.has_permission("Nobody", "guest.node", false));
    store.set_rank("Steve", "Admin", None).unwrap();
    assert!(store.has_permission("Steve", "guest.node", false));
}

#[test]
fn malformed_expiry_expires_never_permanent() {
    let data = serde_json::json!({
        "ranks": {"admin": "forever", "owner": 1.5},
        "permissions": {"a.b": "never", "c.d": null}
    });
    let user = crate::ranksystem::users::UserData::from_json(&data).unwrap();
    assert_eq!(user.ranks[0].expires, Some(0));
    assert_eq!(user.ranks[1].expires, Some(0));
    assert_eq!(user.permissions[0].expires, Some(0));
    assert_eq!(user.permissions[1].expires, None);
    assert!(crate::ranksystem::users::UserData::from_json(
        &serde_json::json!(42)
    )
    .is_none());
}

#[test]
fn rank_missing_sections_is_kept() {
    let rank = Rank::from_json(
        "Partial",
        &serde_json::json!({"permissions": ["a.b"]}),
    )
    .unwrap();
    assert_eq!(rank.name, "Partial");
    assert_eq!(rank.permissions, vec!["a.b".to_string()]);
    assert!(rank.nametag_prefix.is_empty());
}

#[test]
fn deleted_rank_inheritance_does_not_resurrect() {
    let mut store = fresh_store();
    store
        .create_rank("VIP", "", "", "", "", "", &["vip.node".into()], &[])
        .unwrap();
    store
        .edit_rank("Admin", "add-inheritance", "VIP")
        .unwrap();
    store.delete_rank("VIP").unwrap();
    assert!(store.get_rank("Admin").unwrap().inheritance
        .iter()
        .all(|p| p != "vip"));
    store
        .create_rank("VIP", "", "", "", "", "", &["vip.node".into()], &[])
        .unwrap();
    store.set_rank("Steve", "Admin", None).unwrap();
    assert!(!store.has_permission("Steve", "vip.node", false));
}

#[test]
fn add_inheritance_requires_existing_acyclic_parent() {
    let mut store = fresh_store();
    assert_eq!(
        store.edit_rank("Admin", "add-inheritance", "Missing"),
        Err(RankError::NotFound)
    );
    // Owner already inherits Admin; Admin -> Owner is a cycle.
    assert_eq!(
        store.edit_rank("Admin", "add-inheritance", "Owner"),
        Err(RankError::InvalidInput)
    );
    assert_eq!(
        store.create_rank("New", "", "", "", "", "", &[], &["Missing".into()]),
        Err(RankError::NotFound)
    );
}

#[test]
fn tick_expiry_keeps_permanent_twin() {
    let mut store = fresh_store();
    store.set_rank("Steve", "Admin", Some(100)).unwrap();
    store
        .users
        .get_mut("steve")
        .unwrap()
        .ranks
        .push(crate::ranksystem::users::RankEntry {
            name: "admin".into(),
            expires: None,
        });
    let events = store.tick_expiry(150);
    assert_eq!(events.len(), 1);
    assert!(store.has_rank("Steve", "Admin"));
    assert_eq!(store.rank_expiry("Steve", "Admin"), None);
}

#[test]
fn input_caps_reject_control_and_newlines() {
    let mut store = fresh_store();
    assert_eq!(
        store.set_permission("Steve", "bad\nnode", None),
        Err(RankError::InvalidInput)
    );
    assert_eq!(
        store.set_rank("bad\nname", "Admin", None),
        Err(RankError::InvalidInput)
    );
    assert_eq!(
        store.edit_rank("Admin", "chat-prefix", "x\n[Server] forged"),
        Err(RankError::InvalidInput)
    );
    assert_eq!(
        store.create_rank("bad\nrank", "", "", "", "", "", &[], &[]),
        Err(RankError::InvalidInput)
    );
    let long = "x".repeat(300);
    assert_eq!(
        store.edit_rank("Admin", "chat-prefix", &long),
        Err(RankError::InvalidInput)
    );
}

#[test]
fn form_expiry_shows_remaining_time() {
    let mut store = fresh_store();
    let soon = crate::ranksystem::utils::unix_now() + 3600;
    store.set_rank("Steve", "Admin", Some(soon)).unwrap();
    let info = FormRequest::UserInfo { user: "Steve".into() }.body(&store);
    let content = info["content"].as_str().unwrap();
    assert!(content.contains("expires in 1 hours"), "{content}");
    assert!(!content.contains("years"), "{content}");
    let duration = FormRequest::SelectRankDuration {
        user: "Steve".into(),
        rank: "Owner".into(),
    }
    .body(&store);
    assert_eq!(duration["type"], "custom_form");
    assert_eq!(duration["elements"].as_array().unwrap().len(), 2);
}
