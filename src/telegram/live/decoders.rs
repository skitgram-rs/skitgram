//! Single CPU decode lane for chat pictures. IO/TDLib and Slint never decode
//! pictures here. The TDLib owner chooses the next job only on a free lane.
//! A permit lives until Slint has consumed the result, including stale results.
use super::*;
use image::RgbaImage;
use std::sync::Arc;

pub(super) enum Job {
    Original(playback::Ticket, String),
    Profile(i32, i64, String),
    ShelfThumbnail(i32, u64, i64, String),
    Sticker(i32, usize, String),
    Story(i64, PathBuf),
    Avatar(i64, i32, String),
    Preview(attachments::Task),
}
pub(super) enum Output {
    Original(playback::Ticket, String, Option<RgbaImage>),
    Profile(i32, i64, Option<RgbaImage>),
    ShelfThumbnail(i32, u64, i64, Option<RgbaImage>),
    Sticker(i32, usize, Option<RgbaImage>),
    Story(i64, Option<gallery::Prepared>),
    Avatar(i64, Option<Vec<u8>>),
    Preview(attachments::Task, Option<RgbaImage>),
}
pub(super) struct Permit(#[allow(dead_code)] Arc<()>);
#[cfg(feature = "history-lab")]
impl Permit {
    pub(crate) fn lab() -> Self {
        Self(Arc::new(()))
    }
}
#[cfg(target_os = "android")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ShelfFlight {
    pub epoch: i32,
    pub generation: u64,
    pub id: i64,
}

pub(super) struct Lane {
    tx: SyncSender<Job>,
    rx: Receiver<Output>,
    outstanding: Arc<()>,
    busy: bool,
    #[cfg(target_os = "android")]
    shelf_flight: Option<ShelfFlight>,
    original: Option<Job>,
    story: Option<Job>,
}
impl Lane {
    pub fn new() -> Self {
        let (tx, jobs) = mpsc::sync_channel::<Job>(1);
        let (completed, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("skitgram-images".into())
            .spawn(move || {
                while let Ok(job) = jobs.recv() {
                    let ready = match job {
                        Job::Original(ticket, path) => {
                            let image = original(&path);
                            Output::Original(ticket, path, image)
                        }
                        Job::Sticker(req,index,path) => {
                            let pixels=gallery::decode(&path).map(|img|{
                                if img.width().max(img.height())<=120 {img}
                                else {
                                    let max=img.width().max(img.height());
                                    image::imageops::thumbnail(&img,(img.width()*120/max).max(1),(img.height()*120/max).max(1))
                                }
                            });
                            Output::Sticker(req,index,pixels)
                        }
                        Job::ShelfThumbnail(epoch,generation,id,path) => {
                            Output::ShelfThumbnail(epoch,generation,id,gallery::decode_shelf(&path))
                        }
                        Job::Profile(epoch, id, path) => {
                            Output::Profile(epoch, id, gallery::decode(&path))
                        }
                        Job::Story(owner, path) => Output::Story(owner, gallery::prepare(&path)),
                        Job::Avatar(id, kind, path) => {
                            Output::Avatar(id, sync::avatar(&path, kind))
                        }
                        Job::Preview(task) => {
                            let decoded = task.decode();
                            Output::Preview(task, decoded)
                        }
                    };
                    if completed.send(ready).is_err() {
                        break;
                    }
                }
            })
            .expect("image decoder");
        Self {
            tx,
            rx,
            outstanding: Arc::new(()),
            busy: false,
            #[cfg(target_os = "android")]
            shelf_flight: None,
            original: None,
            story: None,
        }
    }
    pub fn story(&mut self, owner: i64, path: PathBuf) -> bool {
        if self.story.is_some() {
            return false;
        }
        self.story = Some(Job::Story(owner, path));
        true
    }
    pub fn request_original(&mut self, ticket: playback::Ticket, path: String) {
        self.original = Some(Job::Original(ticket, path));
    }
    pub fn cancel_original(&mut self) {
        self.original = None;
    }
    /// Decoded images still held by the UI. Their release wakes nothing.
    pub fn saturated(&self) -> bool {
        Arc::strong_count(&self.outstanding) >= 3
    }
    pub fn pending(&self) -> bool {
        self.busy || self.original.is_some()
    }
    pub fn start(&mut self, next: impl FnOnce() -> Option<Job>) {
        if self.busy || Arc::strong_count(&self.outstanding) >= 3 {
            return;
        }
        if let Some(job) = self
            .original
            .take()
            .or_else(|| self.story.take())
            .or_else(next)
        {
            #[cfg(target_os = "android")]
            let shelf_flight = match &job {
                Job::ShelfThumbnail(epoch, generation, id, _) => Some(ShelfFlight {
                    epoch: *epoch, generation: *generation, id: *id,
                }),
                _ => None,
            };
            self.busy = self.tx.try_send(job).is_ok();
            #[cfg(target_os = "android")]
            {
                self.shelf_flight = if self.busy { shelf_flight } else { None };
            }
        }
    }
    #[cfg(target_os = "android")]
    pub fn shelf_flight(&self) -> Option<ShelfFlight> {
        self.shelf_flight
    }

    pub fn poll(&mut self) -> Option<(Output, Permit)> {
        let result = self.rx.try_recv().ok()?;
        self.busy = false;
        #[cfg(target_os = "android")]
        {
            self.shelf_flight = None;
        }
        Some((result, Permit(self.outstanding.clone())))
    }
}
fn original(path: &str) -> Option<RgbaImage> {
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > 32 * 1024 * 1024 {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::BufReader::new(file))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let max = if cfg!(target_os = "android") {
        1920
    } else {
        2560
    };
    Some(
        if img.width().max(img.height()) > max {
            img.thumbnail(max, max)
        } else {
            img
        }
        .into_rgba8(),
    )
}
