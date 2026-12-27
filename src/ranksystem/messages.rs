pub const COMMAND_NAME: &str = "ranksystem";
pub const COMMAND_ALIAS: &str = "ranks";

pub const NO_SUBCOMMAND: &str =
    "§cNo subcommand provided, try using: /ranksystem help";
pub const UNKNOWN_SUBCOMMAND: &str = "§cUnknown subcommand, try /ranksystem help";

pub const RANK_NOT_FOUND: &str = "§cRank {%rank} not found!";
pub const RANK_ALREADY_EXISTS: &str = "§c{%rank} rank already exists!";
pub const RANK_DELETE_DEFAULT: &str = "§cYou cannot delete the default rank!";
pub const RANK_DELETE_SUCCESS: &str =
    "§eYou have successfully deleted the §c{%rank} §rrank";
pub const RANK_SET_DEFAULT_SUCCESS: &str = "§aDefault rank set to §e{%rank}";
pub const RANK_DEFAULT_REFUSE_ASSIGN: &str =
    "§cThe default rank is granted to everyone automatically!";
pub const RANK_DEFAULT_REFUSE_REMOVE: &str =
    "§cThe default rank cannot be removed!";
pub const USER_RANK_SET_SUCCESS: &str =
    "§a{%rank} §brank has been set to §e{%user}";
pub const USER_RANK_SET_ALREADY: &str = "§c{%user} already has the {%rank} rank!";
pub const USER_RANK_REMOVE_SUCCESS: &str =
    "§bYou have successfully §cremoved§b the §e{%rank} §brank from §a{%user}";
pub const USER_RANK_REMOVE_NO_RANK: &str = "§c{%user} does not have the {%rank} rank!";
pub const USER_RANK_EXPIRE_NOTIFY: &str = "§eYour §b{%rank} §erank has expired!";
pub const USER_PERMISSION_SET_SUCCESS: &str =
    "§a{%permission} §bpermission has been set to §e{%user}";
pub const USER_PERMISSION_REMOVE_SUCCESS: &str =
    "§bYou have successfully §cremoved§b the §e{%permission} §bpermission from §a{%user}";
pub const USER_PERMISSION_REMOVE_NO_PERMISSION: &str =
    "§c{%user} does not have the {%permission} permission!";
pub const USER_PERMISSION_EXPIRE_NOTIFY: &str =
    "§eYour §b{%permission} §epermission has expired!";
pub const USER_NOT_FOUND: &str = "§cUser {%user} not found!";
pub const RANK_EDIT_SUCCESS: &str = "§aRank §e{%rank} §aupdated";
pub const RANK_CREATED: &str = "§aRank §e{%rank} §acreated";
pub const TIME_INVALID: &str = "§cInvalid time provided!";
pub const TIME_ARGUMENTS: &str =
    "§aDuration arguments: y = year, M = month, w = week, d = day, h = hour, m = minute";
pub const PERMISSION_GRANTED_HINT: &str =
    "§7Rank permissions apply to plugin command nodes; operators bypass them.";

pub const CREDITS_TEXT: &str =
    "§bRankSystem §7for VeloRS — native Rust port of §eIvanCraft623/RankSystem\
     §7 (Apache-2.0), original author §dIvanCraft623§7.";
