//! Experimental v1: data only. Registration and dispatch are explicit host calls.
use std::collections::BTreeMap;

pub const API_VERSION: u32 = 1;
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    TooLarge,
    Invalid,
    Version,
    Capability,
    Duplicate,
    Full,
    Unknown,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Notice<'a> {
    pub plugin: &'a str,
    pub text: &'a str,
}

#[derive(Default)]
pub struct Registry {
    notices: BTreeMap<String, String>,
}

impl Registry {
    /// Explicit opt-in by the host. No source path, executable, or chat context.
    pub fn register(&mut self, manifest: &[u8]) -> Result<(), Error> {
        if manifest.len() > 4096 {
            return Err(Error::TooLarge);
        }
        let obj =
            serde_json::from_slice::<serde_json::Value>(manifest).map_err(|_| Error::Invalid)?;
        let fields = obj.as_object().ok_or(Error::Invalid)?;
        if obj["api"].as_u64() != Some(API_VERSION as u64) {
            return Err(Error::Version);
        }
        if obj["capability"] != "ui.notice" {
            return Err(Error::Capability);
        }
        if fields.len() != 4 {
            return Err(Error::Invalid);
        }
        let id = obj["id"].as_str().ok_or(Error::Invalid)?;
        let text = obj["text"].as_str().ok_or(Error::Invalid)?;
        if id.is_empty()
            || id.len() > 48
            || !id.starts_with(|c: char| c.is_ascii_lowercase())
            || !id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            || text.trim().is_empty()
            || text.chars().count() > 160
            || text.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
        {
            return Err(Error::Invalid);
        }
        if self.notices.contains_key(id) {
            return Err(Error::Duplicate);
        }
        if self.notices.len() >= 32 {
            return Err(Error::Full);
        }
        self.notices.insert(id.into(), text.into());
        Ok(())
    }
    pub fn invoke(&self, id: &str) -> Result<Notice<'_>, Error> {
        let (plugin, text) = self.notices.get_key_value(id).ok_or(Error::Unknown)?;
        Ok(Notice { plugin, text })
    }
    pub fn unregister(&mut self, id: &str) -> bool {
        self.notices.remove(id).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &[u8] = include_bytes!("../plugins/example.json");
    #[test]
    fn lifecycle() {
        let mut r = Registry::default();
        r.register(SAMPLE).unwrap();
        assert_eq!(r.register(SAMPLE), Err(Error::Duplicate));
        assert_eq!(r.invoke("hello").unwrap().text, "Привет!");
        assert!(r.unregister("hello"));
        assert_eq!(r.invoke("hello"), Err(Error::Unknown));
    }
    #[test]
    fn deny_by_default() {
        let mut r = Registry::default();
        assert_eq!(r.register(&[0; 4097]), Err(Error::TooLarge));
        for v in [
            r#"{"api":2}"#,
            r#"{"api":1,"capability":"chat.read"}"#,
            r#"{"api":1,"capability":"ui.notice","id":"hello","text":"ok","exec":"test"}"#,
            r#"{"api":1,"capability":"ui.notice","id":"../x","text":"ok"}"#,
        ] {
            assert!(r.register(v.as_bytes()).is_err())
        }
        assert!(r.notices.is_empty());
    }
}
