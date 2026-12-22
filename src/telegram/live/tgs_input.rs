//! Strict, bounded vector-only input gate before the native C++ parser.
use flate2::bufread::GzDecoder;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::io::Read;

pub const MAX_PACKED: usize = 64 * 1024;
const MAX_JSON: usize = 2 * 1024 * 1024;
pub const MAX_SIDE: usize = 512;
pub const MAX_FRAMES: usize = 360;
// A vertex and its two tangents already cost nine JSON values per keyframe.
// Bound serialized keyframes separately from expanded layer count and depth.
const MAX_NODES: usize = 120_000;
const MAX_DRAW_NODES: usize = 156_000;
const MAX_LAYERS: usize = 192;
const MAX_ASSETS: usize = 64;
const MAX_CHAIN: usize = 16;

#[derive(Debug, PartialEq, Eq)]
pub enum Reject {
    Gzip,
    Json,
    Budget,
    Metadata,
    External,
    Graph,
}

pub struct Vector {
    pub data: CString,
    pub size: (usize, usize),
    pub frames: usize,
    pub fps: f64,
}

pub fn decode(bytes: &[u8]) -> Result<Vector, Reject> {
    if bytes.len() > MAX_PACKED {
        return Err(Reject::Budget);
    }
    if !bytes.starts_with(&[0x1f, 0x8b]) {
        return Err(Reject::Gzip);
    }
    let mut decoder = GzDecoder::new(bytes);
    let mut json = Vec::new();
    decoder
        .by_ref()
        .take(MAX_JSON as u64 + 1)
        .read_to_end(&mut json)
        .map_err(|_| Reject::Gzip)?;
    if json.len() > MAX_JSON {
        return Err(Reject::Budget);
    }
    // A Telegram sticker is a single gzip member. Reject concatenated members
    // and trailing garbage rather than treating stripped bytes as a new format.
    if !decoder.into_inner().is_empty() {
        return Err(Reject::Gzip);
    }
    let json: Value = serde_json::from_slice(&json).map_err(|_| Reject::Json)?;
    validate(&json)
}

fn inspect(v: &Value, depth: usize, left: &mut usize) -> Result<(), Reject> {
    if *left == 0 || depth > 32 {
        return Err(Reject::Budget);
    }
    *left -= 1;
    match v {
        Value::Object(o) => {
            match o.get("ty").and_then(Value::as_str) {
                // Repeaters multiply raster cost. Polystars also contain an
                // animated count; support only fixed, reasonably sized stars.
                Some("rp") => return Err(Reject::Budget),
                Some("sr")
                    if o.get("pt")
                        .and_then(|v| v["k"].as_f64())
                        .is_none_or(|n| !(3.0..=64.0).contains(&n)) =>
                {
                    return Err(Reject::Budget)
                }
                _ => {}
            }
            if o.get("x").is_some_and(Value::is_string)
                || ["ef", "sy", "fonts", "chars"].iter().any(|k| {
                    o.get(*k)
                        .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
                })
            {
                return Err(Reject::External);
            }
            for (key, value) in o {
                if key.len() > 128 || key.contains('\0') {
                    return Err(Reject::Budget);
                }
                inspect(value, depth + 1, left)?;
            }
        }
        Value::Array(values) => {
            if values.len() > 2048 {
                return Err(Reject::Budget);
            }
            for value in values {
                inspect(value, depth + 1, left)?;
            }
        }
        Value::String(s) if s.len() > 512 || s.contains('\0') => return Err(Reject::Budget),
        Value::Number(n) if n.as_f64().is_none_or(|x| x.abs() > 100_000.0) => {
            return Err(Reject::Budget)
        }
        _ => {}
    }
    Ok(())
}

#[derive(Clone, Copy, Default)]
struct Cost {
    nodes: usize,
    layers: usize,
    depth: usize,
}
impl Cost {
    fn add(&mut self, other: Self) -> Result<(), Reject> {
        self.nodes += other.nodes;
        self.layers += other.layers;
        self.depth = self.depth.max(other.depth + 1);
        if self.nodes > MAX_DRAW_NODES || self.layers > MAX_LAYERS || self.depth > MAX_CHAIN {
            return Err(Reject::Budget);
        }
        Ok(())
    }
}
fn composition<'a>(
    v: &'a Value,
    assets: &HashMap<&'a str, &'a Value>,
    active: &mut HashSet<&'a str>,
    seen: &mut HashMap<&'a str, Cost>,
    depth: usize,
) -> Result<Cost, Reject> {
    if depth > MAX_CHAIN {
        return Err(Reject::Budget);
    }
    let layers = v["layers"].as_array().ok_or(Reject::Graph)?;
    if layers.len() > MAX_LAYERS {
        return Err(Reject::Budget);
    }
    let mut parent = HashMap::new();
    let mut left = MAX_NODES;
    inspect(&v["layers"], 0, &mut left)?;
    let mut cost = Cost {
        nodes: MAX_NODES - left,
        layers: layers.len(),
        depth: 1,
    };
    for l in layers {
        let id = l["ind"].as_u64().ok_or(Reject::Graph)?;
        let p = l
            .get("parent")
            .map(|n| n.as_u64().ok_or(Reject::Graph))
            .transpose()?;
        if parent.insert(id, p).is_some() {
            return Err(Reject::Graph);
        }
        if l.get("ddd").is_some_and(|n| n.as_i64() != Some(0))
            || l.get("sr")
                .is_some_and(|n| n.as_f64().is_none_or(|v| !(0.125..=8.0).contains(&v)))
        {
            return Err(Reject::Budget);
        }
        match l["ty"].as_u64() {
            Some(0) => {
                let key = l["refId"].as_str().ok_or(Reject::Graph)?;
                let dest = assets.get(key).ok_or(Reject::Graph)?;
                if !active.insert(key) {
                    return Err(Reject::Graph);
                }
                let nested = if let Some(c) = seen.get(key) {
                    *c
                } else {
                    let c = composition(dest, assets, active, seen, depth + 1)?;
                    seen.insert(key, c);
                    c
                };
                active.remove(key);
                cost.add(nested)?;
            }
            Some(1 | 3 | 4) if !l.get("refId").is_some() => {}
            _ => return Err(Reject::External), // image, text, audio, video
        }
    }
    for &key in parent.keys() {
        let mut next = Some(key);
        for at in 0..=MAX_CHAIN {
            let Some(id) = next else {
                break;
            };
            if at == MAX_CHAIN {
                return Err(Reject::Graph);
            }
            next = *parent.get(&id).ok_or(Reject::Graph)?;
        }
    }
    Ok(cost)
}

fn validate(v: &Value) -> Result<Vector, Reject> {
    let dim = |k: &str| {
        v[k].as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=MAX_SIDE).contains(n))
    };
    let size = (
        dim("w").ok_or(Reject::Metadata)?,
        dim("h").ok_or(Reject::Metadata)?,
    );
    let fps = v["fr"]
        .as_f64()
        .filter(|n| (1.0..=60.0).contains(n))
        .ok_or(Reject::Metadata)?;
    let ip = v["ip"]
        .as_u64()
        .filter(|n| *n <= 3600)
        .ok_or(Reject::Metadata)?;
    let op = v["op"].as_u64().ok_or(Reject::Metadata)?;
    let frames = op
        .checked_sub(ip)
        .filter(|n| (1..=MAX_FRAMES as u64).contains(n))
        .ok_or(Reject::Metadata)? as usize;
    if frames as f64 / fps > 6.0 {
        return Err(Reject::Metadata);
    }

    let mut left = MAX_NODES;
    inspect(v, 0, &mut left)?;
    let mut assets = HashMap::new();
    if let Some(list) = v.get("assets") {
        let list = list.as_array().ok_or(Reject::External)?;
        if list.len() > MAX_ASSETS {
            return Err(Reject::Budget);
        }
        for item in list {
            let id = item["id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 80)
                .ok_or(Reject::Graph)?;
            // C++ only ever sees in-memory vector precompositions. No images,
            // filesystem paths, remote URLs, embedded raster data or font files.
            if ["p", "u", "e"].iter().any(|k| item.get(*k).is_some())
                || !item.get("layers").is_some_and(Value::is_array)
            {
                return Err(Reject::External);
            }
            if assets.insert(id, item).is_some() {
                return Err(Reject::Graph);
            }
        }
    }
    let (mut active, mut seen) = (HashSet::new(), HashMap::new());
    composition(v, &assets, &mut active, &mut seen, 0)?;
    // Even an unused asset is parsed by native rlottie; individually validate it.
    for (&id, &item) in &assets {
        if !seen.contains_key(id) {
            active.insert(id);
            let cost = composition(item, &assets, &mut active, &mut seen, 0)?;
            active.remove(id);
            seen.insert(id, cost);
        }
    }
    // Canonicalize through the validated tree so native never sees an earlier,
    // unvalidated duplicate key (e.g. multiple versions of "assets").
    let mut encoded = Vec::new();
    encode_native(v, &mut encoded).map_err(|_| Reject::Json)?;
    let data = CString::new(encoded).map_err(|_| Reject::Json)?;
    Ok(Vector {
        data,
        frames,
        fps,
        size,
    })
}

// rlottie skips shape fields it sees before the type discriminator. Explicit
// ordering preserves that API while still eliminating duplicate input keys.
fn encode_native(v: &Value, out: &mut Vec<u8>) -> serde_json::Result<()> {
    const FIRST: [&str; 10] = ["ty", "ddd", "v", "w", "h", "ip", "op", "fr", "assets", "a"];
    match v {
        Value::Object(o) => {
            out.push(b'{');
            let mut first = true;
            let fields = FIRST
                .into_iter()
                .filter_map(|k| o.get(k).map(|v| (k, v)))
                .chain(
                    o.iter()
                        .filter(|(k, _)| !FIRST.contains(&k.as_str()))
                        .map(|(k, v)| (k.as_str(), v)),
                );
            for (k, v) in fields {
                if !first {
                    out.push(b',');
                }
                first = false;
                serde_json::to_writer(&mut *out, k)?;
                out.push(b':');
                encode_native(v, out)?;
            }
            out.push(b'}');
        }
        Value::Array(values) => {
            out.push(b'[');
            for (i, v) in values.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                encode_native(v, out)?;
            }
            out.push(b']');
        }
        _ => serde_json::to_writer(out, v)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};
    use serde_json::json;
    use std::io::Write;

    fn gzip(raw: &[u8]) -> Vec<u8> {
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(raw).unwrap();
        enc.finish().unwrap()
    }
    fn vector() -> Value {
        json!({"v":"5.7.4","w":512,"h":512,"fr":60,"ip":0,"op":120,
            "assets":[{"id":"a","layers":[{"ty":4,"ind":2}]}],
            "layers":[{"ty":0,"ind":1,"refId":"a"}]})
    }
    #[test]
    fn bounded_single_member_and_metadata() {
        let v = vector();
        let data = gzip(v.to_string().as_bytes());
        let meta = decode(&data).unwrap();
        assert_eq!((meta.size, meta.frames, meta.fps), ((512, 512), 120, 60.0));
        let mut joined = data.clone();
        joined.extend(&data);
        assert!(matches!(decode(&joined), Err(Reject::Gzip)));
        assert!(matches!(
            decode(&gzip(&vec![b' '; MAX_JSON + 1])),
            Err(Reject::Budget)
        ));
        assert!(matches!(
            decode(&vec![0; MAX_PACKED + 1]),
            Err(Reject::Budget)
        ));
        for (k, n) in [("w", 513), ("h", 0), ("fr", 61), ("op", 361)] {
            let mut bad = v.clone();
            bad[k] = json!(n);
            assert!(matches!(validate(&bad), Err(Reject::Metadata)));
        }
    }
    #[test]
    fn dense_keyframes_fit_but_reused_geometry_is_bounded() {
        let mut v = vector();
        let vertices = vec![[1, 2]; 96];
        let keys = (0..60).map(|t| json!({"t":t,"s":[{"v":vertices,"i":vertices,"o":vertices}]}))
            .collect::<Vec<_>>();
        v["assets"][0]["layers"][0]["shapes"] = json!([{"ty":"sh","ks":{"a":1,"k":keys}}]);
        assert!(decode(&gzip(v.to_string().as_bytes())).is_ok());
        v["layers"] = json!((1..=4).map(|i|json!({"ty":0,"ind":i,"refId":"a"})).collect::<Vec<_>>());
        assert!(matches!(validate(&v), Err(Reject::Budget)));
    }
    #[test]
    fn assets_cycles_repeaters_and_expansion_rejected() {
        let mut bad = vector();
        bad["assets"][0]["p"] = json!("asset.png");
        assert!(matches!(validate(&bad), Err(Reject::External)));
        bad["assets"][0] = json!({"id":"a","layers":[{"ty":0,"ind":2,"refId":"a"}]});
        assert!(matches!(validate(&bad), Err(Reject::Graph)));
        bad = vector();
        bad["layers"][0]["parent"] = json!(1);
        assert!(matches!(validate(&bad), Err(Reject::Graph)));
        bad = vector();
        bad["assets"][0]["layers"][0]["shapes"] = json!([{"ty":"rp","c":{"k":20}}]);
        assert!(matches!(validate(&bad), Err(Reject::Budget)));
        bad = vector();
        bad["layers"] = json!((1..100)
            .map(|i| json!({"ty":0,"ind":i,"refId":"a"}))
            .collect::<Vec<_>>());
        assert!(matches!(validate(&bad), Err(Reject::Budget)));
    }
}
