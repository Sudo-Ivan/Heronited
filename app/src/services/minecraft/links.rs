//! CurseForge and Modrinth deep links for Minecraft content.

use gpui_kit::*;

use super::{MinecraftEvent, MinecraftService};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MinecraftLink {
    /// A modpack link that should open the Create dialog's modpack flow.
    ModrinthModpack { slug: String },
    /// One Modrinth mod, to install into a chosen instance.
    ModrinthMod { slug: String },
    /// Prism-compatible CurseForge install link.
    CurseForgeInstall { addon_id: u64, file_id: Option<u64> },
}

fn query_value<'a>(query: Option<&'a str>, key: &str) -> Option<&'a str> {
    query?.split('&').filter_map(|part| part.split_once('=')).find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
}

/// Parses the deep links Heronited accepts. Modrinth's app uses
/// `modrinth://modpack/<slug>` for the website install button; `modrinth://mod/<slug>`
/// is the analogous project form. CurseForge launchers use
/// `curseforge://install?addonId=<id>&fileId=<id>`.
pub fn parse_minecraft_link(link: &str) -> Option<MinecraftLink> {
    let (scheme, rest) = link.split_once("://")?;
    if scheme.eq_ignore_ascii_case("modrinth") {
        let mut parts = rest.trim_matches('/').split('/');
        let kind = parts.next()?;
        let slug = parts.next()?.split(['?', '#']).next()?.to_string();
        if slug.is_empty() {
            return None;
        }
        return match kind {
            "modpack" => Some(MinecraftLink::ModrinthModpack { slug }),
            "mod" => Some(MinecraftLink::ModrinthMod { slug }),
            _ => None,
        };
    }
    if scheme.eq_ignore_ascii_case("curseforge") {
        let (host, query) = rest.split_once('?').map(|(h, q)| (h, Some(q))).unwrap_or((rest, None));
        if !host.eq_ignore_ascii_case("install") {
            return None;
        }
        let addon_id = query_value(query, "addonId")?.parse().ok()?;
        let file_id = query_value(query, "fileId").and_then(|v| v.parse().ok());
        return Some(MinecraftLink::CurseForgeInstall { addon_id, file_id });
    }
    None
}

pub fn is_minecraft_link(link: &str) -> bool {
    parse_minecraft_link(link).is_some()
}

impl MinecraftService {
    /// Receives a link from the command line or a second app invocation. The
    /// Minecraft page turns the event into its Create dialog or instance pick.
    pub fn open_link(&mut self, link: String, cx: &mut Context<Self>) {
        match parse_minecraft_link(&link) {
            Some(parsed) => {
                self.pending_link = Some(parsed.clone());
                cx.emit(MinecraftEvent::Link(parsed));
            }
            None => cx.emit(MinecraftEvent::Notice { message: "This is not a supported Minecraft link".into(), error: true }),
        }
    }
}

/// A link from the command line or another invocation.
pub fn open_link(cx: &mut App, link: String) {
    super::super::minecraft(cx).update(cx, |service, cx| service.open_link(link, cx));
}

#[cfg(test)]
mod tests {
    use super::{parse_minecraft_link, MinecraftLink};

    #[test]
    fn parses_supported_deep_links() {
        assert_eq!(
            parse_minecraft_link("modrinth://modpack/fabulously-optimized"),
            Some(MinecraftLink::ModrinthModpack { slug: "fabulously-optimized".into() })
        );
        assert_eq!(parse_minecraft_link("modrinth://mod/sodium"), Some(MinecraftLink::ModrinthMod { slug: "sodium".into() }));
        assert_eq!(
            parse_minecraft_link("curseforge://install?addonId=123&fileId=456"),
            Some(MinecraftLink::CurseForgeInstall { addon_id: 123, file_id: Some(456) })
        );
        assert_eq!(
            parse_minecraft_link("curseforge://install?addonId=123"),
            Some(MinecraftLink::CurseForgeInstall { addon_id: 123, file_id: None })
        );
        assert!(parse_minecraft_link("modrinth://resourcepack/x").is_none());
        assert!(parse_minecraft_link("curseforge://install?fileId=456").is_none());
    }
}
