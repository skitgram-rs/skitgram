//! Metadata stays on the account worker. No media file is opened just to build a section.
use super::*;
use std::collections::HashSet;

#[derive(Clone, Default)]
pub(super) struct Thumb {
    pub id: i64,
    pub path: Option<String>,
    decoded: bool,
    failed: bool,
}
impl Thumb {
    pub fn from(f: &Value) -> Self {
        let size = f["size"]
            .as_u64()
            .unwrap_or(0)
            .max(f["expected_size"].as_u64().unwrap_or(0));
        let id = (size <= downloads::SMALL)
            .then(|| f["id"].as_i64())
            .flatten()
            .unwrap_or(0);
        let path = (id > 0 && f["local"]["is_downloading_completed"] == true)
            .then(|| f["local"]["path"].as_str())
            .flatten()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Self {
            id,
            path,
            ..Self::default()
        }
    }
    pub fn offer(&self, pool: &mut downloads::Pool) {
        if self.id > 0 && self.path.is_none() && !self.failed {
            pool.offer(self.id, 4, downloads::SMALL);
        }
    }
    pub fn complete(&mut self, id: i64, file: Option<&Value>) {
        if self.id == id && self.path.is_none() {
            self.path = file
                .and_then(|f| f["local"]["path"].as_str())
                .filter(|p| !p.is_empty())
                .map(str::to_owned);
            self.failed = self.path.is_none();
        }
    }
    pub fn leave(&mut self) {
        self.decoded = false;
    }
    pub fn next(&mut self) -> Option<String> {
        if self.decoded {
            return None;
        }
        let path = self.path.clone()?;
        self.decoded = true;
        Some(path)
    }
}
#[derive(Clone, Default)]
pub(super) struct Entry {
    pub content: Value,
    pub label: String,
    pub thumb: Thumb,
    pub original: i64,
    pub motion_limit: u64,
    pub motion: Option<String>,
}
pub(super) fn entries(v: &Value, gif: bool, limit: usize) -> Vec<Entry> {
    let mut ids = HashSet::new();
    v.as_array().into_iter().flatten().filter_map(|row| {
        let item=&row[if gif {"animation"} else {"sticker"}];
        let id=item["id"].as_i64().filter(|x|*x>0)?;
        if !ids.insert(id) { return None; }
        let width=row["width"].as_i64().unwrap_or(0);
        let height=row["height"].as_i64().unwrap_or(0);
        let input=json!({"@type":"inputFileId","id":id});
        let (content,label)=if gif {
            (json!({"@type":"inputMessageAnimation","animation":input,"width":width,"height":height,
                "duration":row["duration"].as_i64().unwrap_or(0)}),
                row["file_name"].as_str().filter(|s|!s.is_empty()).unwrap_or("GIF"))
        } else {
            let emoji=row["emoji"].as_str().unwrap_or("");
            (json!({"@type":"inputMessageSticker","sticker":input,"width":width,"height":height,"emoji":emoji}),
                if emoji.is_empty() {"Стикер"} else {emoji})
        };
        let mut f=&row["thumbnail"]["file"];
        if f["id"].as_i64().unwrap_or(0)<=0 && !gif && row["format"]["@type"]=="stickerFormatWebp" { f=item; }
        let (original,motion_limit,motion)=motion_source(row,item,id,gif);
        Some(Entry {content,label:label.chars().take(96).collect(),thumb:Thumb::from(f),original,motion_limit,motion})
    }).take(limit).collect()
}
const MOTION_MAX: u64 = 4 << 20;
fn motion_source(row: &Value, file: &Value, id: i64, gif: bool) -> (i64, u64, Option<String>) {
    let size = file["size"]
        .as_u64()
        .unwrap_or(0)
        .max(file["expected_size"].as_u64().unwrap_or(0));
    let limit = if gif {
        MOTION_MAX
    } else {
        playback::sticker_download_limit(row, file).unwrap_or(0)
    };
    if limit == 0 || size > limit {
        return (0, 0, None);
    }
    let local = (file["local"]["is_downloading_completed"] == true)
        .then(|| file["local"]["path"].as_str().unwrap_or("").to_owned());
    (id, limit, local)
}
pub(super) fn local_motion(path: &str, limit: u64) -> playback::MediaFile {
    if !path.is_empty()
        && std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() <= limit)
    {
        return playback::MediaFile::local(4, path.into());
    }
    playback::MediaFile::default()
}
