//! Header-aware geometry and sparse Slint surface. A logical 30,000-sticker account
//! has only its visible cells (+ one row) and visible shelf covers resident as images.
use super::*;
use crate::{
    EmojiChoice, StickerBand, StickerChip, StickerItem, StickerPack, StickerPanel, StickerSection,
};
use slint::{ModelNotify, ModelTracker};
use std::ops::Range;
use std::path::Path;
#[path = "emoji_catalog.rs"]
mod emoji_catalog;

struct Sparse {
    total: usize,
    data: RefCell<HashMap<usize, StickerItem>>,
    notify: ModelNotify,
}
impl Model for Sparse {
    type Data = StickerItem;
    fn row_count(&self) -> usize {
        self.total
    }
    fn row_data(&self, i: usize) -> Option<StickerItem> {
        (i < self.total).then(|| self.data.borrow().get(&i).cloned().unwrap_or_default())
    }
    fn set_row_data(&self, i: usize, item: StickerItem) {
        if i < self.total {
            self.data.borrow_mut().insert(i, item);
            self.notify.row_changed(i);
        }
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
#[derive(Default)]
struct Windows {
    req: i32,
    cells: Range<usize>,
    rail: Range<usize>,
}
thread_local! {static WINDOWS:RefCell<Windows>=RefCell::new(Windows::default());}
type Geometry = (ModelRc<StickerSection>, i32, f32, f32, Vec<f32>, i32);
thread_local! { static GEO:RefCell<Option<Geometry>>=const{RefCell::new(None)}; }
pub(super) fn reset(req: i32) {
    GEO.with_borrow_mut(|g| *g = None);
    WINDOWS.with_borrow_mut(|w| {
        *w = Windows {
            req,
            cells: 0..24,
            rail: 0..12,
        }
    });
}
pub(super) fn window(ui: &MainWindow, req: i32, start: i32, end: i32, rail: bool) {
    let p = ui.global::<StickerPanel>();
    if p.get_request_id() != req {
        return;
    }
    let start = start.max(0) as usize;
    let end = (end.max(0) as usize).clamp(start, start + 192);
    let next = start..end;
    let old = WINDOWS.with_borrow_mut(|w| {
        if w.req != req {
            return None;
        }
        Some(std::mem::replace(
            if rail { &mut w.rail } else { &mut w.cells },
            next.clone(),
        ))
    });
    let Some(old) = old.filter(|r| r != &next) else {
        return;
    };
    if rail {
        let model = p.get_packs();
        for i in old.filter(|i| !next.contains(i)) {
            if let Some(mut item) = model.row_data(i).filter(|r| r.preview.size().width > 0) {
                item.preview = Image::default();
                model.set_row_data(i, item);
            }
        }
    } else {
        let model = p.get_items();
        if let Some(m) = model.as_any().downcast_ref::<Sparse>() {
            let removed: Vec<_> = old
                .filter(|i| !next.contains(i) && m.data.borrow_mut().remove(i).is_some())
                .collect();
            for i in removed {
                m.notify.row_changed(i);
            }
        }
    }
}
pub(super) fn status(kind: stickers::Status) -> crate::PickerStatusKind {
    use crate::PickerStatusKind as Ui;
    use stickers::Status as Worker;
    match kind {
        Worker::Loading => Ui::Loading,
        Worker::Searching => Ui::Searching,
        Worker::SearchFailed => Ui::SearchFailed,
        Worker::SearchEmpty => Ui::SearchEmpty,
        Worker::SavedGifsFailed => Ui::SavedGifsFailed,
        Worker::SavedGifsEmpty => Ui::SavedGifsEmpty,
        Worker::Partial => Ui::Partial,
        Worker::StickersEmpty => Ui::StickersEmpty,
        Worker::PackFailed => Ui::PackFailed,
        Worker::TelegramTimeout => Ui::TelegramTimeout,
    }
}
// These four keys are minted only by the remote picker. User pack keys
// have set:/premium: prefixes; a raw title is never a discriminator.
fn remote_title_kind(key: &str) -> crate::StickerTitleKind {
    use crate::StickerTitleKind as Kind;
    match key {
        "favorites" => Kind::Favorites,
        "recent" => Kind::Recent,
        "results" => Kind::SearchResults,
        "saved" => Kind::SavedGifs,
        _ => Kind::Raw,
    }
}
pub(super) fn catalog(ui: &MainWindow, req: i32, data: stickers::Layout) {
    let p = ui.global::<StickerPanel>();
    if p.get_request_id() != req || p.get_tab() < 0 {
        return;
    }
    let old = p.get_packs();
    let previews: HashMap<_, _> = old.iter().map(|pack| (pack.key, pack.preview)).collect();
    let premium_count = data
        .packs
        .iter()
        .filter(|(key, _, _)| key.starts_with("premium:"))
        .count();
    let packs = data
        .packs
        .into_iter()
        .map(|(key, label, mark)| StickerPack {
            preview: previews.get(key.as_str()).cloned().unwrap_or_default(),
            title_kind: remote_title_kind(&key),
            key: key.into(),
            label: label.into(),
            mark: mark.into(),
        })
        .collect::<Vec<_>>();
    if old.row_count() != packs.len()
        || !old
            .iter()
            .zip(packs.iter())
            .all(|(a, b)| a.key == b.key && a.label == b.label && a.title_kind == b.title_kind && a.mark == b.mark)
    {
        p.set_packs(ModelRc::new(VecModel::from(packs)));
    }
    p.set_premium_count(premium_count as i32);
    p.set_chips(ModelRc::new(VecModel::from(
        data.chips
            .into_iter()
            .map(|(key, label, symbol)| StickerChip {
                key: key.into(),
                label: label.into(),
                symbol: symbol.into(),
            })
            .collect::<Vec<_>>(),
    )));
    let existing = p.get_items();
    if existing.row_count() != data.total || existing.as_any().downcast_ref::<Sparse>().is_none() {
        p.set_items(ModelRc::new(Sparse {
            total: data.total,
            data: Default::default(),
            notify: Default::default(),
        }));
    }
    p.set_sections(ModelRc::new(VecModel::from(
        data.spans
            .into_iter()
            .map(|(key, label, start, count, unavailable)| StickerSection {
                title_kind: remote_title_kind(&key),
                key: key.into(),
                label: label.into(),
                first: start as i32,
                count: count as i32,
                unavailable,
            })
            .collect::<Vec<_>>(),
    )));
    p.set_status_kind(status(data.status));
}
pub(super) fn cells(ui: &MainWindow, req: i32, rows: Vec<(usize, String, bool)>) {
    let p = ui.global::<StickerPanel>();
    if p.get_request_id() != req || p.get_tab() < 0 {
        return;
    }
    let m = p.get_items();
    let allowed = WINDOWS.with_borrow(|w| w.cells.clone());
    let mut changed_animation = None::<(usize, usize)>;
    for (i, label, animated) in rows {
        if !allowed.contains(&i) {
            continue;
        }
        if let Some(mut r) = m.row_data(i) {
            if r.label.as_str() != label || r.animated != animated {
                if animated {
                    let (lo, hi) = changed_animation.unwrap_or((i, i + 1));
                    changed_animation = Some((lo.min(i), hi.max(i + 1)));
                }
                r.label = label.into();
                r.animated = animated;
                m.set_row_data(i, r);
            }
        }
    }
    if let Some((lo, hi)) = changed_animation {
        player::picker_motion::rows_changed(ui, req, lo, hi);
    }
}
pub(super) fn image(ui: &MainWindow, req: i32, index: usize, img: &image::RgbaImage) {
    let p = ui.global::<StickerPanel>();
    if p.get_request_id() != req || !matches!(p.get_tab(), 0 | 2) {
        return;
    }
    if index >= stickers::RAIL_TAG {
        let i = index - stickers::RAIL_TAG;
        let m = p.get_packs();
        if let Some(mut item) = m.row_data(i) {
            if !item.key.as_str().starts_with("premium:")
                && !WINDOWS.with_borrow(|w| w.rail.contains(&i))
            {
                return;
            }
            item.preview = to_image(img);
            m.set_row_data(i, item);
        }
    } else if WINDOWS.with_borrow(|w| w.cells.contains(&index)) {
        let m = p.get_items();
        if let Some(mut row) = m.row_data(index) {
            row.preview = to_image(img);
            m.set_row_data(index, row);
        }
    }
}
fn geometry(s: &StickerSection, cols: i32, row: f32, header: f32) -> (f32, f32) {
    let has_title = s.title_kind != crate::StickerTitleKind::Raw || !s.label.is_empty() || s.unavailable;
    let head = if has_title { header } else { 0.0 };
    let rows = (s.count.max(0) + cols - 1) / cols;
    (head, head + rows as f32 * row)
}
fn band(
    sections: ModelRc<StickerSection>,
    cols: i32,
    row: f32,
    header: f32,
    top: f32,
    height: f32,
) -> StickerBand {
    let mut result = StickerBand::default();
    if cols <= 0 || row <= 0. || height <= 0. || !top.is_finite() || !height.is_finite() {
        return result;
    }
    GEO.with_borrow_mut(|cache| {
        if cache.as_ref().is_none_or(|(m, c, r, h, _, _)| {
            *m != sections || *c != cols || *r != row || *h != header
        }) {
            let (mut y, mut total) = (0., 0);
            let ends = sections
                .iter()
                .map(|s| {
                    y += geometry(&s, cols, row, header).1;
                    total = s.first + s.count;
                    y
                })
                .collect();
            *cache = Some((sections.clone(), cols, row, header, ends, total));
        }
        let (_, _, _, _, ends, total) = cache.as_ref().unwrap();
        let first_section = ends.partition_point(|&y| y <= top);
        let mut y = if first_section > 0 {
            ends[first_section - 1]
        } else {
            0.
        };
        let mut seen = false;
        for idx in first_section..ends.len() {
            if y >= top + height {
                break;
            }
            let Some(s) = sections.row_data(idx) else {
                break;
            };
            let (head, h) = geometry(&s, cols, row, header);
            let count = s.count.max(0);
            let body = y + head;
            if top < y + h && top + height > body && count > 0 {
                let first = (((top - body) / row).floor().max(0.) as i32 * cols).min(count);
                let end = (((top + height - body) / row).ceil().max(0.) as i32 * cols).min(count);
                if first < end {
                    if !seen {
                        result.visible_first = s.first + first;
                        seen = true;
                    }
                    result.visible_end = s.first + end;
                }
            }
            y += h;
        }
        if seen {
            result.first = (result.visible_first - cols).max(0);
            result.end = (result.visible_end + cols).min(*total);
        }
        result
    })
}
struct EmojiRows {
    rows: emoji_catalog::Rows,
    tracker: ModelNotify,
}
impl Model for EmojiRows {
    type Data = EmojiChoice;
    fn row_count(&self) -> usize {
        self.rows.len()
    }
    fn row_data(&self, i: usize) -> Option<EmojiChoice> {
        self.rows.get(i).map(|(value, name)| EmojiChoice {
            value: value.into(),
            name: name.into(),
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.tracker
    }
}
fn bind_local_emoji(ui: &MainWindow, base: Option<&Path>) {
    let panel = ui.global::<StickerPanel>();
    let catalogue = Rc::new(RefCell::new(emoji_catalog::Catalog::new(base)));
    let weak = ui.as_weak();
    let data = catalogue.clone();
    panel.set_emoji_categories(ModelRc::new(VecModel::from(
        emoji_catalog::groups()
            .map(|(key, label, symbol)| StickerChip {
                key: key.into(),
                label: label.into(),
                symbol: symbol.into(),
            })
            .collect::<Vec<_>>(),
    )));
    panel.on_emoji_filter(move |query, group| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let view = data.borrow().view(query.as_str(), group.as_str());
        let p = ui.global::<StickerPanel>();
        p.set_emoji_items(ModelRc::new(EmojiRows {
            rows: view.rows,
            tracker: Default::default(),
        }));
        p.set_emoji_sections(ModelRc::new(VecModel::from(
            view.sections
                .into_iter()
                .map(|section| StickerSection {
                    key: section.key.into(),
                    label: section.label.into(),
                    title_kind: p.invoke_emoji_category_kind(section.key.into()),
                    first: section.first as i32,
                    count: section.count as i32,
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
        use crate::PickerStatusKind as Ui;
        use emoji_catalog::EmptyStatus;
        p.set_emoji_status_kind(match view.status {
            EmptyStatus::None => Ui::None,
            EmptyStatus::Search => Ui::EmojiEmpty,
            EmptyStatus::Recent => Ui::RecentEmojiEmpty,
        });
    });
    panel.on_emoji_remember(move |value| {
        catalogue.borrow_mut().remember(value.as_str());
    });
    panel.set_local_catalog(true);
}
pub(super) fn bind(ui: &MainWindow, channel: Rc<RefCell<Channel>>, base: Option<&Path>) {
    bind_local_emoji(ui, base);
    let weak = ui.as_weak();
    ui.global::<crate::Preferences>().on_stop_picker_previews(move || {
        if let Some(ui) = weak.upgrade() {
            player::picker_motion::disable(&ui);
        }
    });
    let p = ui.global::<StickerPanel>();
    p.on_catalog_window(band);
    p.on_catalog_position(|sections, key, cols, row, header| {
        if cols <= 0 || row <= 0. {
            return -1.;
        }
        let mut y = 0.;
        for s in sections.iter() {
            if key == s.key {
                return y;
            }
            y += geometry(&s, cols, row, header).1;
        }
        -1.
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    p.on_rail_window(move |req, a, b| {
        if let Some(ui) = weak.upgrade() {
            window(&ui, req, a, b, true);
        }
        pipe.borrow()
            .reports
            .post(|m| m.picker_rail = Some((req, a, b)));
    });
    let weak = ui.as_weak();
    p.on_browse(move |tab, req, pack, query, chip| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let p = ui.global::<StickerPanel>();
        if p.get_request_id() != req || p.get_tab() != tab {
            return;
        }
        reset(req);
        player::picker_motion::reset(&ui, req);
        let g = ui.global::<Telegram>();
        if !channel.borrow().send(Command::StickerBrowse(
            req,
            tab,
            g.get_selected(),
            open_id(),
            pack.to_string(),
            query.to_string(),
            chip.to_string(),
        )) {
            p.set_status_kind(crate::PickerStatusKind::LoadFailed);
        }
    });
}
