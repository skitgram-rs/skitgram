// Stable route IDs, independent of translated labels and visual positions.
pub const DEFAULT: [i32; 4] = [4, 1, 0, 2];

pub fn encode(ids: &[i32]) -> String {
    ids.iter().map(i32::to_string).collect::<Vec<_>>().join(",")
}

pub fn decode(value: &str) -> Option<Vec<i32>> {
    let mut ids = Vec::new();
    for token in value.split(',') {
        let id = token.parse::<i32>().ok()?;
        if !(0..=6).contains(&id) || ids.contains(&id) { return None; }
        ids.push(id);
    }
    (ids.contains(&0) && ids.contains(&2)).then_some(ids)
}

pub fn apply(ids: &mut Vec<i32>, id: i32, action: &str) -> bool {
    if !(0..=6).contains(&id) { return false; }
    match (action, ids.iter().position(|&i| i == id)) {
        ("reset", _) => *ids = DEFAULT.to_vec(),
        ("add", None) => ids.push(id),
        ("hide", Some(i)) if !matches!(id, 0 | 2) => { ids.remove(i); }
        ("up", Some(i)) if i > 0 => ids.swap(i, i - 1),
        ("down", Some(i)) if i + 1 < ids.len() => ids.swap(i, i + 1),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_layouts() {
        for raw in ["", "2", "0", "0,2,2", "0,-1,2", "7,2,0", "0,,2"] {
            assert!(decode(raw).is_none());
        }
    }
    #[test]
    fn mandatory_routes_move_but_remain_visible() {
        let mut ids = DEFAULT.to_vec();
        for id in [0,2] {
            assert!(!apply(&mut ids,id,"hide"));
            assert!(apply(&mut ids,id,"up"));
        }
        for id in [1,3,4,5,6] {
            if !ids.contains(&id) { assert!(apply(&mut ids,id,"add")); }
            assert!(!apply(&mut ids,id,"add"));
            assert!(apply(&mut ids,id,"hide"));
        }
        assert_eq!(ids, [0,2]);
        assert!(apply(&mut ids,0,"down"));
        assert_eq!(decode(&encode(&ids)).unwrap(),[2,0]);
        assert!(apply(&mut ids,0,"reset"));
        assert_eq!(ids,DEFAULT);
    }
    #[test]
    fn roundtrip_every_valid_order() {
        fn walk(ids:&mut Vec<i32>) {
            if ids.contains(&0) && ids.contains(&2) {
                assert_eq!(decode(&encode(ids)).as_ref(),Some(&*ids));
            }
            for i in 0..=6 {
                if !ids.contains(&i) {ids.push(i);walk(ids);ids.pop();}
            }
        }
        walk(&mut Vec::new());
    }
}
