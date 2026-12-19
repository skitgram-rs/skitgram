use super::*;
use image::RgbaImage;
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Key {
    id: i64,
    version: i32,
    mask: u8,
}
impl Key {
    fn new(id: i64, mid: i64, version: i32, sticker: bool, kind: i32) -> Self {
        Self {
            id: if id > 0 { id } else { -mid },
            version,
            mask: if sticker {
                1
            } else if kind == 3 {
                2
            } else {
                0
            },
        }
    }
    pub(crate) fn row(row: &crate::MessageItem) -> Self {
        Self::new(
            row.thumb_id as i64,
            row.key.parse().unwrap_or_default(),
            row.media_version,
            row.sticker,
            row.kind,
        )
    }
    pub(crate) fn message(m: &MessageView) -> Self {
        Self::new(m.thumbnail, m.id, m.media_version, m.sticker, m.asset.0)
    }
}
enum Input {
    File(i64, String),
    Embedded(Arc<Preview>),
}
pub(crate) struct Task {
    input: Input,
    generation: u64,
    key: Key,
    side: u32,
    quality: u32,
}
impl Task {
    pub(crate) fn decode(&self) -> Option<RgbaImage> {
        let mut img = match &self.input {
            Input::File(_, path) => {
                let file = std::fs::File::open(path).ok()?;
                if file.metadata().ok()?.len() > MAX_FILE {
                    return None;
                }
                let reader = image::ImageReader::new(std::io::BufReader::new(file))
                    .with_guessed_format()
                    .ok()?;
                limited(reader, 1024, 16 << 20)?
            }
            Input::Embedded(preview) => {
                let data = preview.embedded.as_ref()?;
                if data.len() > MAX_EMBEDDED {
                    return None;
                }
                let bytes = STANDARD.decode(data).ok()?;
                // TDLib JSON bytes are a complete JPEG, not an MTProto stripped thumbnail.
                limited(
                    image::ImageReader::with_format(
                        std::io::Cursor::new(bytes),
                        image::ImageFormat::Jpeg,
                    ),
                    128,
                    1 << 20,
                )?
            }
        };
        if img.width().max(img.height()) > self.side {
            img = img.thumbnail(self.side, self.side);
        }
        let mut img = img.into_rgba8();
        match self.key.mask {
            2 => {
                let side = img.width().min(img.height());
                img = image::imageops::crop_imm(
                    &img,
                    (img.width() - side) / 2,
                    (img.height() - side) / 2,
                    side,
                    side,
                )
                .to_image();
                circle_mask(img.as_mut(), side);
            }
            0 => round_preview(&mut img),
            _ => (),
        }
        Some(img)
    }
}
fn limited<R: std::io::BufRead + std::io::Seek>(
    mut reader: image::ImageReader<R>,
    side: u32,
    bytes: u64,
) -> Option<image::DynamicImage> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(side);
    limits.max_image_height = Some(side);
    limits.max_alloc = Some(bytes);
    reader.limits(limits);
    reader
        .decode()
        .ok()
        .filter(|v| v.width() > 0 && v.height() > 0 && v.width().max(v.height()) <= side)
}
#[derive(Default)]
struct State {
    quality: u32,
    bytes: usize,
    used: u64,
    tried_mini: bool,
    retried: HashSet<i64>,
    failed: HashSet<i64>,
}
struct Want {
    key: Key,
    source: Arc<Preview>,
    visible: bool,
    side: u32,
}
#[derive(Default)]
pub(crate) struct Thumbs {
    wanted: Vec<Want>,
    status: HashMap<Key, State>,
    local: HashMap<i64, String>,
    errors: HashMap<i64, (u8, Instant)>,
    tick: u64,
    revision: u32,
    generation: u64,
    drop_keys: VecDeque<Key>,
}
impl Thumbs {
    pub(crate) fn update(&mut self, inbox: &Inbox) {
        if self.generation != inbox.generation {
            *self = Self {
                generation: inbox.generation,
                ..Default::default()
            };
        }
        // Keep only decoded rows that still belong to this projection. A
        // deleted/edited row has already lost its image on the UI side.
        if self.revision != inbox.revision {
            self.revision = inbox.revision;
            let keys = inbox
                .messages
                .iter()
                .filter(|m| m.preview.is_some())
                .map(Key::message)
                .collect::<HashSet<_>>();
            self.status.retain(|key, _| keys.contains(key));
        }
        self.tick = self.tick.wrapping_add(1);
        let (near, visible, target) = inbox.media_window();
        let indices = visible
            .clone()
            .rev()
            .chain(near.filter(|i| !visible.contains(i)));
        let mut live = HashSet::new();
        let mut files = HashSet::new();
        let mut budget = BUDGET;
        let mut wanted = vec![];
        for i in indices {
            let Some(m) = inbox.messages.get(i) else {
                continue;
            };
            let Some(source) = &m.preview else { continue };
            let key = Key::message(m);
            if live.contains(&key) {
                continue;
            }
            let largest = source.variants.last().map_or(128, |v| v.side.max(128));
            // Do not resample a visible Telegram sticker below its native
            // 512px source just because the chat viewport reported a 320px
            // thumbnail bucket. The same bounded byte budget still applies.
            let requested = if m.sticker && visible.contains(&i) { target.max(512) } else { target };
            let mut side = requested.clamp(160, MAX_SIDE).min(largest);
            if side as usize * side as usize * 4 > budget {
                side = side.min(160)
            }
            let reserved = side as usize * side as usize * 4;
            if reserved > budget {
                break;
            }
            budget -= reserved;
            live.insert(key);
            for s in &source.variants {
                files.insert(s.id);
                if let Some(path) = &s.local {
                    if !self.errors.contains_key(&s.id) {
                        self.local.entry(s.id).or_insert_with(|| path.clone());
                    }
                }
            }
            let state = self.status.entry(key).or_default();
            if state.bytes > reserved {
                self.drop_keys.push_back(key);
                *state = State::default();
            }
            state.used = self.tick;
            wanted.push(Want {
                key,
                source: source.clone(),
                visible: visible.contains(&i),
                side,
            });
        }
        // Reverse scroll reuses Slint's images, not a second RGBA cache. Reserve
        // the worst case for every near row first. The rest is a bounded LRU.
        let mut warm = self
            .status
            .iter()
            .filter(|(k, s)| s.bytes > 0 && !live.contains(k))
            .map(|(k, s)| (*k, s.used, s.bytes))
            .collect::<Vec<_>>();
        warm.sort_unstable_by_key(|e| std::cmp::Reverse(e.1));
        for (k, _, bytes) in warm.into_iter().take(64) {
            if bytes <= budget {
                budget -= bytes;
                live.insert(k);
            }
        }
        self.status.retain(|key, state| {
            let keep = live.contains(key);
            if !keep && state.quality > 0 {
                self.drop_keys.push_back(*key);
            }
            keep
        });
        self.local.retain(|id, _| files.contains(id));
        self.errors.retain(|id, _| files.contains(id));
        self.wanted = wanted;
    }
    pub(crate) fn evicted(&mut self) -> Vec<Key> {
        self.drop_keys.drain(..).collect()
    }
    fn failure(&mut self, id: i64) {
        self.local.remove(&id);
        let now = Instant::now();
        let counter = self.errors.entry(id).or_insert((0, now));
        *counter = (counter.0.saturating_add(1), now);
        if counter.0 >= 3 {
            for w in &self.wanted {
                if w.source.variants.iter().any(|f| f.id == id) {
                    self.status.get_mut(&w.key).unwrap().failed.insert(id);
                }
            }
        }
    }
    pub(crate) fn completed(&mut self, id: i64, file: Option<&Value>) {
        if !self
            .wanted
            .iter()
            .any(|w| w.source.variants.iter().any(|f| f.id == id))
        {
            return;
        }
        let Some(file) = file.filter(|f| {
            f["size"].as_u64().unwrap_or(0) <= MAX_FILE
                && f["expected_size"].as_u64().unwrap_or(0) <= MAX_FILE
        }) else {
            if !self.local.contains_key(&id) {
                self.failure(id)
            }
            return;
        };
        self.local.insert(
            id,
            file["local"]["path"].as_str().unwrap_or_default().into(),
        );
        self.errors.remove(&id);
    }
    fn candidate<'a>(&self, w: &'a Want) -> Option<&'a PreviewSource> {
        let state = &self.status[&w.key];
        let available = |v: &&PreviewSource| {
            !state.failed.contains(&v.id)
                && !self
                    .errors
                    .get(&v.id)
                    .is_some_and(|(n, t)| *n >= 3 || t.elapsed() < Duration::from_millis(450 << *n))
        };
        let mut choices = w.source.variants.iter().filter(available);
        // Prefer a small first paint when even a minithumbnail is absent.
        if state.quality == 0
            && w.source.embedded.is_none()
            && !choices.clone().any(|f| self.local.contains_key(&f.id))
        {
            if let Some(low) = choices.clone().find(|f| f.side <= 160) {
                return Some(low);
            }
        }
        choices
            .clone()
            .find(|f| f.side >= w.side)
            .or_else(|| choices.next_back())
    }
    /// A failed file may be offered again once its delay has passed.
    pub(crate) fn backoff(&self) -> bool {
        self.errors.values().any(|(n, _)| *n < 3)
    }
    pub(crate) fn offer(&self, pool: &mut downloads::Pool) {
        // No speculative network access outside the viewport.
        let mut count = 0;
        for holes in [true, false] {
            for w in self.wanted.iter().filter(|w| w.visible) {
                let state = &self.status[&w.key];
                if holes != (state.quality == 0) {
                    continue;
                }
                let Some(v) = self.candidate(w) else { continue };
                if state.quality >= v.side.min(w.side) || self.local.contains_key(&v.id) {
                    continue;
                }
                pool.offer(v.id, if holes { 14 } else { 9 }, MAX_FILE);
                count += 1;
                if count >= MAX_PENDING {
                    return;
                }
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn next(&mut self) -> Option<decoders::Job> {
        self.visible().or_else(|| self.near())
    }
    pub(crate) fn visible(&mut self) -> Option<decoders::Job> {
        self.pick(0..2)
    }
    pub(crate) fn near(&mut self) -> Option<decoders::Job> {
        self.pick(2..3)
    }
    fn pick(&mut self, stages: std::ops::Range<u8>) -> Option<decoders::Job> {
        // Fill holes before improving quality. Never decode a remote file on the UI.
        for stage in stages {
            for w in &self.wanted {
                let s = self.status.get_mut(&w.key)?;
                if (if !w.visible {
                    2
                } else if s.quality == 0 {
                    0
                } else {
                    1
                }) != stage
                {
                    continue;
                }
                let local = w
                    .source
                    .variants
                    .iter()
                    .filter(|f| {
                        !s.failed.contains(&f.id)
                            && self.local.contains_key(&f.id)
                            && f.side.min(w.side) > s.quality
                    })
                    .max_by_key(|f| f.side.min(w.side));
                let (input, quality) = if let Some(f) = local {
                    (
                        Input::File(f.id, self.local.get(&f.id)?.clone()),
                        f.side.min(w.side),
                    )
                } else if s.quality == 0 && !s.tried_mini && w.source.embedded.is_some() {
                    s.tried_mini = true;
                    (Input::Embedded(w.source.clone()), 1)
                } else {
                    continue;
                };
                return Some(decoders::Job::Preview(Task {
                    input,
                    quality,
                    side: w.side,
                    generation: self.generation,
                    key: w.key,
                }));
            }
        }
        None
    }
    pub(crate) fn apply(&mut self, t: Task, image: Option<RgbaImage>) -> Option<(Key, RgbaImage)> {
        if t.generation != self.generation {
            return None;
        }
        let s = self.status.get_mut(&t.key)?;
        if s.quality >= t.quality {
            return None;
        }
        if let Some(img) = image {
            if self.wanted.iter().any(|w| {
                w.key == t.key && img.width().max(img.height()) <= w.side && t.quality <= w.side
            }) {
                s.quality = t.quality;
                s.bytes = img.as_raw().len();
                return Some((t.key, img));
            }
        } else if let Input::File(id, path) = t.input {
            // A stale TDLib path is recoverable. A second decode failure for
            // that file disables only that variant for this row.
            if s.failed.insert(id)
                && self.local.get(&id) == Some(&path)
                && !self.errors.contains_key(&id)
            {
                if s.retried.insert(id) {
                    s.failed.remove(&id);
                    self.failure(id);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telegram::live::planner::Viewport;
    fn photo(n: i64) -> Value {
        json!({"id":n,"chat_id":1,"content":{"@type":"messagePhoto","photo":{
            "sizes":[{"width":120,"height":120,"photo":{"id":n}},{"width":600,"height":600,"photo":{"id":n+500,"size":2097152}}]
        }}})
    }
    fn setup() -> Inbox {
        let mut inbox = Inbox::default();
        inbox.select(Some(1));
        inbox.handles.insert(1);
        inbox.revision = 1;
        for i in 1..=300 {
            inbox
                .messages
                .push(message(&photo(i), 1, &inbox.names).unwrap())
        }
        inbox
    }
    fn focus(i: &mut Inbox, n: usize) {
        i.report(Viewport {
            revision: i.revision,
            open: i.generation,
            handle: 1,
            visible: n - 1..n,
            near: n - 1..n,
            side: 720,
            ..Default::default()
        });
    }
    fn plan(t: &Thumbs, pool: &mut downloads::Pool) -> Vec<Value> {
        let mut q = vec![];
        t.offer(pool);
        pool.submit(None, |r| {
            if r["@type"] == "downloadFile" {
                q.push(r)
            }
        });
        q
    }
    fn response(t: &mut Thumbs, pool: &mut downloads::Pool, file: Value) -> bool {
        if let Some((id, ok)) = pool.complete(&file) {
            t.completed(id, ok.then_some(&file));
            true
        } else {
            false
        }
    }
    #[test]
    fn completed_local_thumbnail_survives_reopen_without_a_background_download() {
        const FILE: i64 = 41;
        const PATH: &str = "synthetic-tdlib-local";
        const SIDE: u32 = 120;

        // Only a single eligible 120 px source per open: photo()'s larger
        // alternative is over the existing thumbnail file-size limit.
        let mut available = photo(FILE);
        let remote = &mut available["content"]["photo"]["sizes"][0]["photo"];
        remote["size"] = json!(4096);
        remote["local"] = json!({"path": PATH, "is_downloading_completed": true});
        let mut incomplete = available.clone();
        incomplete["content"]["photo"]["sizes"][0]["photo"]["local"] =
            json!({"path": "synthetic-incomplete", "is_downloading_completed": false});

        let mut inbox = Inbox::default();
        assert_eq!(inbox.handles.insert(1), 1);
        inbox.handles.insert(2);
        let mut thumbs = Thumbs::default();
        let mut pool = downloads::Pool::default();

        fn open(inbox: &mut Inbox, raw: &Value) {
            inbox.select(Some(1));
            inbox.revision += 1;
            inbox.messages.push(message(raw, 1, &inbox.names).unwrap());
            focus(inbox, 1);
        }
        fn local_job(t: &mut Thumbs, generation: u64) -> Task {
            let Some(decoders::Job::Preview(job)) = t.visible() else {
                panic!("expected exactly one schedulable local thumbnail");
            };
            assert_eq!(job.generation, generation);
            assert_eq!(job.quality, SIDE);
            assert!(matches!(&job.input, Input::File(id, path) if *id == FILE && path == PATH));
            job
        }
        let completed = |extra: &Value| {
            json!({"@type": "file", "id": FILE, "@extra": extra, "size": 4096,
                "local": {"path": PATH, "is_downloading_completed": true}})
        };

        // A nonempty path alone is insufficient: one bounded transfer, no
        // second transfer or fake local decode while it is outstanding.
        open(&mut inbox, &incomplete);
        thumbs.update(&inbox);
        let requests = plan(&thumbs, &mut pool);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["file_id"], FILE);
        assert_eq!(requests[0]["limit"], MAX_FILE);
        assert_eq!(requests[0]["priority"], 14);
        assert!(pool.busy());
        assert!(thumbs.next().is_none());
        assert!(plan(&thumbs, &mut pool).is_empty());
        let retired = requests[0]["@extra"].clone();

        // A with fresh complete metadata needs no transfer; retire the
        // previous subscription without waiting for its TDLib reply.
        open(&mut inbox, &available);
        let earlier_open = inbox.generation;
        thumbs.update(&inbox);
        let mut commands = Vec::new();
        thumbs.offer(&mut pool);
        pool.submit(None, |request| commands.push(request));
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0]["@type"], "cancelDownloadFile");
        assert_eq!(commands[0]["file_id"], FILE);
        assert_eq!(commands[0]["only_if_pending"], true);
        assert!(!pool.busy());
        let stale_local = local_job(&mut thumbs, earlier_open);

        // Visit B (zero thumbnails), then reopen A with the same file/key
        // but a different Inbox generation. A delayed decode must not paint.
        inbox.select(Some(2));
        thumbs.update(&inbox);
        assert!(thumbs.local.is_empty());
        assert!(thumbs.next().is_none());
        assert!(plan(&thumbs, &mut pool).is_empty());
        assert!(!pool.busy());

        open(&mut inbox, &available);
        assert_ne!(inbox.generation, earlier_open);
        thumbs.update(&inbox);
        assert!(plan(&thumbs, &mut pool).is_empty());
        assert!(!pool.busy());
        assert!(thumbs.apply(stale_local, Some(RgbaImage::new(SIDE, SIDE))).is_none());
        assert!(thumbs.status.values().all(|s| s.quality == 0 && s.bytes == 0));
        let current = local_job(&mut thumbs, inbox.generation);
        assert!(thumbs.apply(current, Some(RgbaImage::new(SIDE, SIDE))).is_some());
        assert_eq!(thumbs.status.values().map(|s| s.bytes).sum::<usize>(), SIDE as usize * SIDE as usize * 4);
        for _ in 0..3 {
            thumbs.update(&inbox);
            assert!(thumbs.next().is_none());
            assert!(plan(&thumbs, &mut pool).is_empty());
            assert!(!pool.busy());
        }

        // If a later snapshot really is incomplete again, an old reply for
        // this exact file id cannot drop the permit of its new transfer.
        open(&mut inbox, &incomplete);
        thumbs.update(&inbox);
        let now = plan(&thumbs, &mut pool);
        assert_eq!(now.len(), 1);
        assert_eq!(now[0]["file_id"], FILE);
        assert_ne!(now[0]["@extra"], retired);
        assert!(!response(&mut thumbs, &mut pool, completed(&retired)));
        assert!(pool.busy());
        assert!(thumbs.next().is_none());
        assert!(plan(&thumbs, &mut pool).is_empty());
        assert!(response(&mut thumbs, &mut pool, completed(&now[0]["@extra"])));
        assert!(!pool.busy());
        let decoded = local_job(&mut thumbs, inbox.generation);
        assert!(thumbs.apply(decoded, Some(RgbaImage::new(SIDE, SIDE))).is_some());
        assert!(thumbs.next().is_none());
        assert!(plan(&thumbs, &mut pool).is_empty());
        assert!(!pool.busy());
    }

    #[test]
    fn three_hundred_distinct_and_reverse() {
        let mut inbox = setup();
        let mut t = Thumbs::default();
        let path =
            std::env::temp_dir().join(format!("skitgram-mini-test-{}.png", std::process::id()));
        image::RgbImage::from_pixel(15, 9, image::Rgb([7u8, 8, 9]))
            .save(&path)
            .unwrap();
        let mut pool = downloads::Pool::default();
        for n in (1..=300).chain([101, 1, 300]) {
            focus(&mut inbox, n);
            t.update(&inbox);
            assert!(t.evicted().len() <= 1);
            let requests = plan(&t, &mut pool);
            if n == 300 && requests.is_empty() {
                assert!(t.next().is_none());
                continue;
            }
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0]["file_id"], n);
            let file = json!({"@type":"file","id":n,"@extra":requests[0]["@extra"],"local":{"path":path,"is_downloading_completed":true}});
            assert!(response(&mut t, &mut pool, file));
            let Some(decoders::Job::Preview(job)) = t.next() else {
                panic!("missing {n}")
            };
            let img = job.decode();
            assert!(t.apply(job, img).is_some());
            assert!(t.next().is_none());
            assert!(t.local.len() == 1 && t.status.len() <= 65);
            assert!(t.status.values().map(|s| s.bytes).sum::<usize>() <= BUDGET);
        }
        std::fs::remove_file(path).unwrap()
    }
    #[test]
    fn inline_jpeg_limits_stale_and_retry() {
        let mut inbox = setup();
        let mut bytes = Vec::new();
        let image = image::RgbImage::from_pixel(14, 12, image::Rgb([20u8, 120, 255]));
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode_image(&image)
            .unwrap();
        let mut picture = photo(1);
        picture["content"]["photo"]["minithumbnail"] = json!({"data":STANDARD.encode(bytes)});
        inbox.messages[0] = message(&picture, 1, &inbox.names).unwrap();
        focus(&mut inbox, 1);
        let mut t = Thumbs::default();
        t.update(&inbox);
        let Some(decoders::Job::Preview(job)) = t.next() else {
            panic!()
        };
        let decoded = job.decode().unwrap();
        assert_eq!(decoded.dimensions(), (14, 12));
        let mut key = job.key;
        t.status.get_mut(&key).unwrap().quality = 120;
        assert!(t.apply(job, Some(decoded)).is_none());
        t.status.get_mut(&key).unwrap().quality = 0;
        let mut pool = downloads::Pool::default();
        let q = plan(&t, &mut pool);
        let err = json!({"@type":"error","@extra":q[0]["@extra"]});
        assert!(response(&mut t, &mut pool, err.clone()));
        assert!(plan(&t, &mut pool).is_empty());
        t.errors.get_mut(&1).unwrap().1 -= Duration::from_secs(2);
        assert_eq!(plan(&t, &mut pool).len(), 1);
        assert!(!response(&mut t, &mut pool, err));
        assert!(plan(&t, &mut pool).is_empty());
        focus(&mut inbox, 2);
        t.update(&inbox);
        key.version = 0;
        assert!(!t.status.contains_key(&key));
        let damaged = Task {
            key,
            input: Input::Embedded(Arc::new(Preview {
                embedded: Some("bad=".into()),
                variants: vec![],
            })),
            generation: 0,
            side: 720,
            quality: 1,
        };
        assert!(damaged.decode().is_none());
    }
    #[test]
    fn fast_jump_releases_all_four_permits_and_reuses_no_late_reply() {
        let mut inbox = setup();
        let mut pool = downloads::Pool::default();
        let mut t = Thumbs::default();
        let mut jump = |start: usize| {
            inbox.report(Viewport {
                revision: inbox.revision,
                open: inbox.generation,
                handle: 1,
                visible: start..start + 4,
                near: start..start + 12,
                side: 720,
                ..Default::default()
            });
            t.update(&inbox);
            plan(&t, &mut pool)
        };
        let first = jump(0);
        let last = jump(288);
        let again = jump(0);
        assert_eq!(first.len(), 4);
        assert_eq!(
            last.iter()
                .map(|q| q["file_id"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            [292, 291, 290, 289]
        );
        assert_eq!(again.len(), 4);
        assert!(!response(
            &mut t,
            &mut pool,
            json!({"@type":"error","@extra":first[0]["@extra"]})
        ));
        assert!(t.errors.is_empty());
        assert!(plan(&t, &mut pool).is_empty());
    }
    #[test]
    fn lower_size_is_promoted_and_warm_rows_have_byte_budget() {
        let mut i = setup();
        for n in 1..=90 {
            let mut item = photo(n);
            item["content"]["photo"]["sizes"][1]["photo"]["size"] = json!(80000);
            i.messages[n as usize - 1] = message(&item, 1, &i.names).unwrap();
        }
        let mut t = Thumbs::default();
        let mut pool = downloads::Pool::default();
        for n in 1..=90 {
            focus(&mut i, n);
            t.update(&i);
            for (id, side) in [(n, 120), (n + 500, 600)] {
                let q = plan(&t, &mut pool);
                assert_eq!(q[0]["file_id"], id);
                assert!(response(
                    &mut t,
                    &mut pool,
                    json!({"@type":"file","id":id,"@extra":q[0]["@extra"],
                    "local":{"path":"stub","is_downloading_completed":true}})
                ));
                let Some(decoders::Job::Preview(job)) = t.visible() else {
                    panic!()
                };
                assert!(t.apply(job, Some(RgbaImage::new(side, side))).is_some());
            }
            assert!(t.status.values().map(|s| s.bytes).sum::<usize>() <= BUDGET);
        }
        assert!(!t.evicted().is_empty());
        for n in (80..90).rev() {
            focus(&mut i, n);
            t.update(&i);
            assert!(plan(&t, &mut pool).is_empty());
            assert!(t.next().is_none());
        }
        // A new projection drops the now-deleted version even if there is
        // still room in the LRU.
        let old = Key::message(&i.messages[79]);
        i.revision += 1;
        i.messages[79].preview = None;
        focus(&mut i, 80);
        t.update(&i);
        assert!(!t.status.contains_key(&old));
    }
    #[test]
    fn restricted_media_never_gets_a_source_even_on_edit() {
        let mut i = setup();
        for field in ["is_secret", "has_spoiler", "self_destruct_type"] {
            let mut m = photo(1);
            if field == "self_destruct_type" {
                m[field] = json!({"@type":"messageSelfDestructTypeImmediately"})
            } else {
                m["content"][field] = json!(true);
            }
            m["content"]["photo"]["minithumbnail"] = json!({"data":"hidden"});
            let row = message(&m, 1, &i.names).unwrap();
            assert!(row.preview.is_none() && row.thumbnail == 0 && row.asset.0 == 0);
            i.messages[0] = row;
            let mut edited = m["content"].clone();
            edited["caption"] = json!({"text":"edited"});
            i.receive(&json!({"@type":"updateMessageContent","chat_id":1,"message_id":1,"new_content":edited}));
            let row = &i.messages[0];
            assert!(row.preview.is_none() && row.thumbnail == 0 && row.asset.0 == 0);
        }
    }
}
