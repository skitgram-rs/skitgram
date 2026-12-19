use super::*;
use std::cell::RefCell;
fn row(i: i64) -> Value {
    json!({"width":120,"height":120,"emoji":"🐈","format":{"@type":"stickerFormatWebp"},
    "sticker":{"id":i,"size":128},"thumbnail":{"file":{"id":10000+i,"size":64}}})
}
fn reply(req: &Value, mut body: Value) -> Value {
    body["@extra"] = req["@extra"].clone();
    body
}
fn catalogue(num: i64, per: i64) -> Picker {
    let mut p = Picker::default();
    let mut calls = Vec::new();
    p.load(7, 0, Some(12), 4, |q| calls.push(q));
    for q in &calls {
        let body = match q["@type"].as_str().unwrap() {
            "getPremiumStickers" => json!({"stickers":[row(11),row(11)]}),
            "getFavoriteStickers" => json!({"stickers":[row(12)]}),
            "getRecentStickers" => json!({"stickers":[row(11)]}),
            "getInstalledStickerSets" => {
                json!({"sets":(0..num).map(|i|json!({"title":format!("set {}",i),"id":format!("{}",9007199254740993i64+i),"size":per})).collect::<Vec<_>>()})
            }
            _ => json!({"categories":[]}),
        };
        p.receive(&reply(q, body), 4, |_| {});
    }
    p
}
#[test]
fn catalog_order_virtual_counts_and_visible_sets_only() {
    let mut p = catalogue(120, 100);
    let load = RefCell::new(None);
    let mut calls = Vec::new();
    p.pump(|q| calls.push(q), &|u| {
        if let Update::StickerCatalog(_, data) = u {
            *load.borrow_mut() = Some(data)
        }
    });
    let layout = load.into_inner().unwrap();
    assert_eq!(layout.total, 12002);
    assert_eq!(
        layout
            .spans
            .iter()
            .take(4)
            .map(|s| s.0.as_str())
            .collect::<Vec<_>>(),
        ["favorites", "recent", "set:0", "set:1"]
    );
    assert_eq!(
        layout
            .packs
            .iter()
            .take(3)
            .map(|s| s.0.as_str())
            .collect::<Vec<_>>(),
        ["favorites", "recent", "set:0"]
    );
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["set_id"], "9007199254740993");
    assert!(p.send_request(7, 5, Some(12), 4, None).is_none());
    p.receive(
        &reply(
            &calls[0],
            json!({"id":"9007199254740993","stickers":[row(77),row(77)]}),
        ),
        4,
        |_| {},
    );
    let q = p.send_request(7, 2, Some(12), 4, Some(17)).unwrap();
    assert_eq!(q["input_message_content"]["sticker"]["id"], 77);
    assert_eq!(q["reply_to"]["message_id"], 17);
    assert!(p.send_request(7, 3, Some(13), 4, None).is_none());
    assert!(p.send_request(7, 3, Some(12), 5, None).is_none());
    p.window(7, 96, 206);
    let mut next = Vec::new();
    p.pump(|q| next.push(q), &|_| {});
    assert_eq!(next.len(), 2);
    p.window(7, 2003, 2200);
    p.pump(|_| panic!("oversubscribed set requests"), &|_| {});
    p.window(6, 0, i32::MAX);
    assert_eq!(p.active, 2003..2195);
    assert!(
        p.nodes
            .iter()
            .skip(FIRST_SET)
            .filter(|n| n.data.is_some())
            .count()
            <= 1
    );
    p.load(8, -1, Some(12), 4, |_| panic!());
    assert!(p.nodes.is_empty());
    assert!(p.receive(
        &reply(&calls[0], json!({"stickers":[row(99)]})),
        4,
        |_| panic!()
    ));
    assert!(p.send_request(7, 3, Some(12), 4, None).is_none());
}
#[test]
fn search_coalesces_stale_requests_and_uses_real_emoji_keywords() {
    let mut p = catalogue(0, 0);
    p.pump(|_| {}, &|_| {});
    p.browse(8, 0, "", "ко", "");
    let mut values = Vec::new();
    p.pump(|q| values.push(q), &|_| {});
    assert_eq!(values[0]["query"], "ко");
    let old = values.remove(0);
    p.browse(9, 0, "", "кот", "");
    p.pump(|_| panic!("only one search may be live"), &|_| {});
    let stale = reply(&old, json!({"stickers":[row(98)]}));
    p.receive(&stale, 4, |_| panic!());
    p.pump(|q| values.push(q), &|_| {});
    let now = values.remove(0);
    assert_eq!(now["query"], "кот");
    p.receive(&reply(&now, json!({"stickers":[]})), 4, |q| values.push(q));
    let remote = values.remove(0);
    assert_eq!(remote["@type"], "searchStickers");
    assert_eq!(remote["query"], "кот");
    p.receive(
        &reply(&remote, json!({"stickers":[row(500),row(500)]})),
        4,
        |_| {},
    );
    p.pump(|_| {}, &|_| {});
    assert_eq!(p.nodes[RESULTS].size, 1);
    assert!(p.send_request(8, 0, Some(12), 4, None).is_none());
    assert_eq!(
        p.send_request(9, 0, Some(12), 4, None).unwrap()["input_message_content"]["sticker"]["id"],
        500
    );
    p.browse(10, 0, "", "", "❤️");
    p.pump(|q| values.push(q), &|_| {});
    assert_eq!(values[0]["query"], "❤️");
}
#[test]
fn saved_gifs_and_unicode_emoji_do_not_send_as_stickers() {
    let mut p = Picker::default();
    let mut qs = Vec::new();
    p.load(2, 2, Some(12), 5, |q| qs.push(q));
    assert_eq!(qs.len(), 1);
    assert_eq!(qs[0]["@type"], "getSavedAnimations");
    p.receive(&reply(&qs[0],json!({"animations":[{"animation":{"id":42},"file_name":"кот.gif"},{"animation":{"id":43},"file_name":"Dog.gif"}]})),5,|_|{});
    p.browse(3, 2, "", "КОТ", "");
    p.pump(|_| panic!(), &|_| {});
    assert_eq!(
        p.send_request(3, 0, Some(12), 5, None).unwrap()["input_message_content"]["animation"]
            ["id"],
        42
    );
    p.load(4, 1, Some(12), 5, |_| panic!());
    p.browse(5, 1, "", "кот", "");
    qs.clear();
    p.pump(|q| qs.push(q), &|_| {});
    assert_eq!(qs[0]["@type"], "searchEmojis");
    p.receive(
        &reply(
            &qs[0],
            json!({"emoji_keywords":[{"emoji":"🐈"},{"emoji":"🐈"}]}),
        ),
        5,
        |_| {},
    );
    p.pump(|_| panic!(), &|_| {});
    assert_eq!(p.nodes[RESULTS].size, 1);
    assert_eq!(p.entry(0).unwrap().label, "🐈");
    assert!(p.send_request(5, 0, Some(12), 5, None).is_none());
    assert_eq!(
        insert("Я 🔥 здесь", "👍", 7, 3),
        ("Я 👍 здесь".to_owned(), 7)
    );
}
#[test]
fn only_band_thumbnails_and_one_original_have_download_subscriptions() {
    let mut p = catalogue(0, 0);
    p.nodes[FAV].fill(media::entries(
        &json!((1..=90).map(row).collect::<Vec<_>>()),
        false,
        96,
    ));
    p.pump(|_| {}, &|_| {});
    p.browse(8, 0, "favorites", "", "");
    p.pump(|_| {}, &|_| {});
    for (i, e) in p.nodes[FAV].data.as_mut().unwrap().iter_mut().enumerate() {
        e.original = i as i64 + 201;
        e.motion_limit = 400;
    }
    p.window(8, 48, 51);
    p.motion(8, Some(49));
    p.motion(7, Some(0));
    let mut pool = downloads::Pool::default();
    p.offer(&mut pool);
    let mut files = Vec::new();
    pool.submit(None, |q| files.push(q["file_id"].as_i64().unwrap()));
    assert_eq!(files, [10049, 10050, 10051, 250]);
    p.window(8, 60, 64);
    assert!(p.animated.is_none());
}
#[test]
fn unsupported_or_empty_premium_is_not_invented_and_failed_sources_do_not_hide_other_sections() {
    let mut p = Picker::default();
    let mut qs = Vec::new();
    p.load(4, 0, Some(7), 6, |q| qs.push(q));
    for q in qs {
        let r = if q["@type"] == "getRecentStickers" {
            json!({"stickers":[row(72)]})
        } else {
            json!({"@type":"error","code":404})
        };
        p.receive(&reply(&q, r), 6, |_| {});
    }
    let cat = RefCell::new(None);
    p.pump(|_| panic!(), &|u| {
        if let Update::StickerCatalog(_, s) = u {
            *cat.borrow_mut() = Some(s)
        }
    });
    let cat = cat.into_inner().unwrap();
    assert_eq!(cat.spans.len(), 1);
    assert_eq!(cat.spans[0].0, "recent");
    assert_eq!(cat.status, Status::Partial);
}

fn featured_row(sticker: i64, pack: i64) -> Value {
    let mut r = row(sticker);
    r["set_id"] = json!(pack.to_string());
    r
}
fn featured_picker(rows: Value) -> Picker {
    let mut p = Picker::default();
    let mut qs = Vec::new();
    p.load(4, 0, Some(7), 6, |q| qs.push(q));
    for q in qs {
        let v = match q["@type"].as_str().unwrap() {
            "getPremiumStickers" => json!({"stickers":rows}),
            "getRecentStickers" => json!({"stickers":[row(5)]}),
            "getFavoriteStickers" => json!({"stickers":[row(6)]}),
            _ => json!({}),
        };
        p.receive(&reply(&q, v), 6, |_| panic!("unexpected immediate request"));
    }
    p
}
fn capture_picker(p: &mut Picker) -> (Vec<Value>, Option<Layout>) {
    let captured = RefCell::new(None);
    let mut requests = Vec::new();
    p.pump(|q| requests.push(q), &|u| {
        if let Update::StickerCatalog(_, data) = u {
            *captured.borrow_mut() = Some(data);
        }
    });
    (requests, captured.into_inner())
}
const A: i64 = 9_007_199_254_740_993;
const B: i64 = 9_007_199_254_740_995;
#[test]
fn premium_row_resolves_real_ids_once_without_reordering_or_merging_equal_titles() {
    let mut p = featured_picker(json!([
        featured_row(21, A),
        featured_row(22, B),
        featured_row(23, A),
        featured_row(21, A),
        featured_row(24, 77),
        featured_row(25, 0),
        row(26)
    ]));
    let (qs, first) = capture_picker(&mut p);
    let first = first.unwrap();
    assert_eq!(first.total, 2);
    assert_eq!(
        first.spans.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(),
        ["favorites", "recent"]
    );
    assert_eq!(first.packs.len(), 2);
    assert_eq!(
        qs.len(),
        2,
        "two asynchronous metadata requests, not one per sticker"
    );
    assert_eq!(qs[0]["set_id"], A.to_string());
    assert_eq!(qs[1]["set_id"], B.to_string());
    let b = reply(
        &qs[1],
        json!({"id":B.to_string(),"title":"Same title","stickers":[row(102)]}),
    );
    p.receive(&b, 6, |_| {});
    p.receive(&b, 6, |_| {});
    let (tail, early) = capture_picker(&mut p);
    assert!(early.is_none(), "late title must not reorder the row");
    assert_eq!(tail.len(), 1);
    assert_eq!(tail[0]["set_id"], "77");
    assert!(p.receive(
        &reply(&tail[0], json!({"@type":"error","code":404})),
        6,
        |_| {}
    ));
    let a = reply(
        &qs[0],
        json!({"id":A.to_string(),"title":"Same title","stickers":[row(101),row(103)]}),
    );
    assert!(
        p.receive(&a, 5, |_| {}),
        "wrong open epoch is recognized but ignored"
    );
    assert!(capture_picker(&mut p).1.is_none());
    p.receive(&a, 6, |_| {});
    let (none, ready) = capture_picker(&mut p);
    assert!(none.is_empty());
    let ready = ready.unwrap();
    assert_eq!(ready.total, 2, "premium preview is not a sendable cell");
    assert_eq!(
        ready
            .packs
            .iter()
            .skip(2)
            .map(|p| p.0.clone())
            .collect::<Vec<_>>(),
        [format!("premium:{A}"), format!("premium:{B}")]
    );
    assert!(ready.packs.iter().skip(2).all(|p| p.1 == "Same title"));
    assert_eq!(p.nodes[p.featured_nodes[0]].cover.id, 10021);
    assert_eq!(p.nodes[p.featured_nodes[1]].cover.id, 10022);
    assert!(p.send_request(4, 2, Some(7), 6, None).is_none());
    p.browse(5, 0, &format!("premium:{B}"), "", "");
    let (open, chosen) = capture_picker(&mut p);
    assert_eq!(open.len(), 1);
    assert_eq!(open[0]["set_id"], B.to_string());
    assert_eq!(chosen.unwrap().spans[0].0, format!("premium:{B}"));
    assert!(
        p.send_request(5, 0, Some(7), 6, None).is_none(),
        "tap only opens the set"
    );
    p.receive(
        &reply(&open[0], json!({"id":B.to_string(),"stickers":[row(102)]})),
        6,
        |_| {},
    );
    let send = p.send_request(5, 0, Some(7), 6, None).unwrap();
    assert_eq!(send["input_message_content"]["sticker"]["id"], 102);
    p.browse(6, 0, "", "", "");
    assert_eq!(capture_picker(&mut p).1.unwrap().total, 2);
}
#[test]
fn missing_premium_metadata_times_out_and_never_fabricates_names_or_covers() {
    let mut p = featured_picker(json!([
        featured_row(21, A),
        featured_row(22, B),
        featured_row(23, 88)
    ]));
    let (qs, _) = capture_picker(&mut p);
    p.receive(
        &reply(
            &qs[1],
            json!({"id":B.to_string(),"title":"Verified","stickers":[row(102)]}),
        ),
        6,
        |_| {},
    );
    let (tail, _) = capture_picker(&mut p);
    assert_eq!(tail.len(), 1);
    p.receive(
        &reply(
            &tail[0],
            json!({"id":"88","title":"","stickers":[row(123)]}),
        ),
        6,
        |_| {},
    );
    p.featured_started = Some(Instant::now() - Duration::from_secs(9));
    let out = capture_picker(&mut p).1.unwrap();
    assert_eq!(
        out.packs
            .iter()
            .skip(2)
            .map(|p| p.0.clone())
            .collect::<Vec<_>>(),
        [format!("premium:{B}")]
    );
    p.receive(
        &reply(
            &qs[0],
            json!({"id":A.to_string(),"title":"Too late","stickers":[row(105)]}),
        ),
        6,
        |_| {},
    );
    assert!(capture_picker(&mut p).1.is_none());
}
