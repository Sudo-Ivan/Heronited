//! Nexus Mods' tracked mods (`/user/tracked_mods.json`): mods the user
//! follows on the site.

use serde::Deserialize;

use super::api;
use crate::http;

/// One tracked mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedMod {
    pub mod_id: u64,
    pub domain_name: String,
}

impl<'de> Deserialize<'de> for TrackedMod {
    fn deserialize<D>(d: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default, deserialize_with = "crate::http::null_default")]
            mod_id: u64,
            #[serde(default, deserialize_with = "crate::http::null_default")]
            domain_name: String,
        }
        let raw = Raw::deserialize(d)?;
        Ok(Self { mod_id: raw.mod_id, domain_name: raw.domain_name })
    }
}

/// Every mod the account tracks, all games together.
pub fn tracked(api_key: &str) -> Result<Vec<TrackedMod>, String> {
    Ok(api::rest(api_key, "/user/tracked_mods.json")?)
}

#[derive(Debug, Deserialize)]
struct WriteReply {
    message: String,
}

/// The small JSON answer of a track write (`{"message":"..."}`). Empty
/// answers are accepted too: the status already carries success.
fn parse_write_reply(body: &str) -> Result<Option<String>, serde_json::Error> {
    if body.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str::<WriteReply>(body).map(|r| Some(r.message))
}

fn write_tracking(api_key: &str, domain: &str, mod_id: u64, delete: bool) -> Result<(), String> {
    let path = format!("/user/tracked_mods.json?domain_name={}", http::encode(domain));
    let body = match api::rest_form(api_key, &path, &format!("mod_id={mod_id}"), delete) {
        Ok(body) => body,
        Err(e) if !delete && e.status() == Some(422) => return Ok(()), // already tracked: the state asked for
        Err(e) => return Err(e.into()),
    };
    if let Err(e) = parse_write_reply(&body) {
        log::debug!("Nexus tracking answer was not its usual JSON: {e}");
    }
    Ok(())
}

/// Follows the mod with the account. Nexus answering that it already is
/// tracked is success too (it is the state asked for).
pub fn track(api_key: &str, domain: &str, mod_id: u64) -> Result<(), String> {
    write_tracking(api_key, domain, mod_id, false)
}

/// Stops following the mod with the account.
pub fn untrack(api_key: &str, domain: &str, mod_id: u64) -> Result<(), String> {
    write_tracking(api_key, domain, mod_id, true)
}

#[cfg(test)]
mod tests {
    use super::TrackedMod;

    #[test]
    fn tracked_mods_answer_as_a_list() {
        let v: Vec<TrackedMod> = serde_json::from_str(
            r#"[{"mod_id":12604,"domain_name":"skyrimspecialedition"},{"mod_id":7,"domain_name":"cyberpunk2077","extra":true}]"#,
        )
        .unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].mod_id, v[0].domain_name.as_str()), (12604, "skyrimspecialedition"));
        assert_eq!((v[1].mod_id, v[1].domain_name.as_str()), (7, "cyberpunk2077"));
    }

    #[test]
    fn track_writes_answer_with_a_message() {
        assert_eq!(
            super::parse_write_reply(r#"{"message":"User 123 is now Tracking Mod: 456"}"#).unwrap(),
            Some("User 123 is now Tracking Mod: 456".into())
        );
        assert_eq!(super::parse_write_reply("").unwrap(), None);
        assert!(super::parse_write_reply("not json").is_err());
    }

    #[test]
    fn missing_or_null_fields_read_as_empty() {
        let v: Vec<TrackedMod> = serde_json::from_str(r#"[{},{"mod_id":null,"domain_name":null}]"#).unwrap();
        assert_eq!((v[0].mod_id, v[0].domain_name.as_str()), (0, ""));
        assert_eq!((v[1].mod_id, v[1].domain_name.as_str()), (0, ""));
    }
}
